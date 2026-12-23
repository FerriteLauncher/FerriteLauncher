//! Turns the XML events of the game's console into plain log lines.
//!
//! The logging configuration that Mojang publishes for a version writes
//! each log event to the console as XML, over several lines:
//!
//! ```text
//!   <log4j:Event logger="a.B" timestamp="1700000000000" level="INFO" thread="main">
//!     <log4j:Message><![CDATA[Setting user: Player]]></log4j:Message>
//!   </log4j:Event>
//! ```
//!
//! [`Decoder`] makes of it what the same configuration writes to
//! `logs/latest.log`: `[12:34:56] [main/INFO]: Setting user: Player`.
//!
//! It works line by line and keeps no text back: a line of a message or
//! stack trace is passed on as soon as it is read, so nothing is lost when
//! the game dies in the middle of an event. Lines that are not such XML
//! come out unchanged.

const EVENT_OPEN: &str = "<log4j:Event ";
const EVENT_CLOSE: &str = "</log4j:Event>";
const CDATA_OPEN: &str = "<![CDATA[";
const CDATA_CLOSE: &str = "]]>";
/// What the layout puts in front of an event.
const INDENT: &str = "  ";

/// Formats a timestamp (milliseconds since the Unix epoch) for a line.
pub type Clock = dyn Fn(i64) -> String + Send;

/// The state of one output stream.
pub struct Decoder {
    clock: Box<Clock>,
    state: State,
}

enum State {
    /// Not in an event.
    Outside,
    /// In an event, outside its texts.
    Event(Event),
    /// In the message or the stack trace of an event.
    Text {
        event: Event,
        part: Part,
        cdata: bool,
    },
}

struct Event {
    /// `[12:34:56] [main/INFO]: `, until a line was written with it.
    prefix: Option<String>,
    /// The tag as it was read.
    tag: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Message,
    Throwable,
}

impl Part {
    fn open(self) -> &'static str {
        match self {
            Part::Message => "<log4j:Message>",
            Part::Throwable => "<log4j:Throwable>",
        }
    }

    fn close(self) -> &'static str {
        match self {
            Part::Message => "</log4j:Message>",
            Part::Throwable => "</log4j:Throwable>",
        }
    }
}

impl Decoder {
    pub fn new(clock: impl Fn(i64) -> String + Send + 'static) -> Self {
        Self {
            clock: Box::new(clock),
            state: State::Outside,
        }
    }

    /// Read one line (without its line ending) and pass what it comes to,
    /// which can be no line or several, to `out`.
    pub fn line(&mut self, line: &str, out: &mut dyn FnMut(&str)) {
        let mut rest = line;
        // The text of the message or stack trace on this line.
        let mut text = String::new();
        loop {
            match std::mem::replace(&mut self.state, State::Outside) {
                State::Outside => match find_event(rest, &self.clock) {
                    Some((before, event, after)) => {
                        // Something printed without a line ending.
                        if !before.trim().is_empty() {
                            out(before);
                        }
                        self.state = State::Event(event);
                        rest = after;
                    }
                    None => {
                        // Only the line ending after an event is left out.
                        if !rest.trim().is_empty() || rest.len() == line.len() {
                            out(rest);
                        }
                        return;
                    }
                },
                State::Event(mut event) => {
                    let tags = rest.trim_start();
                    if tags.is_empty() {
                        self.state = State::Event(event);
                        return;
                    }
                    if let Some(after) = tags.strip_prefix(EVENT_CLOSE) {
                        if let Some(prefix) = event.prefix {
                            out(&prefix);
                        }
                        rest = after;
                        continue;
                    }
                    let part = [Part::Message, Part::Throwable]
                        .into_iter()
                        .find_map(|p| Some((p, tags.strip_prefix(p.open())?)));
                    if let Some((part, after)) = part {
                        self.state = State::Text {
                            event,
                            part,
                            cdata: false,
                        };
                        rest = after;
                        continue;
                    }
                    // Not what this layout writes: show it all as it is.
                    if event.prefix.take().is_some() {
                        out(&event.tag);
                    }
                    if find_event(rest, &self.clock).is_none() {
                        out(rest);
                        self.state = State::Event(event);
                        return;
                    }
                }
                State::Text {
                    mut event,
                    part,
                    cdata,
                } => {
                    let step = if cdata {
                        read_cdata(rest, &mut text)
                    } else {
                        read_markup(rest, part, &mut text)
                    };
                    match step {
                        Step::Switch(after) => {
                            self.state = State::Text {
                                event,
                                part,
                                cdata: !cdata,
                            };
                            rest = after;
                        }
                        Step::Closed(after) => {
                            // A stack trace ends with a line ending.
                            if part == Part::Message || !text.is_empty() {
                                event.write(&text, out);
                                text.clear();
                            }
                            self.state = State::Event(event);
                            rest = after;
                        }
                        Step::LineEnd => {
                            event.write(&text, out);
                            self.state = State::Text { event, part, cdata };
                            return;
                        }
                    }
                }
            }
        }
    }

