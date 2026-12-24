use std::time::Instant;

use super::*;

const NONE: Limits = Limits {
    memory: 0,
    memory_without_file: 0,
    free: 0,
};

/// Lines of about 100 bytes.
fn fill(log: &LogBuffer, lines: Range<u32>) {
    for i in lines {
        log.push(LogStream::Stdout, line(i));
    }
}

fn line(i: u32) -> String {
    format!("line {i} {}", "x".repeat(90))
}

fn wait(log: &LogBuffer, done: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !done(&log.lock()) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{:?}",
            log.trouble()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn texts(log: &LogBuffer, rows: Range<u64>) -> Vec<Option<String>> {
    let rows = log.get(rows).into_iter();
    rows.map(|r| r.map(|r| r.text().to_owned())).collect()
}

#[test]
fn every_line_can_be_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("cache/logs");
    let limits = Limits {
        memory: 200_000,
        ..NONE
    };
    let log = LogBuffer::with_limits(Some(folder.clone()), limits);
    log.push(LogStream::Launcher, "first");
    assert!(!folder.exists());
    fill(&log, 0..20_000);
    log.push(LogStream::Stderr, "two\nlines\n");
    assert_eq!((log.rows(), log.lines()), (20_003, 20_003));
    wait(&log, |s| s.in_memory <= limits.memory);
    assert!(log.lock().unwritten > 20);

    let rows = log.get(0..2);
    let row = rows[0].as_ref().unwrap();
    assert_eq!((row.text(), row.stream()), ("first", LogStream::Launcher));
    for at in [0, 700, 10_000, 19_990] {
        let expected: Vec<_> = (at..at + 10).map(|i| Some(line(i))).collect();
        let at = u64::from(at) + 1;
        assert_eq!(texts(&log, at..at + 10), expected);
    }
    assert_eq!(
        texts(&log, 20_001..20_010),
        [Some("two".into()), Some("lines".into())]
    );
    assert!(log.lock().at_hand.len() <= AT_HAND);

    let mut count = 0;
    log.for_each_row(|_| {
        count += 1;
        true
    });
    assert_eq!(count, 20_003);
    let (all, complete) = log.text(usize::MAX);
    assert!(complete);
    assert_eq!(all.lines().count(), 20_003);
    assert!(all.starts_with("first\nline 0 ") && all.ends_with("\ntwo\nlines\n"));
    let (newest, complete) = log.text(500_000);
    assert!(!complete && all.ends_with(&newest) && newest.len() > 300_000);
    // Nothing is left to clean up, whatever happens to Ferrite.
    #[cfg(unix)]
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}

#[test]
fn the_writer_ends_with_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let log = LogBuffer::with_limits(Some(dir.path().into()), NONE);
    fill(&log, 0..2000);
    wait(&log, |s| s.in_memory == 0);
    let shared = Arc::downgrade(&log.0.0);
    let reader = log.clone();
    drop(log);
    assert_eq!(texts(&reader, 0..1), [Some(line(0))]);
    drop(reader);
    let start = Instant::now();
    while shared.upgrade().is_some() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_full_disk_loses_the_oldest_lines_only_when_memory_runs_out() {
    let dir = tempfile::tempdir().unwrap();
    // A file is where the folder should be.
    let folder = dir.path().join("logs");
    std::fs::write(&folder, "").unwrap();
    let limits = Limits {
        memory: 100_000,
        memory_without_file: 1_000_000,
        free: 0,
    };
    let log = LogBuffer::with_limits(Some(folder.clone()), limits);
    fill(&log, 0..5000);
    wait(&log, |s| s.trouble.is_some());
    assert_eq!(log.lost(), 0);
    assert_eq!(texts(&log, 0..1), [Some(line(0))]);

    fill(&log, 5000..20_000);
    let lost = log.lost();
    assert!((8000..12_000).contains(&lost), "{lost}");
    assert!(log.lock().in_memory <= limits.memory_without_file);
    // The others stay where they were.
    assert_eq!(
        texts(&log, lost - 1..lost + 1),
        [None, Some(line(lost as u32))]
    );
    let (text, complete) = log.text(usize::MAX);
    assert!(complete && text.starts_with('['));
    assert_eq!(
        text.lines().filter(|l| l.starts_with("line")).count() as u64,
        20_000 - lost
    );

    // Once there is room, the rest is written.
    std::fs::remove_file(&folder).unwrap();
    wait(&log, |s| {
        s.trouble.is_none() && s.in_memory <= limits.memory
    });
    fill(&log, 20_000..21_000);
    assert_eq!(log.lost(), lost);
    assert_eq!(texts(&log, lost..lost + 1), [Some(line(lost as u32))]);
}

#[test]
fn leaves_room_on_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let limits = Limits {
        free: u64::MAX,
        ..NONE
    };
    let log = LogBuffer::with_limits(Some(dir.path().into()), limits);
    fill(&log, 0..700);
    wait(&log, |s| s.trouble.is_some());
    assert_eq!(log.trouble().unwrap(), "the disk is almost full");
}
