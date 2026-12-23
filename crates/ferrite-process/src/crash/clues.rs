//! What the text of a crash says about its cause: which mods it names,
//! what kind of error it was, and whose code was running.
//!
//! Only what is written there. Which jar a class or a mod id belongs to,
//! and what to do about it, is up to the caller.

use super::{is_exception, is_generated, is_jdk, shorten};

/// Exceptions in the log count as the crash only when at most this many
/// log lines follow; the game writes a few while it closes.
const LINES_AFTER: usize = 8;
/// Frames kept per failure.
const MAX_FRAMES: usize = 200;

/// Something that failed. A crash usually has one; NeoForge lists one for
/// each mod that failed to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The innermost exception, or the loader's message, in one line.
    pub summary: String,
    pub kind: FailureKind,
    /// The mods that the text itself names as the ones that failed.
    pub named: Vec<NamedMod>,
    /// The program's own frames (without Java's), the one closest to the
    /// error first: those of the innermost exception, then those of the
    /// ones around it.
    pub frames: Vec<Frame>,
    /// Ids of the entity, block or item that was being handled
    /// (`create:mechanical_press`), without the game's own.
    pub handled: Vec<String>,
}

/// How the text names a mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedMod {
    /// By its id: its own start code failed, or it failed to load.
    Id(String),
    /// By a mixin config, and the id if the text has it: a change it makes
    /// to another class could not be made.
    Mixin { config: String, id: Option<String> },
}

/// A line of a stack trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Full name of the class, with dots.
    pub class: String,
    pub method: String,
    /// The mod whose code this is, where the loader says so: NeoForge for
    /// its classes, Mixin for the methods that mods add to other classes.
    pub mod_id: Option<String>,
}

/// What kind of error it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureKind {
    /// Java's memory for the game was full.
    OutOfMemory,
    /// The computer did not have the memory that Java asked for.
    NoMemoryForJava,
    /// Java refused its options; the line that says why.
    JavaOptions(String),
    /// A class was made for a newer Java than the one that ran.
    NewerJava {
        class: String,
        needs: u32,
        has: u32,
    },
    /// Code asked for a class that is not there.
    MissingClass {
        class: String,
    },
    /// Code asked for a method or field that the class does not have.
    MissingMember {
        class: String,
        member: String,
    },
    /// A class lacks a method that `interface` wants it to have.
    MissingOverride {
        class: String,
        interface: String,
    },
    /// A change to `target` could not be made.
    Mixin {
        target: Option<String>,
    },
    /// A file could not be read as what it should hold.
    DamagedData,
    DiskFull,
    /// The graphics driver gave the game no window.
    NoWindow,
    /// Java itself crashed, in this library.
    Native {
        library: String,
    },
    /// The mod loader refused the mods.
    Refused,
    Other,
}

/// Everything a report file says, one entry for each failure in it.
pub fn of_report(text: &str) -> Vec<Failure> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = mods_that_failed_to_load(&lines);
    if out.is_empty() {
        let end = lines
            .iter()
            .position(|l| l.starts_with("A detailed walkthrough of the error"))
            .unwrap_or(lines.len());
        // Above it are the time and the description.
        let start = lines[..end].iter().position(|l| is_exception(l));
        if let Some(mut failure) = start.and_then(|i| Failure::read(&lines[i..end])) {
            failure.handled = handled(&lines[end..]);
            out.push(failure);
        }
    }
    out
}

