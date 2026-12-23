//! A server's message: the game's text components and its older
//! formatting codes (`§` and a character), as lines of styled text.

use serde_json::{Map, Value};

/// Lines of a message the game's list shows.
const MAX_LINES: usize = 2;
/// Most characters kept of a message. A line in the game holds some 50.
const MAX_CHARS: usize = 400;

/// The colors of the codes `0` to `f`, with their names in components.
const COLORS: [(&str, [u8; 3]); 16] = [
    ("black", [0x00, 0x00, 0x00]),
    ("dark_blue", [0x00, 0x00, 0xaa]),
    ("dark_green", [0x00, 0xaa, 0x00]),
    ("dark_aqua", [0x00, 0xaa, 0xaa]),
    ("dark_red", [0xaa, 0x00, 0x00]),
    ("dark_purple", [0xaa, 0x00, 0xaa]),
    ("gold", [0xff, 0xaa, 0x00]),
    ("gray", [0xaa, 0xaa, 0xaa]),
    ("dark_gray", [0x55, 0x55, 0x55]),
    ("blue", [0x55, 0x55, 0xff]),
    ("green", [0x55, 0xff, 0x55]),
    ("aqua", [0x55, 0xff, 0xff]),
    ("red", [0xff, 0x55, 0x55]),
    ("light_purple", [0xff, 0x55, 0xff]),
    ("yellow", [0xff, 0xff, 0x55]),
    ("white", [0xff, 0xff, 0xff]),
];

/// One line of a message.
pub type Line = Vec<Span>;

/// A piece of a line in one style.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// Red, green and blue; `None` for the list's usual color.
    pub color: Option<[u8; 3]>,
    pub bold: bool,
    pub italic: bool,
    pub underlined: bool,
    pub strikethrough: bool,
}

/// How the text that follows looks. The game's scrambled text (`§k`) is
/// shown as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    color: Option<[u8; 3]>,
    bold: bool,
    italic: bool,
    underlined: bool,
    strikethrough: bool,
}

impl Style {
    /// This style with what `component` says about its own.
    fn with(mut self, component: &Map<String, Value>) -> Self {
        if let Some(color) = component.get("color").and_then(Value::as_str) {
            self.color = named_color(color).or(self.color);
        }
        for (key, flag) in [
            ("bold", &mut self.bold),
            ("italic", &mut self.italic),
            ("underlined", &mut self.underlined),
            ("strikethrough", &mut self.strikethrough),
        ] {
            if let Some(on) = component.get(key).and_then(Value::as_bool) {
                *flag = on;
            }
        }
        self
    }

    /// The style after the code `code` in a text that began in `base`.
    fn after(mut self, code: char, base: Self) -> Self {
        match code.to_ascii_lowercase() {
            'l' => self.bold = true,
            'm' => self.strikethrough = true,
            'n' => self.underlined = true,
            'o' => self.italic = true,
            'r' => self = base,
            c => {
                // A color ends the other formatting.
                if let Some(at) = c.to_digit(16) {
                    self = Self {
                        color: Some(COLORS[at as usize].1),
                        ..Self::default()
                    };
                }
            }
        }
        self
    }
}

fn named_color(name: &str) -> Option<[u8; 3]> {
    if let Some(hex) = name.strip_prefix('#') {
        let all_digits = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        let value = all_digits.then(|| u32::from_str_radix(hex, 16).ok())??;
        let [_, r, g, b] = value.to_be_bytes();
        return Some([r, g, b]);
    }
    COLORS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// Characters that would not show, or would move or turn around the text
/// next to them.
fn is_unwanted(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

struct Builder {
    lines: Vec<Line>,
    chars: usize,
    full: bool,
}

impl Builder {
    fn new() -> Self {
        Self {
            lines: vec![Line::new()],
            chars: 0,
            full: false,
        }
    }

    fn push_text(&mut self, text: &str, base: Style) {
        let mut style = base;
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if self.full {
                return;
            }
            match c {
                '§' => match chars.next() {
                    Some(code) => style = style.after(code, base),
                    None => return,
                },
                '\n' if self.lines.len() == MAX_LINES => self.full = true,
                '\n' => self.lines.push(Line::new()),
                c if is_unwanted(c) => {}
                c => self.push_char(c, style),
            }
        }
    }

    fn push_char(&mut self, c: char, style: Style) {
        let line = self.lines.last_mut().expect("there is always a line");
        // Spaces that center a line in the game's font would only push it
        // aside in another one.
        if line.is_empty() && c.is_whitespace() {
            return;
        }
        self.chars += 1;
        self.full = self.chars >= MAX_CHARS;
        match line.last_mut() {
            Some(span) if span.style() == style => span.text.push(c),
            _ => line.push(Span::new(c, style)),
        }
    }

    fn push(&mut self, value: &Value, parent: Style) {
        if self.full {
            return;
        }
        match value {
            Value::String(text) => self.push_text(text, parent),
            Value::Bool(_) | Value::Number(_) => self.push_text(&value.to_string(), parent),
            Value::Array(items) => {
                // The first one is the parent of the others.
                let style = match items.first() {
                    Some(Value::Object(first)) => parent.with(first),
                    _ => parent,
                };
                for (i, item) in items.iter().enumerate() {
                    self.push(item, if i == 0 { parent } else { style });
                }
            }
            Value::Object(component) => {
                let style = parent.with(component);
                // A translated text can only be named here; servers send
                // one with words of its own to clients that lack it.
                let text = ["text", "fallback", "translate"]
                    .iter()
                    .find_map(|key| component.get(*key)?.as_str());
                self.push_text(text.unwrap_or_default(), style);
                for item in component
                    .get("extra")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    self.push(item, style);
                }
            }
            Value::Null => {}
        }
    }

    fn finish(mut self) -> Vec<Line> {
        for line in &mut self.lines {
            while let Some(last) = line.last_mut() {
                last.text.truncate(last.text.trim_end().len());
                if !last.text.is_empty() {
                    break;
                }
                line.pop();
            }
        }
        self.lines.retain(|line| !line.is_empty());
        self.lines
    }
}

