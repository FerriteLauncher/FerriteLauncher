//! Ferrite's own Rich Presence on Discord: while a game is played, the
//! player's Discord profile says so ("Playing Minecraft", what is played and
//! for how long).
//!
//! It is Ferrite that talks to Discord, through the local connection that
//! the Discord app opens for programs on the same computer
//! ([`ipc`]). The game and its mods take no part: a sandboxed game cannot
//! reach Discord, and nothing here makes an exception for it.
//!
//! [`Presence`] does the talking on a thread of its own, so a Discord that
//! is not running, starts late, or stops in between never holds up Ferrite
//! or a game. What is to be shown is handed over with [`Presence::show`];
//! the thread connects when there is something to show, tries again every
//! little while when Discord is not there, and takes the presence down when
//! there is nothing to show any more or Ferrite ends.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod ipc;

/// Ferrite's application on Discord. Its name is what Discord shows
/// ("Playing Ferrite") unless an [`Activity`] has its own. An application id is no secret: every program
/// that shows a presence sends its own to the local Discord app.
pub const FERRITE_APPLICATION_ID: &str = "1588139710910308404";

/// Discord takes at most this many characters in a line of text.
const MAX_TEXT: usize = 128;

/// What the profile shows while a game is played.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Activity {
    /// What is played, in place of the application's name.
    pub name: Option<String>,
    /// The first line under the name.
    pub details: Option<String>,
    /// The second line.
    pub state: Option<String>,
    /// Since when it is played; Discord counts the time up from it.
    pub started: Option<SystemTime>,
    /// The `https` address of the picture beside the lines, or the key of
    /// one that was uploaded to the application. Discord loads it itself.
    pub large_image: Option<String>,
    /// The small picture in the corner of the large one.
    pub small_image: Option<String>,
    /// What the small picture says when it is pointed at.
    pub small_text: Option<String>,
}

impl Activity {
    /// The `activity` of a `SET_ACTIVITY` command.
    pub fn to_json(&self) -> serde_json::Value {
        let mut a = serde_json::Map::new();
        // 0: "Playing".
        a.insert("type".into(), 0.into());
        if let Some(n) = self.name.as_deref().and_then(line) {
            a.insert("name".into(), n.into());
        }
        if let Some(d) = self.details.as_deref().and_then(line) {
            a.insert("details".into(), d.into());
        }
        if let Some(s) = self.state.as_deref().and_then(line) {
            a.insert("state".into(), s.into());
        }
        if let Some(at) = self.started {
            let secs = at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            a.insert("timestamps".into(), serde_json::json!({ "start": secs }));
        }
        let mut assets = serde_json::Map::new();
        if let Some(image) = &self.large_image {
            assets.insert("large_image".into(), image.as_str().into());
        }
        if let Some(image) = &self.small_image {
            assets.insert("small_image".into(), image.as_str().into());
        }
        if let Some(text) = self.small_text.as_deref().and_then(line) {
            assets.insert("small_text".into(), text.into());
        }
        if !assets.is_empty() {
            a.insert("assets".into(), assets.into());
        }
        serde_json::Value::Object(a)
    }
}

/// `text` as Discord takes a line: without surrounding blanks, at most
/// [`MAX_TEXT`] characters, and at least two (Discord turns down shorter
/// ones, so a single letter is put in quotes). `None` when nothing is left.
pub fn line(text: &str) -> Option<String> {
    let text = text.trim();
    match text.chars().count() {
        0 => None,
        1 => Some(format!("\u{201c}{text}\u{201d}")),
        n if n > MAX_TEXT => {
            let mut cut: String = text.chars().take(MAX_TEXT - 1).collect();
            cut.push('\u{2026}');
            Some(cut)
        }
        _ => Some(text.to_owned()),
    }
}

/// How long to wait before Discord is looked for again.
const RETRY: Duration = Duration::from_secs(15);
/// How often a shown presence is sent again, which is also how a Discord
/// that was restarted gets it back.
const REFRESH: Duration = Duration::from_secs(60);

/// Shows an [`Activity`] on Discord from a thread of its own. Dropping it
/// takes the presence down.
pub struct Presence {
    send: mpsc::Sender<Option<Activity>>,
}

impl Presence {
    /// Start the thread for the application `application_id`. Nothing
    /// connects before there is something to show.
    pub fn start(application_id: impl Into<String>) -> Presence {
        Self::start_with(application_id.into(), ipc::Connection::open)
    }

