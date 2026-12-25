//! How long profiles were played.
//!
//! Each profile has a directory of its own for this
//! (`play-time/<id>/`), apart from its settings: a game that ends writes
//! its time without touching settings that were changed meanwhile, and
//! any number of games can run at once, also from several launchers.
//!
//! * `games.jsonl` has one line for each game that ended.
//! * `<game>.running` is the time so far of a game that runs. Only the
//!   launcher that started the game writes it, again and again, so when the
//!   launcher is killed the time up to then stays. It counts like a line
//!   of `games.jsonl`; when both are there the longer time does.
//! * `before.json` is the time it was played in another launcher, from which
//!   it was copied. Those tell the sum only, so it is not of any game.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ferrite_paths::Layout;
use serde::{Deserialize, Serialize};

use crate::store::{ProfilesError, write_atomic};

/// How much play time passes between two writes of a game that runs.
pub const SAVE_EVERY: Duration = Duration::from_secs(30);

/// The most that is counted between two looks at a game that runs. A
/// longer break means that the computer slept: some systems' clocks go on
/// meanwhile.
const LONGEST_STEP: Duration = Duration::from_secs(10);

const RUNNING: &str = "running";

/// How long a profile was played, over all its games.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PlayTime {
    /// All of it, that in another launcher included.
    pub seconds: u64,
    /// How many games Ferrite started.
    pub games: u64,
    /// The seconds of it in the launcher it was copied from.
    pub before: u64,
}

impl PlayTime {
    /// So many seconds, with nothing known of the games.
    pub fn of_seconds(seconds: u64) -> Self {
        Self {
            seconds,
            ..Self::default()
        }
    }

    /// Whether it was played at all.
    pub fn is_some(&self) -> bool {
        self.games > 0 || self.before > 0
    }

    /// The part of it that Ferrite measured.
    pub fn here(&self) -> Self {
        Self {
            seconds: self.seconds.saturating_sub(self.before),
            games: self.games,
            before: 0,
        }
    }
}

/// The time in words: `under 1 min`, `45 min` or `12 h 5 min`.
impl fmt::Display for PlayTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let minutes = self.seconds / 60;
        match (minutes / 60, minutes % 60) {
            (0, 0) => f.write_str("under 1 min"),
            (0, m) => write!(f, "{m} min"),
            (h, 0) => write!(f, "{h} h"),
            (h, m) => write!(f, "{h} h {m} min"),
        }
    }
}

/// One game of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Game {
    /// Tells it from the profile's other games.
    game: String,
    /// Unix time (seconds) it was started.
    started: u64,
    seconds: u64,
}

/// The time in another launcher.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Before {
    seconds: u64,
}

/// Note that the profile `id` was played for `seconds` in another launcher
/// before it was copied. This takes the place of what was noted before.
pub fn set_before(layout: &Layout, id: &str, seconds: u64) -> Result<(), ProfilesError> {
    let mut bytes = serde_json::to_vec(&Before { seconds }).expect("serializable");
    bytes.push(b'\n');
    write_atomic(&layout.play_time_before_file(id), &bytes)
}

/// The play time of the profile `id`. What cannot be read counts as
/// nothing.
pub fn read(layout: &Layout, id: &str) -> PlayTime {
    let dir = layout.play_time_dir(id);
    let mut games: BTreeMap<String, u64> = BTreeMap::new();
    let mut add = |bytes: &[u8]| {
        for line in bytes.split(|b| *b == b'\n') {
            if let Ok(g) = serde_json::from_slice::<Game>(line) {
                let seconds = games.entry(g.game).or_default();
                *seconds = g.seconds.max(*seconds);
            }
        }
    };
    // The running ones first: one that ends in between is in both.
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == RUNNING) {
            add(&fs::read(&path).unwrap_or_default());
        }
    }
    add(&fs::read(layout.play_time_file(id)).unwrap_or_default());
    let before = fs::read(layout.play_time_before_file(id)).unwrap_or_default();
    let before = serde_json::from_slice::<Before>(&before).unwrap_or_default();
    PlayTime {
        seconds: games
            .values()
            .fold(before.seconds, |sum, s| sum.saturating_add(*s)),
        games: games.len() as u64,
        before: before.seconds,
    }
}

/// Whether a launcher, this one or another, writes down a game of the
/// profile `id` right now. In its first half minute a game is not noticed,
/// and one whose launcher was killed counts for a minute more.
pub fn is_running(layout: &Layout, id: &str) -> bool {
    let entries = fs::read_dir(layout.play_time_dir(id)).into_iter();
    entries.flatten().flatten().any(|entry| {
        let written = entry.metadata().and_then(|m| m.modified());
        entry.path().extension().is_some_and(|e| e == RUNNING)
            && written.is_ok_and(|t| t.elapsed().unwrap_or_default() < SAVE_EVERY * 2)
    })
}

