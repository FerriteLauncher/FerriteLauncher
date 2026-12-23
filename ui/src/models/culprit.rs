//! What a running search for problem mods has shown so far, for the Mods
//! tab. The search itself is `ferrite_app::flows::culprit`.

use ferrite_app::flows::culprit::{Crash, CulpritEvent, Reply};
use ferrite_app::jobs::Sender;
use ferrite_launcher::{CulpritAttempt, CulpritSearch};

/// The state of a search while its job runs.
pub struct CulpritRun {
    pub search: CulpritSearch,
    /// The start being made: its number, and which mods it has.
    pub start: Option<(usize, CulpritAttempt)>,
    /// Set while the player has to say what that start showed.
    pub ask: Option<Asked>,
    replies: Sender<(usize, Reply)>,
}

/// Why the player is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub running: bool,
    pub crash: Option<Crash>,
}

impl CulpritRun {
    pub fn new(search: CulpritSearch, replies: Sender<(usize, Reply)>) -> Self {
        Self {
            search,
            start: None,
            ask: None,
            replies,
        }
    }

    /// Pass on what the player says about the start they are asked about.
    pub fn reply(&mut self, reply: Reply) {
        if let (Some(_), Some((number, _))) = (self.ask.take(), &self.start) {
            // Without a receiver the search has just ended.
            let _ = self.replies.try_send((*number, reply));
        }
    }

    /// Take in what happened, except the events of the launch.
    pub fn apply(&mut self, event: &CulpritEvent) {
        match event {
            CulpritEvent::Start { number, attempt } => {
                self.start = Some((*number, attempt.clone()));
                self.ask = None;
            }
            CulpritEvent::Ask { running, crash, .. } => {
                self.ask = Some(Asked {
                    running: *running,
                    crash: crash.clone(),
                });
            }
            CulpritEvent::Answered(start) => {
                self.search.starts.push(start.clone());
                self.ask = None;
            }
            CulpritEvent::TakenBack(_) => {
                self.search.starts.pop();
                self.ask = None;
            }
            CulpritEvent::Play(_) | CulpritEvent::Copying(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ferrite_launcher::{
        AnsweredBy, CulpritOutcome, CulpritPurpose, CulpritStart, CulpritTrial,
    };

    use super::*;

    fn run() -> (CulpritRun, async_channel::Receiver<(usize, Reply)>) {
        let search = serde_json::from_value(serde_json::json!({
            "schema": 1, "problem": "other", "world": null, "started": 0, "jars": [],
            "starts": [],
        }))
        .unwrap();
        let (send, replies) = ferrite_app::jobs::channel();
        (CulpritRun::new(search, send), replies)
    }

    fn begins(number: usize) -> CulpritEvent {
        CulpritEvent::Start {
            number,
            attempt: CulpritAttempt {
                purpose: CulpritPurpose::Narrow,
                mods: BTreeSet::new(),
                suspects: BTreeSet::new(),
                starts_left: 3,
            },
        }
    }

    const ASK: CulpritEvent = CulpritEvent::Ask {
        number: 1,
        running: true,
        crash: None,
    };

    #[test]
    fn a_question_is_answered_once() {
        let (mut run, replies) = run();
        let yes = Reply::Answer(CulpritOutcome::Happens);
        // Nothing was asked yet.
        run.apply(&begins(1));
        run.reply(yes);
        assert!(replies.try_recv().is_err());

        run.apply(&ASK);
        assert!(run.ask.is_some());
        run.reply(yes);
        // A second press comes too late.
        run.reply(Reply::Undo);
        assert_eq!(replies.try_recv(), Ok((1, yes)));
        assert!(replies.try_recv().is_err());
    }

    #[test]
    fn answers_are_counted_and_taken_back() {
        let (mut run, _replies) = run();
        let start = CulpritStart {
            trial: CulpritTrial {
                mods: BTreeSet::new(),
                outcome: CulpritOutcome::Gone,
            },
            by: AnsweredBy::Launcher,
            crash: None,
        };
        run.apply(&begins(1));
        run.apply(&ASK);
        run.apply(&CulpritEvent::Answered(start.clone()));
        assert!(run.ask.is_none());
        assert_eq!(run.search.starts, std::slice::from_ref(&start));
        run.apply(&begins(2));
        assert_eq!(run.start.as_ref().map(|s| s.0), Some(2));
        run.apply(&CulpritEvent::TakenBack(start));
        assert!(run.search.starts.is_empty());
    }
}