impl Span {
    fn new(c: char, style: Style) -> Self {
        Self {
            text: c.into(),
            color: style.color,
            bold: style.bold,
            italic: style.italic,
            underlined: style.underlined,
            strikethrough: style.strikethrough,
        }
    }

    fn style(&self) -> Style {
        Style {
            color: self.color,
            bold: self.bold,
            italic: self.italic,
            underlined: self.underlined,
            strikethrough: self.strikethrough,
        }
    }
}

/// The lines of a text component.
pub(crate) fn from_json(value: &Value) -> Vec<Line> {
    let mut b = Builder::new();
    b.push(value, Style::default());
    b.finish()
}

/// The lines of a text with formatting codes.
pub(crate) fn from_codes(text: &str) -> Vec<Line> {
    let mut b = Builder::new();
    b.push_text(text, Style::default());
    b.finish()
}

/// A short text without formatting: at most `max` characters, `None` when
/// nothing is left.
pub(crate) fn label(text: &str, max: usize) -> Option<String> {
    let lines = from_codes(&text.replace('\n', " "));
    let plain: String = lines.into_iter().flatten().map(|s| s.text).collect();
    let short: String = plain.chars().take(max).collect();
    let short = short.trim();
    (!short.is_empty()).then(|| short.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const GREEN: [u8; 3] = [0x55, 0xff, 0x55];
    const GOLD: [u8; 3] = [0xff, 0xaa, 0x00];

    fn span(text: &str) -> Span {
        Span {
            text: text.into(),
            ..Span::default()
        }
    }

    #[test]
    fn codes_color_and_format() {
        assert_eq!(
            from_codes("§aGreen §lbold§6gold§r plain§"),
            [vec![
                Span {
                    color: Some(GREEN),
                    ..span("Green ")
                },
                Span {
                    color: Some(GREEN),
                    bold: true,
                    ..span("bold")
                },
                Span {
                    color: Some(GOLD),
                    ..span("gold")
                },
                span(" plain"),
            ]]
        );
    }

    #[test]
    fn components_inherit_the_style_of_their_parent() {
        let motd = json!({
            "text": "",
            "color": "gold",
            "bold": true,
            "extra": [
                "A ",
                {"text": "B", "bold": false, "color": "#0102fF", "extra": [{"text": "C", "italic": true}]},
                {"text": "§aD§rE", "color": "no such color"},
            ],
        });
        let gold = |t: &str| Span {
            color: Some(GOLD),
            bold: true,
            ..span(t)
        };
        let blue = Span {
            color: Some([1, 2, 255]),
            ..span("B")
        };
        assert_eq!(
            from_json(&motd),
            [vec![
                gold("A "),
                blue.clone(),
                Span {
                    text: "C".into(),
                    italic: true,
                    ..blue
                },
                Span {
                    color: Some(GREEN),
                    ..span("D")
                },
                gold("E"),
            ]]
        );
        assert_eq!(
            from_json(&json!([{"text": "a", "bold": true}, "b", 3, true, null]))[0],
            [Span {
                bold: true,
                ..span("ab3true")
            }]
        );
    }

    #[test]
    fn other_components_show_what_they_can() {
        let shown = |v| from_json(&v).concat();
        assert_eq!(
            shown(json!({"translate": "a.b", "fallback": "Hi"})),
            [span("Hi")]
        );
        assert_eq!(shown(json!({"translate": "a.b"})), [span("a.b")]);
        assert_eq!(shown(json!({"keybind": "key.jump"})), []);
        for color in ["#12345", "#1234567", "#+12345", "#ééé"] {
            assert_eq!(named_color(color), None, "{color}");
        }
    }

    #[test]
    fn a_message_has_two_lines_without_the_space_around_them() {
        assert_eq!(
            from_codes("   §aOne §r  \n  Two\nThree"),
            [
                vec![Span {
                    color: Some(GREEN),
                    ..span("One")
                }],
                vec![span("Two")]
            ]
        );
        assert_eq!(from_codes(" \n Two"), [vec![span("Two")]]);
        assert_eq!(from_codes("§a \n "), Vec::<Line>::new());
    }

    #[test]
    fn what_a_stranger_sends_is_cut_and_cleaned() {
        let long = from_json(&json!({"text": "x".repeat(100_000), "extra": ["y"]}));
        assert_eq!(long[0], [span(&"x".repeat(MAX_CHARS))]);
        assert_eq!(
            from_codes("a\u{1b}[31m\u{202e}b\0\tc"),
            [vec![span("a[31mbc")]]
        );
        assert_eq!(label("§aPaper\n1.21§r ", 64).as_deref(), Some("Paper 1.21"));
        assert_eq!(label("abcdef", 3).as_deref(), Some("abc"));
        assert_eq!(label("§a ", 64), None);
    }
}