/// Measures and records one game while it runs. Look at it often with
/// [`GameClock::tick`], and end it with [`GameClock::finish`]; without
/// that the time up to the last write stays recorded.
#[derive(Debug)]
pub struct GameClock {
    layout: Layout,
    profile: String,
    game: Game,
    looked: Instant,
    played: Duration,
    saved: Duration,
}

impl GameClock {
    /// A game of the profile `id` that started at `now`.
    pub fn start(layout: &Layout, id: &str, now: Instant) -> Self {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            layout: layout.clone(),
            profile: id.to_owned(),
            game: Game {
                game: game_id(since_epoch),
                started: since_epoch.as_secs(),
                seconds: 0,
            },
            looked: now,
            played: Duration::ZERO,
            saved: Duration::ZERO,
        }
    }

    /// Count the time up to `now`, and record it when enough has come
    /// together. An error leaves the clock as good as before; the next
    /// write has all of the time.
    pub fn tick(&mut self, now: Instant) -> Result<(), ProfilesError> {
        self.count(now);
        if self.played - self.saved < SAVE_EVERY {
            return Ok(());
        }
        self.saved = self.played;
        if self.profile_is_gone() {
            return Ok(());
        }
        write_atomic(&self.running_file(), &self.line())
    }

    /// Record the game, which ended at `now`.
    pub fn finish(mut self, now: Instant) -> Result<(), ProfilesError> {
        self.count(now);
        if self.profile_is_gone() {
            return Ok(());
        }
        let path = self.layout.play_time_file(&self.profile);
        append(&path, &self.line()).map_err(|source| ProfilesError::Io { path, source })?;
        // One that stays is not counted twice.
        let _ = fs::remove_file(self.running_file());
        Ok(())
    }

    fn count(&mut self, now: Instant) {
        self.played += now.saturating_duration_since(self.looked).min(LONGEST_STEP);
        self.looked = now;
        self.game.seconds = self.played.as_secs();
    }

    /// Deleted while the game ran. Its id may be given to a new profile,
    /// which was not played.
    fn profile_is_gone(&self) -> bool {
        !self.layout.profile_file(&self.profile).exists()
    }

    fn running_file(&self) -> PathBuf {
        self.layout
            .play_time_dir(&self.profile)
            .join(format!("{}.{RUNNING}", self.game.game))
    }

    fn line(&self) -> Vec<u8> {
        let mut line = serde_json::to_vec(&self.game).expect("serializable");
        line.push(b'\n');
        line
    }
}

/// A name for a game that started at this time. The count tells games apart
/// that this process starts at once: the clock of macOS only moves on every
/// microsecond.
fn game_id(since_epoch: Duration) -> String {
    static STARTED: AtomicU64 = AtomicU64::new(0);
    let count = STARTED.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    format!("{:x}-{process:x}-{count:x}", since_epoch.as_nanos())
}

/// Add `line` to the file in one write, below a line that was cut off.
fn append(path: &Path, line: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    let mut last = *b"\n";
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    if last == *b"\n" {
        file.write_all(line)
    } else {
        file.write_all(&[b"\n", line].concat())
    }
}

