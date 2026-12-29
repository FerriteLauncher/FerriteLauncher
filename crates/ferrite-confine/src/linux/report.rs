//! Tells the launcher what a game was refused and what a watched game tried,
//! a line each. Until the launcher's channel is attached, lines wait.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ferrite_sandbox::access::{Attempt, Target};

/// How many different refusals are told; the game could try without end.
const MAX_TOLD: usize = 200;
/// The same for what a watched game tries.
const MAX_TRIED: usize = 2000;
/// How often the counts of what was tried again are told.
const COUNTS_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
pub struct Reporter {
    state: Mutex<Told>,
}

#[derive(Debug, Default)]
struct Told {
    channel: Option<UnixStream>,
    waiting: Vec<String>,
    refused: HashSet<String>,
    tried: HashMap<Target, Tried>,
}

#[derive(Debug, Clone, Copy)]
struct Tried {
    allowed: bool,
    times: u64,
    is_told: bool,
}

impl Told {
    fn tell(&mut self, line: &str) {
        let line = format!("{line}\n");
        match &mut self.channel {
            Some(channel) => {
                let _ = channel.write_all(line.as_bytes());
            }
            None => self.waiting.push(line),
        }
    }
}

impl Reporter {
    pub fn new() -> Arc<Self> {
        Arc::new(Reporter::default())
    }

    fn state(&self) -> MutexGuard<'_, Told> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lines that wait.
    #[cfg(test)]
    pub fn waiting(&self) -> Vec<String> {
        let lines = &self.state().waiting;
        lines.iter().map(|l| l.trim_end().to_owned()).collect()
    }

    /// Send what waits, and from now on every line, to `channel`.
    pub fn attach(&self, mut channel: UnixStream) {
        let mut told = self.state();
        for line in told.waiting.drain(..) {
            let _ = channel.write_all(line.as_bytes());
        }
        told.channel = Some(channel);
    }

    /// Tell that the game was refused `what`, unless that was told.
    pub fn refused(&self, what: String) {
        let mut told = self.state();
        if told.refused.len() > MAX_TOLD || !told.refused.insert(what.clone()) {
            return;
        }
        match told.refused.len() > MAX_TOLD {
            true => told.tell("more was refused; it is not listed"),
            false => told.tell(&format!("refused {what}")),
        }
    }

    /// Tell that the game tried to reach `target`. When it does again, only
    /// the count is told, by [`Reporter::tell_counts`].
    pub fn tried(&self, target: Target, allowed: bool) {
        let mut told = self.state();
        if let Some(before) = told.tried.get_mut(&target) {
            before.times += 1;
            before.is_told = false;
            if before.allowed == allowed {
                return;
            }
            before.allowed = allowed;
        } else if told.tried.len() >= MAX_TRIED {
            return;
        } else {
            let first = Tried {
                allowed,
                times: 1,
                is_told: false,
            };
            told.tried.insert(target.clone(), first);
        }
        let tried = told.tried.get_mut(&target).map(|t| {
            t.is_told = true;
            t.times
        });
        let line = Attempt {
            target,
            allowed,
            times: tried.unwrap_or(1),
        }
        .to_line();
        told.tell(&line);
    }

    /// Tell what was tried again since the last time.
    pub fn tell_counts(&self) {
        let mut told = self.state();
        let mut lines = Vec::new();
        for (target, tried) in &mut told.tried {
            if !std::mem::replace(&mut tried.is_told, true) {
                lines.push(
                    Attempt {
                        target: target.clone(),
                        allowed: tried.allowed,
                        times: tried.times,
                    }
                    .to_line(),
                );
            }
        }
        for line in lines {
            told.tell(&line);
        }
    }

    /// Keep telling the counts, from a thread that never ends.
    pub fn keep_counting(self: &Arc<Self>) -> std::io::Result<()> {
        let this = self.clone();
        std::thread::Builder::new().spawn(move || {
            loop {
                std::thread::sleep(COUNTS_EVERY);
                this.tell_counts();
            }
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;

    fn told(reporter: &Reporter) -> UnixStream {
        let (ours, theirs) = UnixStream::pair().unwrap();
        reporter.attach(ours);
        theirs
    }

    fn all(reporter: &Reporter, mut theirs: UnixStream) -> Vec<String> {
        reporter.state().channel = None;
        let mut text = String::new();
        theirs.read_to_string(&mut text).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn each_refusal_is_told_once() {
        let reporter = Reporter::new();
        reporter.refused("a".into());
        reporter.refused("a".into());
        let theirs = told(&reporter);
        reporter.refused("b".into());
        for i in 0..2 * MAX_TOLD {
            reporter.refused(format!("x{i}"));
        }
        let lines = all(&reporter, theirs);
        assert_eq!(lines[..2], ["refused a", "refused b"]);
        assert_eq!(lines.len(), MAX_TOLD + 1);
        assert!(lines.last().unwrap().starts_with("more was refused"));
    }

    #[test]
    fn what_is_tried_again_is_counted() {
        let reporter = Reporter::new();
        let theirs = told(&reporter);
        let file = Target::File {
            path: "/home/u/x".into(),
            write: false,
        };
        for _ in 0..3 {
            reporter.tried(file.clone(), false);
        }
        reporter.tell_counts();
        reporter.tell_counts();
        reporter.tried(file.clone(), true);
        reporter.tell_counts();
        let told: Vec<_> = all(&reporter, theirs)
            .iter()
            .map(|l| Attempt::in_line(l).unwrap())
            .map(|a| (a.allowed, a.times))
            .collect();
        assert_eq!(told, [(false, 1), (false, 3), (true, 4)]);
    }
}
