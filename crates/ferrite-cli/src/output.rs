//! Lines printed while a game or server runs.
//!
//! Its two streams are printed from two threads, and Ferrite's own messages
//! from a third. `println!` and `eprintln!` may write a line and its newline
//! separately, so when both go to one place (a terminal, `2>&1`) a line of
//! another thread could land between them. Here each line is one write.

use std::io::Write;

use ferrite_process::Stream;

/// Print `line` and its newline to `stream`. Like `println!`, it panics
/// when the stream can't be written to.
pub fn line(stream: Stream, line: &str) {
    let (name, result) = match stream {
        Stream::Stdout => ("stdout", write_line(&mut std::io::stdout().lock(), line)),
        Stream::Stderr => ("stderr", write_line(&mut std::io::stderr().lock(), line)),
        Stream::Sandbox => (
            "stderr",
            write_line(&mut std::io::stderr().lock(), &format!("Sandbox: {line}")),
        ),
    };
    if let Err(e) = result {
        panic!("failed printing to {name}: {e}");
    }
}

fn write_line(out: &mut impl Write, line: &str) -> std::io::Result<()> {
    out.write_all(format!("{line}\n").as_bytes())
}

/// `eprintln!` for messages printed beside the log.
macro_rules! note {
    ($($arg:tt)*) => {
        $crate::output::line(::ferrite_process::Stream::Stderr, &format!($($arg)*))
    };
}
pub(crate) use note;

#[cfg(test)]
mod tests {
    use super::*;

    /// Keeps what each write brought.
    struct Writes(Vec<String>);

    impl Write for Writes {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.push(String::from_utf8(buf.to_vec()).unwrap());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_line_and_its_newline_are_one_write() {
        // Unbuffered, as stderr is.
        let mut out = Writes(Vec::new());
        write_line(&mut out, "one").unwrap();
        write_line(&mut out, "").unwrap();
        assert_eq!(out.0, ["one\n", "\n"]);

        // Line-buffered, as stdout is; the second line is longer than the
        // buffer.
        let long = "x".repeat(3000);
        let mut out = std::io::LineWriter::new(Writes(Vec::new()));
        write_line(&mut out, "one").unwrap();
        write_line(&mut out, &long).unwrap();
        assert_eq!(out.get_ref().0, ["one\n".to_owned(), format!("{long}\n")]);
    }
}