#[cfg(test)]
mod tests {
    use crate::ProfileEdit;
    use crate::store::ProfileStore;

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn setup() -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        store
            .create("PvP", "1.8.9", &ProfileEdit::default())
            .unwrap();
        (dir, store)
    }

    /// Look at the game each second for `seconds`.
    fn play(clock: &mut GameClock, from: Instant, seconds: u32) -> Instant {
        for s in 1..=seconds {
            clock.tick(from + SECOND * s).unwrap();
        }
        from + SECOND * seconds
    }

    fn total(store: &ProfileStore) -> (u64, u64) {
        let t = store.get("pvp").unwrap().play_time;
        (t.seconds, t.games)
    }

    #[test]
    fn in_words() {
        let words = |seconds| PlayTime::of_seconds(seconds).to_string();
        assert_eq!(words(59), "under 1 min");
        assert_eq!(words(60), "1 min");
        assert_eq!(words(3599), "59 min");
        assert_eq!(words(7200), "2 h");
        assert_eq!(words(123 * 3600 + 5 * 60 + 59), "123 h 5 min");
    }

    #[test]
    fn games_add_up() {
        let (_d, store) = setup();
        assert_eq!(total(&store), (0, 0));
        for seconds in [100, 7] {
            let now = Instant::now();
            let mut clock = GameClock::start(store.layout(), "pvp", now);
            let end = play(&mut clock, now, seconds);
            clock.finish(end).unwrap();
        }
        assert_eq!(total(&store), (107, 2));
        assert_eq!(store.list().unwrap().profiles[0].play_time.seconds, 107);
        assert!(!is_running(store.layout(), "pvp"));
        // Only the list of games is left.
        let files = fs::read_dir(store.layout().play_time_dir("pvp")).unwrap();
        assert_eq!(files.count(), 1);
    }

    #[test]
    fn time_in_another_launcher_is_added() {
        let (_d, store) = setup();
        let read = || store.get("pvp").unwrap().play_time;
        assert!(!read().is_some());
        set_before(store.layout(), "pvp", 7200).unwrap();
        let time = read();
        assert_eq!((time.seconds, time.games, time.before), (7200, 0, 7200));
        assert!(time.is_some());
        assert!(!is_running(store.layout(), "pvp"));

        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let end = play(&mut clock, now, 50);
        clock.finish(end).unwrap();
        // Noted once more, it does not count twice.
        set_before(store.layout(), "pvp", 7300).unwrap();
        let time = read();
        assert_eq!((time.seconds, time.games, time.before), (7350, 1, 7300));
        assert_eq!((time.here().seconds, time.here().games), (50, 1));

        assert!(!store.duplicate("pvp", "Copy").unwrap().play_time.is_some());
        fs::write(store.layout().play_time_before_file("pvp"), "{").unwrap();
        assert_eq!(total(&store), (50, 1));
        store.delete("pvp", false).unwrap();
        assert!(!store.layout().play_time_dir("pvp").exists());
    }

    #[test]
    fn a_killed_launcher_loses_little() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        play(&mut clock, now, 119);
        drop(clock);
        assert_eq!(total(&store), (90, 1));

        // The next game adds to it.
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let end = play(&mut clock, now, 5);
        clock.finish(end).unwrap();
        assert_eq!(total(&store), (95, 2));
    }

    #[test]
    fn games_started_in_the_same_moment_are_told_apart() {
        let moment = Duration::from_secs(1);
        assert_ne!(game_id(moment), game_id(moment));
    }

    #[test]
    fn games_at_once_all_count() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut a = GameClock::start(store.layout(), "pvp", now);
        let mut b = GameClock::start(store.layout(), "pvp", now);
        play(&mut a, now, 40);
        let end = play(&mut b, now, 65);
        assert_eq!(total(&store), (30 + 60, 2));
        b.finish(end).unwrap();
        a.finish(now + SECOND * 41).unwrap();
        assert_eq!(total(&store), (65 + 41, 2));
    }

    #[test]
    fn sleep_is_not_played() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let slept = play(&mut clock, now, 20) + SECOND * 8 * 3600;
        clock.tick(slept).unwrap();
        let end = play(&mut clock, slept, 20);
        clock.finish(end).unwrap();
        assert_eq!(total(&store), (20 + LONGEST_STEP.as_secs() + 20, 1));
    }

    #[test]
    fn a_game_that_is_in_both_files_counts_once() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let end = play(&mut clock, now, 35);
        assert!(is_running(store.layout(), "pvp"));
        let running = clock.running_file();
        let left = fs::read(&running).unwrap();
        clock.finish(end).unwrap();
        fs::write(&running, left).unwrap();
        assert_eq!(total(&store), (35, 1));
        // Its launcher was killed a while ago.
        let file = fs::File::options().write(true).open(&running).unwrap();
        file.set_modified(SystemTime::now() - SAVE_EVERY * 3)
            .unwrap();
        assert!(!is_running(store.layout(), "pvp"));
    }

    #[test]
    fn a_line_that_was_cut_off_is_passed_over() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let end = play(&mut clock, now, 5);
        let file = store.layout().play_time_file("pvp");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            "{\"game\":\"1\",\"started\":1,\"seconds\":10}\n{\"ga",
        )
        .unwrap();
        clock.finish(end).unwrap();
        assert_eq!(total(&store), (15, 2));
    }

    #[test]
    fn settings_changed_during_a_game_stay() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let end = play(&mut clock, now, 31);
        let edit = ProfileEdit {
            name: Some("Arena".into()),
            ..Default::default()
        };
        store.update("pvp", &edit).unwrap();
        clock.finish(end).unwrap();
        let profile = store.get("pvp").unwrap();
        assert_eq!(
            (profile.name.as_str(), profile.play_time.seconds),
            ("Arena", 31)
        );
        let text = fs::read_to_string(store.layout().profile_file("pvp")).unwrap();
        assert!(!text.contains("play_time"), "{text}");
    }

    #[test]
    fn copies_and_new_profiles_start_at_nothing() {
        let (_d, store) = setup();
        let now = Instant::now();
        let mut clock = GameClock::start(store.layout(), "pvp", now);
        let end = play(&mut clock, now, 40);
        let copy = store.duplicate("pvp", "Copy").unwrap();
        assert_eq!(copy.play_time, PlayTime::default());
        assert_eq!(
            store.get("pvp").unwrap().history_snapshot().play_time,
            PlayTime::default()
        );

        // Deleted while the game runs, and its id is used again.
        store.delete("pvp", false).unwrap();
        assert!(!store.layout().play_time_dir("pvp").exists());
        clock.finish(end).unwrap();
        assert!(!store.layout().play_time_dir("pvp").exists());
        store
            .create("PvP", "1.8.9", &ProfileEdit::default())
            .unwrap();
        assert_eq!(total(&store), (0, 0));
    }
}