/// NeoForge's sections about mods, each with its own exception or message.
fn mods_that_failed_to_load(lines: &[&str]) -> Vec<Failure> {
    let mut out: Vec<Failure> = Vec::new();
    let mut rest = lines;
    while let Some(i) = rest
        .iter()
        .position(|l| l.starts_with("-- Mod loading issue for: "))
    {
        let id = rest[i]
            .trim_start_matches("-- Mod loading issue for: ")
            .trim_end_matches(" --")
            .trim();
        rest = &rest[i + 1..];
        let end = rest
            .iter()
            .position(|l| l.starts_with("-- "))
            .unwrap_or(rest.len());
        let section = &rest[..end];
        rest = &rest[end..];
        let field = |name: &str| {
            section
                .iter()
                .enumerate()
                .find_map(|(i, l)| Some((i, l.trim_start().strip_prefix(name)?)))
        };
        let exception = field("Exception message: ").and_then(|(i, header)| {
            let mut chain = vec![header];
            chain.extend(&section[i + 1..]);
            Failure::read(&chain)
        });
        let mut failure = match (exception, field("Failure message: ")) {
            (Some(failure), _) => failure,
            // No exception: the mods do not go together.
            (None, Some((i, message))) => {
                let more = section[i + 1..]
                    .iter()
                    .take_while(|l| l.starts_with("\t\t"))
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty());
                let message: Vec<&str> = std::iter::once(message.trim()).chain(more).collect();
                Failure::new(&message.join("; "), FailureKind::Refused)
            }
            (None, None) => continue,
        };
        if !id.is_empty() && !id.starts_with('<') {
            let named = NamedMod::Id(id.to_owned());
            if !failure.named.contains(&named) {
                failure.named.insert(0, named);
            }
        }
        if !out.contains(&failure) {
            out.push(failure);
        }
    }
    out
}

/// What the end of a log says. `None` when nothing in it is certain to be
/// what ended the game. `loaded`: the game got to its title screen.
pub(super) fn of_log(lines: &[&str], loaded: bool) -> Option<Failure> {
    java_itself(lines)
        .or_else(|| no_window(lines, loaded))
        .or_else(|| last_exception(lines))
}

/// Errors of the Java virtual machine, which writes no exception.
fn java_itself(lines: &[&str]) -> Option<Failure> {
    const NO_MEMORY: [&str; 3] = [
        "Could not reserve enough space for",
        "# There is insufficient memory for the Java Runtime Environment",
        "Error: Could not reserve",
    ];
    for (i, line) in lines.iter().enumerate() {
        if let Some(library) = line
            .starts_with("# Problematic frame:")
            .then(|| lines.get(i + 1))
            .flatten()
            .and_then(|l| native_library(l))
        {
            let summary = format!("Java crashed in {library}");
            return Some(Failure::new(&summary, FailureKind::Native { library }));
        }
        if NO_MEMORY.iter().any(|m| line.starts_with(m)) {
            let text = line.trim_start_matches('#').trim();
            return Some(Failure::new(text, FailureKind::NoMemoryForJava));
        }
        // The reason stands right before or after.
        let reason = if line.starts_with("Error: Could not create the Java Virtual Machine") {
            i.checked_sub(1).and_then(|i| lines.get(i))
        } else if line.starts_with("Error occurred during initialization of VM") {
            lines.get(i + 1)
        } else {
            None
        };
        if let Some(reason) = reason {
            if NO_MEMORY.iter().any(|m| reason.starts_with(m)) {
                return Some(Failure::new(reason, FailureKind::NoMemoryForJava));
            }
            let kind = FailureKind::JavaOptions(shorten(reason.trim()));
            return Some(Failure::new(reason.trim(), kind));
        }
    }
    None
}

/// `# C  [libGLX_nvidia.so.0+0x12]` (Java 21 can write on after it).
fn native_library(line: &str) -> Option<String> {
    let (_, rest) = line.split_once('[')?;
    let end = rest.find(['+', ']'])?;
    Some(rest[..end].to_owned())
}

/// Without a window, some versions log why and exit as if all was well.
fn no_window(lines: &[&str], loaded: bool) -> Option<Failure> {
    if loaded {
        return None;
    }
    // GLFW's codes for: no OpenGL, not this version of it, the system
    // failed, and no such pixel format.
    let line = lines.iter().find_map(|l| {
        let error = &l[l.find("GLFW error 6554")?..];
        matches!(error.as_bytes().get(15), Some(b'2'..=b'5')).then_some(error)
    })?;
    Some(Failure::new(line, FailureKind::NoWindow))
}

