//! What another launcher's Java settings become.
//!
//! A Java argument can do more than tune: it can load code from any file,
//! run a program when the game crashes, or read more arguments from
//! somewhere else. Only those are taken over that set how memory and the
//! garbage collector work. The rest is named, so that the user can add it to
//! the profile by hand.

/// The Java arguments of an instance, sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Arguments {
    /// `-Xmx`, in MiB.
    pub max_memory_mb: Option<u32>,
    /// `-Xms`, in MiB.
    pub min_memory_mb: Option<u32>,
    /// Taken over as they are.
    pub kept: Vec<String>,
    /// Not taken over.
    pub left: Vec<String>,
}

impl Arguments {
    pub fn sort(args: impl IntoIterator<Item = String>) -> Arguments {
        let mut out = Arguments::default();
        for arg in args {
            let memory = |prefix: &str| arg.strip_prefix(prefix).and_then(megabytes);
            if let Some(mb) = memory("-Xmx") {
                out.max_memory_mb = Some(mb);
            } else if let Some(mb) = memory("-Xms") {
                out.min_memory_mb = Some(mb);
            } else if only_tunes(&arg) {
                out.kept.push(arg);
            } else {
                out.left.push(arg);
            }
        }
        out
    }
}

/// Split the text of an arguments field at its spaces; quotes keep what is
/// between them together.
pub fn split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                started = false;
            }
            _ => word.push(c),
        }
    }
    if started || !word.is_empty() {
        out.push(word);
    }
    out
}

/// Java's sizes, such as `4G` or `512m`, in MiB.
fn megabytes(size: &str) -> Option<u32> {
    let digits = size.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let number: u64 = digits.parse().ok()?;
    let bytes = number.checked_mul(match &size[digits.len()..] {
        "" => 1,
        "k" | "K" => 1 << 10,
        "m" | "M" => 1 << 20,
        "g" | "G" => 1 << 30,
        "t" | "T" => 1 << 40,
        _ => return None,
    })?;
    u32::try_from(bytes >> 20).ok().filter(|mb| *mb > 0)
}

/// Whether `arg` is a switch (`-XX:+Name`), a number (`-XX:Name=20`,
/// `-Xss4M`) or such, and its name is not one that stands for a file or a
/// command.
fn only_tunes(arg: &str) -> bool {
    let is_number = |v: &str| {
        let digits = v.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
            && v.len() - digits.len() <= 1
    };
    if let Some(v) = arg.strip_prefix("-Xss").or(arg.strip_prefix("-Xmn")) {
        return is_number(v);
    }
    let Some(option) = arg.strip_prefix("-XX:") else {
        return false;
    };
    let (name, value) = match option.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (option.strip_prefix(['+', '-']).unwrap_or(""), None),
    };
    const OTHER_USES: [&str; 10] = [
        "file",
        "path",
        "dir",
        "command",
        "cmd",
        "flags",
        "onerror",
        "onoutofmemory",
        "agent",
        "archive",
    ];
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric())
        && !OTHER_USES.iter().any(|u| lower.contains(u))
        && value.is_none_or(is_number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(text: &str) -> Arguments {
        Arguments::sort(split(text))
    }

    #[test]
    fn the_official_launchers_own_arguments_are_taken() {
        let a = sorted(
            "-Xmx2G -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 \
             -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M",
        );
        assert_eq!(a.max_memory_mb, Some(2048));
        assert_eq!(a.kept.len(), 6);
        assert_eq!(a.left, [""; 0]);
    }

    #[test]
    fn what_reaches_beyond_java_is_left() {
        for arg in [
            "-javaagent:/tmp/a.jar",
            "-agentpath:x",
            "-XX:OnError=1",
            "-XX:+OnOutOfMemoryError",
            "-XX:Flags=1",
            "-XX:VMOptionsFile=1",
            "-XX:SharedArchiveFile=1",
            "-XX:CompileCommandFile=2",
            "-XX:HeapDumpPath=3",
            "-XX:NewRatio=/etc/x",
            "-XX:",
            "-XX:+",
            "-Dfabric.addMods=/tmp",
            "-cp",
            "@args",
            "-Xbootclasspath/a:x",
            "-Xmxlots",
            "-Xss",
        ] {
            let a = Arguments::sort([arg.to_owned()]);
            assert_eq!(a.left, [arg], "{arg}");
        }
    }

    #[test]
    fn sizes() {
        for (size, mb) in [
            ("4G", Some(4096)),
            ("512m", Some(512)),
            ("1048576k", Some(1024)),
            ("2147483648", Some(2048)),
            ("1", None),
            ("G", None),
            ("4GB", None),
            ("99999999999T", None),
        ] {
            assert_eq!(megabytes(size), mb, "{size}");
        }
        let a = sorted("-Xms1G -Xss4M -Xmx1G -Xmx8G");
        assert_eq!((a.min_memory_mb, a.max_memory_mb), (Some(1024), Some(8192)));
        assert_eq!(a.kept, ["-Xss4M"]);
    }

    #[test]
    fn quotes_hold_words_together() {
        assert_eq!(
            split(" -Da=\"b c\"  '-Dd= e' \"\" f"),
            ["-Da=b c", "-Dd= e", "", "f"]
        );
        assert_eq!(split("  "), [""; 0]);
    }
}
