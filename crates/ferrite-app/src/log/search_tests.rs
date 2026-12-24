use super::super::{Limits, LogStream};
use super::*;

fn query(text: &str) -> Query {
    Query::new(text).unwrap()
}

/// All matches, found one after the other from the row `from` on.
fn walk(log: &LogBuffer, q: &Query, from: u64, direction: Direction) -> Vec<Match> {
    let mut found = Vec::new();
    let mut cursor = log.cursor_at(from, direction).unwrap();
    loop {
        // One chunk at a time, to go on in the middle too.
        let m = match log.find(q, cursor, &Counted::default(), 1) {
            Found::NotYet(on) => {
                cursor = on;
                continue;
            }
            Found::Nothing => return found,
            Found::Match(m) => m,
        };
        if found.first() == Some(&m) {
            return found;
        }
        found.push(m);
        cursor = log.cursor_from(m, direction);
    }
}

fn counted(log: &LogBuffer, q: &Query, chunks: usize) -> Counted {
    let mut counted = Counted::default();
    while !counted.is_complete(log) {
        counted.add(log.count_on(q, counted.next(), chunks));
    }
    counted
}

/// 10,000 lines with a needle in every thousandth, most of them on disk.
fn haystack() -> (tempfile::TempDir, LogBuffer) {
    let dir = tempfile::tempdir().unwrap();
    let limits = Limits {
        memory: 150_000,
        memory_without_file: 0,
        free: 0,
    };
    let log = LogBuffer::with_limits(Some(dir.path().into()), limits);
    for i in 0..10_000 {
        let needle = if i % 1000 == 500 { "NEEDLE" } else { "" };
        let hay = "h".repeat(80);
        log.push(LogStream::Stdout, format!("{i} {hay} {needle}"));
    }
    while log.lock().in_memory > limits.memory {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (dir, log)
}

#[test]
fn goes_through_every_match_both_ways() {
    let (_dir, log) = haystack();
    assert!(log.chunks() > 10);
    let q = query("needle");
    let rows =
        |found: &[Match]| -> Vec<u64> { found.iter().map(|m| log.row_of(*m).unwrap()).collect() };
    let down = walk(&log, &q, 4000, Direction::Down);
    assert_eq!(
        rows(&down),
        [4500, 5500, 6500, 7500, 8500, 9500, 500, 1500, 2500, 3500]
    );
    let up = walk(&log, &q, 4000, Direction::Up);
    assert_eq!(
        rows(&up),
        [3500, 2500, 1500, 500, 9500, 8500, 7500, 6500, 5500, 4500]
    );
    assert!(walk(&log, &query("pin"), 0, Direction::Down).is_empty());

    let counted = counted(&log, &q, 3);
    assert_eq!(counted.total(), 10);
    let places: Vec<_> = down.iter().map(|m| counted.place(&log, &q, *m)).collect();
    assert_eq!(places, [5, 6, 7, 8, 9, 10, 1, 2, 3, 4].map(Some));
    // What was counted saves reading: the chunks with a match are enough
    // to come from one to the next, and the one that is not full.
    for m in down {
        let cursor = log.cursor_from(m, Direction::Down);
        assert!(matches!(log.find(&q, cursor, &counted, 3), Found::Match(_)));
    }
}

#[test]
fn counts_the_lines_that_come_later() {
    let log = LogBuffer::default();
    let q = query("tick");
    assert!(log.cursor_at(0, Direction::Down).is_none());
    log.push(LogStream::Stdout, "tick tock tick");
    let mut c = counted(&log, &q, 10);
    assert_eq!(c.total(), 2);
    log.push(LogStream::Stdout, "Tick");
    assert!(!c.is_complete(&log));
    c.add(log.count_on(&q, c.next(), 10));
    assert_eq!(c.total(), 3);
    for i in 0..5000 {
        log.push(
            LogStream::Stdout,
            format!("tick {i} ........................"),
        );
    }
    c.add(log.count_on(&q, c.next(), 1));
    assert!(!c.is_complete(&log) && c.total() > 3);
    c.add(log.count_on(&q, c.next(), 100));
    assert!(c.is_complete(&log));
    assert_eq!(c.total(), 5003);
}

#[test]
fn finds_words_as_they_are_written() {
    let log = LogBuffer::default();
    log.push(LogStream::Stdout, "a.b (C) アップデート Ünï");
    log.push(LogStream::Stdout, "aXb");
    let count = |text| counted(&log, &query(text), 9).total();
    assert_eq!(count("a.B"), 1);
    assert_eq!(count("(c)"), 1);
    assert_eq!(count("アップ"), 1);
    assert_eq!(count("ÜNÏ"), 1);
    assert_eq!(count("\\"), 0);
    assert!(Query::new("").is_none());
}

#[test]
fn a_match_can_go_on_in_the_next_row() {
    let log = LogBuffer::default();
    log.push(LogStream::Stdout, "first");
    let long = format!("{}needle{}", "x".repeat(8 * 1024 - 3), "y".repeat(50));
    log.push(LogStream::Stdout, long);
    log.push(LogStream::Stdout, "needle");
    let shown = log.matches(&query("needle"), 0..log.rows());
    let rows: Vec<_> = shown.iter().map(|s| (s.row, s.bytes.clone())).collect();
    assert_eq!(rows, [(1, 8189..8192), (2, 0..3), (3, 0..6)]);
    assert_eq!(shown[0].part_of, shown[1].part_of);
    assert_ne!(shown[1].part_of, shown[2].part_of);
    // The rows alone give the same.
    assert_eq!(log.matches(&query("needle"), 2..3), shown[1..2]);
    assert_eq!(log.shown(shown[0].part_of), shown[..2]);
}