    /// The output has ended: pass on what is left of an event that was
    /// cut off before its message.
    pub fn finish(&mut self, out: &mut dyn FnMut(&str)) {
        if let State::Event(event) | State::Text { event, .. } =
            std::mem::replace(&mut self.state, State::Outside)
        {
            if let Some(prefix) = event.prefix {
                out(&prefix);
            }
        }
    }
}

impl Event {
    fn write(&mut self, text: &str, out: &mut dyn FnMut(&str)) {
        match self.prefix.take() {
            Some(mut line) => {
                line.push_str(text);
                out(&line);
            }
            None => out(text),
        }
    }
}

enum Step<'a> {
    /// A CDATA section begins or ends.
    Switch(&'a str),
    /// The message or stack trace ends.
    Closed(&'a str),
    LineEnd,
}

fn read_cdata<'a>(rest: &'a str, text: &mut String) -> Step<'a> {
    match rest.split_once(CDATA_CLOSE) {
        Some((inside, after)) => {
            text.push_str(inside);
            Step::Switch(after)
        }
        None => {
            text.push_str(rest);
            Step::LineEnd
        }
    }
}

/// Text outside a CDATA section. The layout writes a `]]>` of the message
/// there, as `]]&gt;`.
fn read_markup<'a>(mut rest: &'a str, part: Part, text: &mut String) -> Step<'a> {
    while let Some(at) = rest.find('<') {
        text.push_str(&unescape(&rest[..at]));
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix(CDATA_OPEN) {
            return Step::Switch(after);
        }
        if let Some(after) = rest.strip_prefix(part.close()) {
            return Step::Closed(after);
        }
        text.push('<');
        rest = &rest[1..];
    }
    text.push_str(&unescape(rest));
    Step::LineEnd
}

/// The first event that begins in `line`, with the text before and after
/// its tag.
fn find_event<'a>(line: &'a str, clock: &Clock) -> Option<(&'a str, Event, &'a str)> {
    let at = line.find(EVENT_OPEN)?;
    let before = &line[..at];
    let mut rest = &line[at + EVENT_OPEN.len()..];
    let (mut timestamp, mut level, mut thread) = (None, None, None);
    // The values are escaped, so none holds a quote.
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('>') {
            let prefix = format!(
                "[{}] [{}/{}]: ",
                clock(timestamp?),
                unescape(thread?),
                unescape(level?)
            );
            let event = Event {
                prefix: Some(prefix),
                tag: line[at..line.len() - after.len()].to_owned(),
            };
            return Some((before.strip_suffix(INDENT).unwrap_or(before), event, after));
        }
        let (name, value) = rest.split_once("=\"")?;
        let (value, after) = value.split_once('"')?;
        match name {
            "timestamp" => timestamp = Some(value.parse::<i64>().ok()?),
            "level" => level = Some(value),
            "thread" => thread = Some(value),
            "logger" => {}
            _ => return None,
        }
        rest = after;
    }
}

/// Replace the entities that log4j writes.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let decoded = rest
            .find(';')
            .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
        let (c, len) = decoded.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)?
        }
    })
}

#[cfg(test)]
mod tests;
