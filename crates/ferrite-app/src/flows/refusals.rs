//! What the sandbox refused a game, as the game's own output tells it.
//!
//! The kernel does not tell anyone when Landlock, Seatbelt or an
//! AppContainer refuses to open a file, but Java does: its exceptions name the
//! file and the reason. A line of the game that says a file could not be
//! opened for want of rights is passed on as a line of the sandbox
//! ([`Stream::Sandbox`]), once for each file. Connections that the sandbox's
//! helper refuses on Linux it tells itself.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use ferrite_process::{LineHandler, Stream};

/// How many different files are told.
const MAX_TOLD: usize = 100;

/// What a line of the game says was refused, if it says so.
pub fn refused_in(line: &str) -> Option<String> {
    let line = line.trim();
    // java.nio.file.AccessDeniedException: /path
    for marker in [
        "java.nio.file.AccessDeniedException: ",
        "AccessDeniedException: ",
    ] {
        if let Some(at) = line.find(marker) {
            let rest = &line[at + marker.len()..];
            let path = rest.split(" -> ").next().unwrap_or(rest).trim();
            return file(path);
        }
    }
    // java.io.FileNotFoundException: /path (Permission denied)
    // java.nio.file.FileSystemException: /path: Operation not permitted
    // The last is where bubblewrap shows the game a folder it may only read.
    let reasons = [
        "Permission denied",
        "Operation not permitted",
        "Access is denied",
        "Read-only file system",
    ];
    for reason in reasons {
        for (open, close) in [(" (", ")"), (": ", "")] {
            let tail = format!("{open}{reason}{close}");
            if let Some(before) = line.strip_suffix(&tail) {
                let path = before.rsplit(": ").next().unwrap_or(before);
                return file(path);
            }
        }
    }
    if line.contains("Address family not supported by protocol")
        || line.contains("java.net.SocketException: Operation not permitted")
    {
        return Some("the network (this sandbox has none)".to_owned());
    }
    None
}

/// Ends what is told of a file.
const FROM_THE_GAME: &str = " (as the game says)";

/// The file in a line that [`watching`] added.
pub(crate) fn file_in(line: &str) -> Option<&str> {
    line.strip_prefix("refused ")?.strip_suffix(FROM_THE_GAME)
}

/// A file named in a line, if it looks like a full path.
fn file(path: &str) -> Option<String> {
    let path = path.trim();
    let full = path.starts_with('/')
        || path.starts_with("\\\\")
        || path.as_bytes().get(1..3) == Some(b":\\");
    full.then(|| format!("{path}{FROM_THE_GAME}"))
}

/// `on_line`, which also gets a line of the sandbox for each file that the
/// game says it was refused, once.
pub fn watching(on_line: Arc<LineHandler>) -> Arc<LineHandler> {
    let told: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
    Arc::new(move |stream, line: &str| {
        on_line(stream, line);
        if stream == Stream::Sandbox {
            return;
        }
        let Some(what) = refused_in(line) else {
            return;
        };
        let mut told = told.lock().unwrap_or_else(|e| e.into_inner());
        if told.len() < MAX_TOLD && told.insert(what.clone()) {
            drop(told);
            on_line(Stream::Sandbox, &format!("refused {what}"));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_are_read_from_java() {
        let cases = [
            (
                "java.nio.file.AccessDeniedException: /home/u/.ssh/id_rsa",
                Some("/home/u/.ssh/id_rsa (as the game says)"),
            ),
            (
                "Caused by: java.nio.file.AccessDeniedException: /a/b -> /c/d",
                Some("/a/b (as the game says)"),
            ),
            (
                "java.io.FileNotFoundException: /home/u/secret.txt (Permission denied)",
                Some("/home/u/secret.txt (as the game says)"),
            ),
            (
                "java.nio.file.FileSystemException: /Users/u/Documents: Operation not permitted",
                Some("/Users/u/Documents (as the game says)"),
            ),
            (
                "java.io.FileNotFoundException: C:\\Users\\u\\x.txt (Access is denied)",
                Some("C:\\Users\\u\\x.txt (as the game says)"),
            ),
            (
                "java.net.SocketException: Address family not supported by protocol",
                Some("the network (this sandbox has none)"),
            ),
            (
                "java.nio.file.FileSystemException: /data/libraries/x.jar: Read-only file system",
                Some("/data/libraries/x.jar (as the game says)"),
            ),
            ("[Render thread/INFO]: Permission denied", None),
            ("Setting user: Steve", None),
            ("relative.txt (Permission denied)", None),
        ];
        for (line, want) in cases {
            assert_eq!(refused_in(line).as_deref(), want, "{line}");
        }
    }

    #[test]
    fn each_file_is_told_once() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let on_line = watching(Arc::new(move |s, l: &str| {
            sink.lock().unwrap().push((s, l.to_owned()))
        }));
        let denied = "java.nio.file.AccessDeniedException: /x";
        on_line(Stream::Stderr, denied);
        on_line(Stream::Stdout, denied);
        on_line(Stream::Sandbox, "refused a connection to 1.2.3.4:80");
        let lines = lines.lock().unwrap();
        let told: Vec<_> = lines
            .iter()
            .filter(|(s, _)| *s == Stream::Sandbox)
            .collect();
        assert_eq!(told.len(), 2);
        assert_eq!(told[0].1, "refused /x (as the game says)");
        assert_eq!(lines.len(), 4);
    }
}
