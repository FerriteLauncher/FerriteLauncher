//! What a build that failed says about why.

use std::collections::VecDeque;

/// How much of the output is kept to look for the reason.
const KEPT: usize = 2000;
/// The most lines that the reason takes.
const LINES: usize = 24;

/// The last lines of an output.
#[derive(Debug, Default)]
pub(crate) struct Tail(VecDeque<String>);

impl Tail {
    pub fn push(&mut self, line: &str) {
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0.push_back(line.to_owned());
    }

    pub fn lines(&mut self) -> &[String] {
        self.0.make_contiguous()
    }
}

/// The lines of `output` that say why a build failed: what the compiler and
/// Gradle or Maven name as the error, and otherwise how it ends.
pub fn what_failed(output: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // `Main.java:3: error: ...` with the line it is about and a mark below.
    let is_error = |l: &str| {
        let l = l.trim_start();
        l.contains(": error: ") || l.starts_with("e: ") || l.starts_with("[ERROR] ")
    };
    let mut i = 0;
    while i < output.len() && out.len() < LINES / 2 {
        if is_error(&output[i]) {
            let about = output[i + 1..].iter().take(2);
            let about = about.take_while(|l| l.starts_with([' ', '\t']) && !is_error(l));
            let lines: Vec<String> = std::iter::once(&output[i]).chain(about).cloned().collect();
            i += lines.len();
            // Gradle repeats them.
            if !out.contains(&lines[0]) {
                out.extend(lines);
            }
        } else {
            i += 1;
        }
    }
    if let Some(at) = output.iter().position(|l| l == "* What went wrong:") {
        let said = output[at + 1..].iter().take_while(|l| !l.starts_with("* "));
        let said = said.filter(|l| !l.trim().is_empty() && !out.contains(*l));
        let said: Vec<String> = said.take(LINES / 2).cloned().collect();
        out.extend(said);
    }
    if out.is_empty() {
        let full = output.iter().filter(|l| !l.trim().is_empty());
        let full: Vec<&String> = full.collect();
        let last = &full[full.len().saturating_sub(LINES / 2)..];
        out.extend(last.iter().map(|l| (*l).clone()));
    }
    out.truncate(LINES);
    out
}