/// The last exception of the log, if the log ends with it.
fn last_exception(lines: &[&str]) -> Option<Failure> {
    let start = lines.iter().rposition(|l| {
        !l.starts_with(char::is_whitespace)
            && !l.starts_with("Caused by: ")
            && is_exception(exception_header(l).unwrap_or_default())
    })?;
    let is_log_line = |l: &&&str| l.starts_with('[') || l.starts_with('\u{1b}');
    let end = lines[start..]
        .iter()
        .position(|l| is_log_line(&l))
        .map_or(lines.len(), |n| start + n);
    let after = lines[end..].iter().filter(is_log_line).count();
    if after > LINES_AFTER {
        return None;
    }
    let mut failure = Failure::read(&lines[start..end])?;
    if failure.summary.contains("FormattedException") {
        // Fabric's lists of what to do and of what does not go together
        // follow, in the player's language; the second is the reason.
        failure.kind = FailureKind::Refused;
        let item = |l: &&&str| l.trim_start().starts_with("- ");
        let reasons: Vec<&str> = lines[start..end]
            .rsplit(|l| !item(&l) && !l.trim_start().starts_with("at "))
            .map(|group| group.iter().filter(item))
            .map(|group| {
                group
                    .map(|l| l.trim_start_matches([' ', '\t', '-']))
                    .collect()
            })
            .find(|group: &Vec<&str>| !group.is_empty())
            .unwrap_or_default();
        if !reasons.is_empty() {
            failure.summary = shorten(&reasons.join("; "));
        }
    }
    Some(failure)
}

/// The exception a line of a stack trace begins, without what stands
/// before it.
fn exception_header(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = line
        .strip_prefix("Caused by: ")
        .or_else(|| line.strip_prefix("Suppressed: "))
        .or_else(|| {
            let rest = line.strip_prefix("Exception in thread \"")?;
            Some(rest.split_once("\" ")?.1)
        })
        .unwrap_or(line);
    is_exception(rest).then_some(rest)
}

impl Failure {
    fn new(summary: &str, kind: FailureKind) -> Failure {
        Failure {
            summary: shorten(summary),
            kind,
            named: Vec::new(),
            frames: Vec::new(),
            handled: Vec::new(),
        }
    }

    /// Read an exception with its frames and causes.
    fn read(lines: &[&str]) -> Option<Failure> {
        // Each exception with the lines of its message and its frames.
        let mut chain: Vec<(&str, String, Vec<Frame>)> = Vec::new();
        for line in lines {
            if let Some(header) = exception_header(line) {
                chain.push((header, header.to_owned(), Vec::new()));
                continue;
            }
            let Some((_, message, frames)) = chain.last_mut() else {
                continue;
            };
            match line.trim_start().strip_prefix("at ") {
                Some(frame) => frames.extend(Frame::read(frame)),
                None if frames.is_empty() => {
                    message.push('\n');
                    message.push_str(line);
                }
                None => {}
            }
        }
        let (header, ..) = chain.last()?;
        let mut failure = Failure::new(header, FailureKind::Other);
        for (_, message, frames) in chain.iter().rev() {
            if failure.kind == FailureKind::Other {
                failure.kind = FailureKind::of(message);
            }
            for frame in frames {
                if !is_jdk(&frame.class) && !failure.frames.contains(frame) {
                    failure.frames.push(frame.clone());
                }
            }
            for named in named(message) {
                if !failure.named.contains(&named) {
                    failure.named.push(named);
                }
            }
        }
        // The mixin config is the more exact way to name the same mod.
        let mixins: Vec<String> = failure
            .named
            .iter()
            .filter_map(|n| match n {
                NamedMod::Mixin { id, .. } => id.clone(),
                NamedMod::Id(_) => None,
            })
            .collect();
        failure
            .named
            .retain(|n| !matches!(n, NamedMod::Id(id) if mixins.contains(id)));
        failure.frames.truncate(MAX_FRAMES);
        Some(failure)
    }
}