    fn start_with<C: Connect>(application_id: String, connect: C) -> Presence {
        let (send, receive) = mpsc::channel();
        let worker = Worker {
            application_id,
            connect,
            receive,
            connection: None,
            wanted: None,
            sent: None,
        };
        // A thread that cannot be started leaves Discord without a
        // presence, and Ferrite as it is.
        let _ = std::thread::Builder::new()
            .name("discord-presence".into())
            .spawn(move || worker.run());
        Presence { send }
    }

    /// Show `activity`, or nothing. Returns at once.
    pub fn show(&self, activity: Option<Activity>) {
        let _ = self.send.send(activity);
    }
}

/// Opens a connection to Discord (a seam for the tests).
trait Connect: Send + 'static {
    type Conn: Talk;
    fn connect(&mut self, application_id: &str) -> std::io::Result<Self::Conn>;
}

/// What the thread asks of a connection.
trait Talk: Send {
    fn set_activity(&mut self, activity: Option<&Activity>) -> std::io::Result<()>;
}

impl<F> Connect for F
where
    F: FnMut(&str) -> std::io::Result<ipc::Connection> + Send + 'static,
{
    type Conn = ipc::Connection;
    fn connect(&mut self, application_id: &str) -> std::io::Result<ipc::Connection> {
        self(application_id)
    }
}

impl Talk for ipc::Connection {
    fn set_activity(&mut self, activity: Option<&Activity>) -> std::io::Result<()> {
        ipc::Connection::set_activity(self, activity)
    }
}

struct Worker<C: Connect> {
    application_id: String,
    connect: C,
    receive: mpsc::Receiver<Option<Activity>>,
    connection: Option<C::Conn>,
    /// What is to be shown.
    wanted: Option<Activity>,
    /// What was last sent on the connection, and when.
    sent: Option<(Option<Activity>, Instant)>,
}

