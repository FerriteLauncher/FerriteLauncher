//! Searching a whole log.
//!
//! A log can have more matches than fit in memory, so no list of them is
//! made. They are counted per chunk, and looked for from one to the next.

use std::ops::Range;
use std::sync::Arc;

use super::{Chunk, LogBuffer};

/// Words to look for. Upper and lower case are the same.
#[derive(Debug, Clone)]
pub struct Query(regex::Regex);

impl Query {
    /// `None` when there is nothing to look for, or too much.
    pub fn new(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let pattern = regex::RegexBuilder::new(&regex::escape(text))
            .case_insensitive(true)
            .build();
        pattern.ok().map(Self)
    }

    fn all<'a>(&'a self, chunk: &'a Chunk) -> impl Iterator<Item = Range<usize>> + 'a {
        self.0.find_iter(chunk.text()).map(|m| m.range())
    }

    fn count(&self, chunk: &Chunk) -> u32 {
        self.all(chunk).count() as u32
    }
}

/// A place in a log where the words are. It stays the same when lines are
/// added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    chunk: usize,
    start: usize,
    end: usize,
}

/// The part of a match in a row that shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub row: u64,
    /// The bytes of the row.
    pub bytes: Range<usize>,
    pub part_of: Match,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
}

/// How far a search for the next match is.
#[derive(Debug, Clone)]
pub struct Cursor {
    direction: Direction,
    chunk: usize,
    /// In this chunk, only matches from here on, or before here.
    within: Option<usize>,
    /// The chunks to look in, the first one a second time at the end.
    left: usize,
}

#[derive(Debug, Clone)]
pub enum Found {
    Match(Match),
    Nothing,
    /// Not yet; go on from here.
    NotYet(Cursor),
}

/// How many matches there are, as far as they were counted.
#[derive(Debug, Clone, Default)]
pub struct Counted {
    /// In each full chunk from the first one on.
    full: Vec<u32>,
    in_full: u64,
    /// In the chunk after those, when they are all that are full, and how
    /// many rows the log had then.
    open: Option<(u32, u64)>,
}

/// What [`LogBuffer::count_on`] found.
#[derive(Debug)]
pub struct MoreCounted {
    full: Vec<u32>,
    open: Option<(u32, u64)>,
}

impl Counted {
    pub fn total(&self) -> u64 {
        self.in_full + self.open.map_or(0, |(n, _)| u64::from(n))
    }

    /// Whether all rows of `log` are counted.
    pub fn is_complete(&self, log: &LogBuffer) -> bool {
        self.open.is_some_and(|(_, rows)| rows == log.rows())
    }

    /// Whether all rows were counted that the log had at the last count.
    pub fn has_seen_the_end(&self) -> bool {
        self.open.is_some()
    }

    /// The chunk to go on with.
    pub fn next(&self) -> usize {
        self.full.len()
    }

    pub fn add(&mut self, more: MoreCounted) {
        self.in_full += more.full.iter().map(|n| u64::from(*n)).sum::<u64>();
        self.full.extend(more.full);
        self.open = more.open;
    }

    /// Which one `found` is, counted from one, once that is known.
    pub fn place(&self, log: &LogBuffer, query: &Query, found: Match) -> Option<u64> {
        let known = found.chunk < self.full.len()
            || (found.chunk == self.full.len() && self.open.is_some());
        if !known {
            return None;
        }
        let before = self.full[..found.chunk].iter().map(|n| u64::from(*n));
        let chunk = log.chunk(found.chunk, true)?;
        let within = query.all(&chunk).take_while(|m| m.start <= found.start);
        Some(before.sum::<u64>() + within.count() as u64)
    }
}

impl LogBuffer {
    /// Count the matches from the chunk `from` on, in about `chunks` of
    /// them.
    pub fn count_on(&self, query: &Query, from: usize, chunks: usize) -> MoreCounted {
        let mut more = MoreCounted {
            full: Vec::new(),
            open: None,
        };
        for index in from..from + chunks {
            let (rows, last) = {
                let state = self.lock();
                (state.rows + state.open.len() as u64, state.full.len())
            };
            let chunk = self.chunk(index, false);
            let n = chunk.map_or(0, |c| query.count(&c));
            if index >= last {
                // Lines added since are counted the next time.
                more.open = Some((n, rows));
                break;
            }
            more.full.push(n);
        }
        more
    }