/// The mods that an exception's message names as the ones that failed.
fn named(message: &str) -> Vec<NamedMod> {
    let mut out = Vec::new();
    // Fabric: "... due to errors, provided by 'badmod' at 'a.Bad'!"
    if let Some((_, rest)) = message.split_once("provided by '") {
        if let Some((id, _)) = rest.split_once('\'') {
            out.push(NamedMod::Id(id.to_owned()));
        }
    }
    // Mixin: "Mixin [bad.mixins.json:TheMixin from mod bad] from phase
    // [DEFAULT] in config [bad.mixins.json] FAILED during APPLY"
    if message.starts_with("org.spongepowered.asm.mixin.") {
        for (i, _) in message.match_indices(".json:") {
            let start = message[..i]
                .rfind(|c: char| c.is_whitespace() || matches!(c, '[' | '(' | '\''))
                .map_or(0, |i| i + 1);
            let config = message[start..i + 5].to_owned();
            let id = message[i..]
                .split_once(" from mod ")
                // It belongs to the same mixin when only its name lies
                // between.
                .filter(|(name, _)| !name.contains(char::is_whitespace))
                .map(|(_, rest)| {
                    let end = rest.find(|c: char| c.is_whitespace() || c == ']');
                    rest[..end.unwrap_or(rest.len())].to_owned()
                })
                .filter(|id| !id.is_empty() && id != "(unknown)");
            let mixin = NamedMod::Mixin { config, id };
            if !out.contains(&mixin) {
                out.push(mixin);
            }
        }
    }
    out
}

impl FailureKind {
    /// The kind an exception's class and message tell.
    fn of(text: &str) -> FailureKind {
        let (class, message) = text.split_once(": ").unwrap_or((text, ""));
        let first = message.lines().next().unwrap_or_default().trim();
        let kind = match class.rsplit('.').next().unwrap_or(class) {
            "OutOfMemoryError" => Some(FailureKind::OutOfMemory),
            "UnsupportedClassVersionError" => newer_java(first),
            // "Could not initialize class" is about one that failed before.
            "NoClassDefFoundError" | "ClassNotFoundException" => first
                .split([' ', ':'])
                .next()
                .filter(|c| !first.starts_with("Could not") && c.contains(['/', '.']))
                .map(|c| FailureKind::MissingClass { class: dotted(c) }),
            "NoSuchMethodError" => missing_method(first),
            "NoSuchFieldError" => missing_field(first),
            "AbstractMethodError" => missing_override(first),
            "JsonSyntaxException"
            | "JsonParseException"
            | "JsonIOException"
            | "MalformedJsonException"
            | "ParsingException"
            | "ConfigLoadingException" => Some(FailureKind::DamagedData),
            _ => None,
        };
        if let Some(kind) = kind {
            return kind;
        }
        if class.starts_with("org.spongepowered.asm.mixin.") {
            // "... in net/minecraft/client/gui/screens/TitleScreen. No
            // refMap loaded."
            let target = first.split(" in ").find_map(|part| {
                let class = part.split(['.', ' ', ',']).next()?;
                class.contains('/').then(|| dotted(class))
            });
            return FailureKind::Mixin { target };
        }
        if first.contains("No space left on device")
            || first.contains("There is not enough space on the disk")
        {
            return FailureKind::DiskFull;
        }
        if first.contains("Failed to initialize GLFW") || first.contains("GLFW error 6554") {
            return FailureKind::NoWindow;
        }
        FailureKind::Other
    }
}

fn dotted(class: &str) -> String {
    class.replace('/', ".")
}

/// "a/B has been compiled by a more recent version of the Java Runtime
/// (class file version 69.0), this version of the Java Runtime only
/// recognizes class file versions up to 65.0"
fn newer_java(message: &str) -> Option<FailureKind> {
    let java = |text: &str| {
        let digits = text.split('.').next()?.trim();
        digits.parse::<u32>().ok()?.checked_sub(44)
    };
    let class = message.split(' ').next()?;
    let (_, rest) = message.split_once("(class file version ")?;
    let (needs, rest) = rest.split_once(')')?;
    let (_, has) = rest.split_once("versions up to ")?;
    Some(FailureKind::NewerJava {
        class: dotted(class),
        needs: java(needs)?,
        has: java(has)?,
    })
}