impl<C: Connect> Worker<C> {
    fn run(mut self) {
        let mut wait = None;
        loop {
            let message = match wait {
                None => self
                    .receive
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
                Some(wait) => self.receive.recv_timeout(wait),
            };
            match message {
                Ok(activity) => {
                    // Only the newest of what is waiting counts.
                    self.wanted = self.receive.try_iter().last().unwrap_or(activity);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            wait = self.step();
        }
        // Ferrite ends: take the presence down. Discord would also do so
        // when the connection closes, but says nothing then.
        if let Some(mut c) = self.connection.take() {
            let _ = c.set_activity(None);
        }
    }

    /// Bring Discord in line with what is wanted. Returns how long to wait
    /// for news before the next step, or `None` to wait as long as it takes.
    fn step(&mut self) -> Option<Duration> {
        let Some(activity) = self.wanted.clone() else {
            // Nothing to show: take it down and let go of Discord.
            if let Some(mut c) = self.connection.take() {
                let _ = c.set_activity(None);
            }
            self.sent = None;
            return None;
        };
        let fresh = matches!(&self.sent, Some((a, at))
            if a.as_ref() == Some(&activity) && at.elapsed() < REFRESH);
        if fresh {
            let (_, at) = self.sent.as_ref().expect("fresh means sent");
            return Some(REFRESH.saturating_sub(at.elapsed()));
        }
        if self.connection.is_none() {
            match self.connect.connect(&self.application_id) {
                Ok(c) => self.connection = Some(c),
                // Discord is not running, or not yet.
                Err(_) => return Some(RETRY),
            }
        }
        let c = self.connection.as_mut().expect("connected above");
        match c.set_activity(Some(&activity)) {
            Ok(()) => {
                self.sent = Some((Some(activity), Instant::now()));
                Some(REFRESH)
            }
            Err(_) => {
                // Discord went away; look for it again soon.
                self.connection = None;
                self.sent = None;
                Some(RETRY)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn lines_fit_what_discord_takes() {
        assert_eq!(line("  "), None);
        assert_eq!(line(" Survival "), Some("Survival".into()));
        assert_eq!(line("A"), Some("\u{201c}A\u{201d}".into()));
        let long = "x".repeat(200);
        let cut = line(&long).unwrap();
        assert_eq!(cut.chars().count(), MAX_TEXT);
        assert!(cut.ends_with('\u{2026}'));
        // Characters, not bytes.
        let wide = "あ".repeat(MAX_TEXT);
        assert_eq!(line(&wide), Some(wide.clone()));
    }

    #[test]
    fn the_activity_as_discord_reads_it() {
        let a = Activity {
            details: Some("Survival".into()),
            state: Some(" ".into()),
            started: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            ..Activity::default()
        };
        assert_eq!(
            a.to_json(),
            serde_json::json!({
                "type": 0,
                "details": "Survival",
                "timestamps": { "start": 1_700_000_000u64 },
            })
        );
        let a = Activity {
            name: Some("Minecraft".into()),
            large_image: Some("https://example.org/large.png".into()),
            small_image: Some("https://example.org/small.png".into()),
            small_text: Some("Ferrite".into()),
            ..Activity::default()
        };
        assert_eq!(
            a.to_json(),
            serde_json::json!({
                "type": 0,
                "name": "Minecraft",
                "assets": {
                    "large_image": "https://example.org/large.png",
                    "small_image": "https://example.org/small.png",
                    "small_text": "Ferrite",
                },
            })
        );
    }

    /// What the fake Discord was told, `None` for a presence taken down.
    type Told = Arc<Mutex<Vec<Option<String>>>>;

    struct Fake {
        running: Arc<Mutex<bool>>,
        told: Told,
    }

    struct FakeConn {
        running: Arc<Mutex<bool>>,
        told: Told,
    }

    impl Connect for Fake {
        type Conn = FakeConn;
        fn connect(&mut self, _: &str) -> std::io::Result<FakeConn> {
            if !*self.running.lock().unwrap() {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            Ok(FakeConn {
                running: self.running.clone(),
                told: self.told.clone(),
            })
        }
    }

    impl Talk for FakeConn {
        fn set_activity(&mut self, a: Option<&Activity>) -> std::io::Result<()> {
            if !*self.running.lock().unwrap() {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            let told = a.map(|a| a.details.clone().unwrap_or_default());
            self.told.lock().unwrap().push(told);
            Ok(())
        }
    }

    fn playing(what: &str) -> Option<Activity> {
        Some(Activity {
            details: Some(what.into()),
            ..Activity::default()
        })
    }

    fn worker(running: bool) -> (Worker<Fake>, mpsc::Sender<Option<Activity>>, Told) {
        let (send, receive) = mpsc::channel();
        let told = Told::default();
        let fake = Fake {
            running: Arc::new(Mutex::new(running)),
            told: told.clone(),
        };
        let w = Worker {
            application_id: FERRITE_APPLICATION_ID.into(),
            connect: fake,
            receive,
            connection: None,
            wanted: None,
            sent: None,
        };
        (w, send, told)
    }

    #[test]
    fn nothing_connects_while_nothing_is_played() {
        let (mut w, _send, told) = worker(true);
        assert_eq!(w.step(), None);
        assert!(w.connection.is_none());
        assert!(told.lock().unwrap().is_empty());
    }

    #[test]
    fn a_presence_is_shown_once_and_taken_down() {
        let (mut w, _send, told) = worker(true);
        w.wanted = playing("A world");
        assert_eq!(w.step(), Some(REFRESH));
        // The same again is not sent again before it is due.
        assert!(w.step().unwrap() <= REFRESH);
        w.wanted = None;
        assert_eq!(w.step(), None);
        assert!(w.connection.is_none());
        assert_eq!(*told.lock().unwrap(), [Some("A world".into()), None]);
    }

    #[test]
    fn a_discord_that_is_not_running_is_looked_for_again() {
        let (mut w, _send, told) = worker(false);
        w.wanted = playing("A world");
        assert_eq!(w.step(), Some(RETRY));
        assert!(told.lock().unwrap().is_empty());
        *w.connect.running.lock().unwrap() = true;
        assert_eq!(w.step(), Some(REFRESH));
        assert_eq!(*told.lock().unwrap(), [Some("A world".into())]);
    }

    #[test]
    fn a_discord_that_went_away_gets_it_back() {
        let (mut w, _send, told) = worker(true);
        w.wanted = playing("A world");
        w.step();
        *w.connect.running.lock().unwrap() = false;
        w.wanted = playing("Another");
        assert_eq!(w.step(), Some(RETRY));
        assert!(w.connection.is_none());
        *w.connect.running.lock().unwrap() = true;
        w.step();
        let told = told.lock().unwrap().clone();
        assert_eq!(told, [Some("A world".into()), Some("Another".into())]);
    }

    #[test]
    fn the_thread_takes_the_presence_down_when_dropped() {
        let (w, send, told) = worker(true);
        let thread = std::thread::spawn(move || w.run());
        send.send(playing("A world")).unwrap();
        drop(send);
        thread.join().unwrap();
        assert_eq!(*told.lock().unwrap(), [Some("A world".into()), None]);
    }

    #[test]
    fn showing_returns_at_once_without_discord() {
        let presence = Presence::start_with("1".into(), |_: &str| {
            Err(std::io::ErrorKind::NotFound.into())
        });
        let began = Instant::now();
        presence.show(playing("A world"));
        presence.show(None);
        drop(presence);
        assert!(began.elapsed() < Duration::from_secs(1));
    }
}