    /// Look for the next match from the row `row` on.
    pub fn cursor_at(&self, row: u64, direction: Direction) -> Option<Cursor> {
        let (chunk, first, _) = self.lock().chunk_with(row)?;
        let within = self
            .chunk(chunk, true)
            .map(|c| c.row((row - first) as usize).start);
        Some(self.cursor(chunk, within, direction))
    }

    /// Look for the match after or before `from`.
    pub fn cursor_from(&self, from: Match, direction: Direction) -> Cursor {
        let within = match direction {
            Direction::Down => from.end,
            Direction::Up => from.start,
        };
        self.cursor(from.chunk, Some(within), direction)
    }

    fn cursor(&self, chunk: usize, within: Option<usize>, direction: Direction) -> Cursor {
        Cursor {
            direction,
            chunk,
            within,
            left: self.chunks() + 1,
        }
    }

    /// Look for a match in at most `chunks` chunks, going on at the other
    /// end of the log. Chunks that are `counted` to have none are skipped.
    pub fn find(
        &self,
        query: &Query,
        mut cursor: Cursor,
        counted: &Counted,
        chunks: usize,
    ) -> Found {
        let all = self.chunks();
        let mut read = 0;
        while cursor.left > 0 {
            if read == chunks {
                return Found::NotYet(cursor);
            }
            let Cursor { chunk, within, .. } = cursor;
            if counted.full.get(chunk) != Some(&0) {
                read += 1;
                let text = self.chunk(chunk, false).unwrap_or_default();
                let mut matches = query.all(&text);
                let found = match cursor.direction {
                    Direction::Down => matches.find(|m| within.is_none_or(|at| m.start >= at)),
                    Direction::Up => matches
                        .take_while(|m| within.is_none_or(|at| m.start < at))
                        .last(),
                };
                if let Some(Range { start, end }) = found {
                    return Found::Match(Match { chunk, start, end });
                }
            }
            cursor.within = None;
            cursor.left -= 1;
            cursor.chunk = match cursor.direction {
                Direction::Down => (chunk + 1) % all,
                Direction::Up => chunk.checked_sub(1).unwrap_or(all - 1),
            };
        }
        Found::Nothing
    }

    /// The row that `found` starts in.
    pub fn row_of(&self, found: Match) -> Option<u64> {
        self.shown(found).first().map(|s| s.row)
    }

    /// The rows that `found` is in.
    pub fn shown(&self, found: Match) -> Vec<Shown> {
        let Some(chunk) = self.chunk(found.chunk, true) else {
            return Vec::new();
        };
        let first = {
            let state = self.lock();
            let full = state.full.get(found.chunk);
            full.map_or(state.rows, |k| k.first_row)
        };
        in_rows(&chunk, first, found).collect()
    }

    /// The matches in `rows`.
    pub fn matches(&self, query: &Query, rows: Range<u64>) -> Vec<Shown> {
        let mut shown = Vec::new();
        let mut at = rows.start;
        while at < rows.end {
            let Some((index, first, len)) = self.lock().chunk_with(at) else {
                break;
            };
            let chunk: Arc<Chunk> = self.chunk(index, true).unwrap_or_default();
            let matches = query.all(&chunk).map(|m| Match {
                chunk: index,
                start: m.start,
                end: m.end,
            });
            let parts = matches.flat_map(|m| in_rows(&chunk, first, m));
            shown.extend(parts.filter(|s| rows.contains(&s.row)));
            at = first + len as u64;
        }
        shown
    }
}

/// The parts of `found` in the rows of `chunk`, whose first row is `first`.
fn in_rows(chunk: &Chunk, first: u64, found: Match) -> impl Iterator<Item = Shown> + '_ {
    (chunk.row_at(found.start)..chunk.len())
        .map(move |index| (index, chunk.row(index)))
        .take_while(move |(_, row)| row.start < found.end)
        .map(move |(index, row)| Shown {
            row: first + index as u64,
            bytes: found.start.max(row.start) - row.start..found.end.min(row.end) - row.start,
            part_of: found,
        })
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