/// "'int a.b.C.name(int)'", or before Java 11 "a.b.C.name(I)I".
fn missing_method(message: &str) -> Option<FailureKind> {
    let text = message.trim_matches('\'');
    let (name, _) = text.split_once('(')?;
    member(name.rsplit(' ').next()?, "()")
}

/// "'int a.b.C.name'"; since Java 21 "Class a.b.C does not have member
/// field 'int name'"; before Java 11 only "name".
fn missing_field(message: &str) -> Option<FailureKind> {
    if let Some((class, field)) = message
        .strip_prefix("Class ")
        .and_then(|rest| rest.split_once(" does not have member field "))
    {
        let field = field.trim_matches('\'').rsplit(' ').next()?;
        return member(&format!("{class}.{field}"), "");
    }
    member(message.trim_matches('\'').rsplit(' ').next()?, "")
}

fn member(path: &str, after: &str) -> Option<FailureKind> {
    let (class, name) = path.rsplit_once('.')?;
    Some(FailureKind::MissingMember {
        class: dotted(class),
        member: format!("{name}{after}"),
    })
}

/// "Receiver class a.B does not define or inherit an implementation of the
/// resolved method 'abstract void go()' of interface c.D."
fn missing_override(message: &str) -> Option<FailureKind> {
    let class = message.strip_prefix("Receiver class ")?.split(' ').next()?;
    let (_, rest) = message
        .split_once("' of interface ")
        .or_else(|| message.split_once("' of abstract class "))?;
    Some(FailureKind::MissingOverride {
        class: dotted(class),
        interface: dotted(rest.trim_end_matches('.')),
    })
}

impl Frame {
    /// A stack trace line without its `at `; see [`super::frame`] for how
    /// the loaders write them.
    fn read(text: &str) -> Option<Frame> {
        let (path, _) = text.split_once('(')?;
        let (place, path) = path.rsplit_once('/').unwrap_or(("", path));
        let mut out = Frame::split(path)?;
        // NeoForge: "TRANSFORMER/mod@1.0/a.B.c"
        if out.mod_id.is_none() {
            out.mod_id = place
                .strip_prefix("TRANSFORMER/")
                .and_then(|m| m.split('@').next())
                .map(str::to_owned);
        }
        Some(out)
    }

    fn split(path: &str) -> Option<Frame> {
        let (class, method) = path.rsplit_once('.')?;
        // Mixin: "handler$zza000$somemod$onTick" is somemod's method.
        let parts: Vec<&str> = method.split('$').collect();
        let mod_id = match parts[..] {
            [_, number, id, _, ..] if is_generated(number) => Some(id.to_owned()),
            _ => None,
        };
        Some(Frame {
            class: class.to_owned(),
            method: method.to_owned(),
            mod_id,
        })
    }
}

/// The program's own frames in an `hs_err_pid*.log`, the file Java writes
/// when it crashes itself.
pub fn frames_of_java_crash(text: &str) -> Vec<Frame> {
    text.lines()
        .skip_while(|l| !l.starts_with("Java frames:"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|line| {
            // "j  a.B.go()V+25" or "J 403 c2 a.B.go()V (0 bytes) @ ..."
            let (path, _) = line.split_once('(')?;
            Frame::split(path.rsplit(' ').next()?)
        })
        .filter(|f| !is_jdk(&f.class))
        .take(MAX_FRAMES)
        .collect()
}

/// The things a report says the game was working on.
fn handled(lines: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for line in lines {
        let line = line.trim_start();
        // "Entity Type: create:contraption (com.simibubi...)",
        // "Name: create:press // com.simibubi...",
        // "Block: Block{create:press}[facing=north]"
        let id = ["Entity Type: ", "Name: ", "Block: Block{", "Item Type: "]
            .iter()
            .find_map(|p| line.strip_prefix(p))
            .and_then(|rest| rest.split([' ', '}']).next());
        let Some(id) = id else { continue };
        let of_a_mod = id.split_once(':').is_some_and(|(space, path)| {
            !space.is_empty()
                && !path.is_empty()
                && space != "minecraft"
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-:/".contains(c))
        });
        if of_a_mod && !out.iter().any(|o| o == id) {
            out.push(id.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests;
