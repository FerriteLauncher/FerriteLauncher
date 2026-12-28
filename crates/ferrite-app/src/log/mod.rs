//! The output of a game or a server, from its first line on.
//!
//! There is no limit to how long a log gets, but to what it takes in
//! memory: the newest lines stay there, and older ones move to a file and
//! are read back when they are looked at. The file has no name (or on
//! Windows, goes away with its last handle), so it is gone when the log
//! is dropped, and when Ferrite ends in any way.
//!
//! When the lines cannot be written, for example because the disk is full,
//! more of them stay in memory and Ferrite tries again. Only when that
//! gets too much as well, the oldest ones that were not written are lost,
//! and counted.

mod chunk;
mod disk;
pub mod files;
mod search;

use std::collections::VecDeque;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub use chunk::Chunk;
use disk::OverflowFile;
pub use search::{Counted, Cursor, Direction, Found, Match, MoreCounted, Query, Shown};

/// Where a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStream {
    Stdout,
    Stderr,
    /// Written by the launcher itself (start, exit, warnings).
    Launcher,
}

impl From<ferrite_process::Stream> for LogStream {
    fn from(s: ferrite_process::Stream) -> Self {
        match s {
            ferrite_process::Stream::Stdout => LogStream::Stdout,
            ferrite_process::Stream::Stderr => LogStream::Stderr,
            ferrite_process::Stream::Sandbox => LogStream::Launcher,
        }
    }
}

impl LogStream {
    /// A line of a process as the log keeps it: the sandbox's own lines say
    /// that they are its.
    pub fn line(stream: ferrite_process::Stream, line: &str) -> (LogStream, String) {
        match stream {
            ferrite_process::Stream::Sandbox => (LogStream::Launcher, format!("Sandbox: {line}")),
            other => (other.into(), line.to_owned()),
        }
    }
}

/// What a log may take, in bytes.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Kept in memory; what is older goes to the file.
    memory: usize,
    /// Kept in memory while the file cannot be written.
    memory_without_file: usize,
    /// Left free on the disk, for the worlds the game saves.
    free: u64,
}

const LIMITS: Limits = Limits {
    memory: 8 << 20,
    memory_without_file: 64 << 20,
    free: 256 << 20,
};

/// After this time the file is tried again, or sooner when there are more
/// lines.
const TRY_AGAIN: Duration = Duration::from_secs(1);

/// Chunks read back from the file that stay at hand.
const AT_HAND: usize = 16;

/// All lines of a log. Clones share them, so that other threads can read
/// or search a log while lines are added.
#[derive(Debug, Clone)]
pub struct LogBuffer(Arc<Owner>);

/// Ends the writing when the last [`LogBuffer`] of a log is dropped.
#[derive(Debug)]
struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.more.notify_all();
    }
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    /// There may be something to write, or the log is closed.
    more: Condvar,
    folder: Option<PathBuf>,
    limits: Limits,
}

#[derive(Debug, Default)]
struct State {
    /// The full chunks.
    full: Vec<Kept>,
    /// The chunk that lines are added to.
    open: Arc<Chunk>,
    /// The rows of the full chunks.
    rows: u64,
    lines: u64,
    /// The first of the full chunks that is still in memory.
    unwritten: usize,
    /// The bytes of the full chunks in memory.
    in_memory: usize,
    file: Option<Arc<OverflowFile>>,
    /// Chunks that were read back, the last used one last.
    at_hand: VecDeque<(usize, Arc<Chunk>)>,
    writing: bool,
    closed: bool,
    lost: u64,
    trouble: Option<String>,
}

#[derive(Debug)]
struct Kept {
    first_row: u64,
    rows: usize,
    size: usize,
    place: Place,
}

#[derive(Debug)]
enum Place {
    Memory(Arc<Chunk>),
    /// At this position in the file.
    File(u64),
    Lost,
}

/// A row of a log.
#[derive(Debug, Clone)]
pub struct Row {
    chunk: Arc<Chunk>,
    index: usize,
}

impl Row {
    pub fn text(&self) -> &str {
        &self.chunk.text()[self.chunk.row(self.index)]
    }

    pub fn stream(&self) -> LogStream {
        self.chunk.stream(self.index)
    }
}

/// A place in a log: before the byte `byte` of the row `row`. A byte behind
/// the end of the row stands for that end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub row: u64,
    pub byte: usize,
}

impl Default for LogBuffer {
    /// A log that stays in memory.
    fn default() -> Self {
        Self::with_limits(None, LIMITS)
    }
}

impl LogBuffer {
    /// A log that puts what does not fit in memory in a file in `folder`,
    /// which is made when it is needed.
    pub fn new(folder: PathBuf) -> Self {
        Self::with_limits(Some(folder), LIMITS)
    }

    fn with_limits(folder: Option<PathBuf>, limits: Limits) -> Self {
        Self(Arc::new(Owner(Arc::new(Shared {
            state: Mutex::default(),
            more: Condvar::new(),
            folder,
            limits,
        }))))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.0.lock()
    }

    /// Add a line, or several when there are line feeds in `text`.
    pub fn push(&self, stream: LogStream, text: impl AsRef<str>) {
        let text = text.as_ref();
        let mut state = self.lock();
        for line in text.strip_suffix('\n').unwrap_or(text).split('\n') {
            state.lines += 1;
            let mut rest = Some(line);
            while let Some(line) = rest {
                rest = Arc::make_mut(&mut state.open).push(stream, line);
                if rest.is_some() || state.open.is_full() {
                    self.close_chunk(&mut state);
                }
            }
        }
    }

    fn close_chunk(&self, state: &mut State) {
        let chunk = std::mem::take(&mut state.open);
        state.full.push(Kept {
            first_row: state.rows,
            rows: chunk.len(),
            size: chunk.size(),
            place: Place::Memory(chunk.clone()),
        });
        state.rows += chunk.len() as u64;
        state.in_memory += chunk.size();
        let shared = &self.0.0;
        if shared.folder.is_none() || state.in_memory <= shared.limits.memory {
            return;
        }
        if state.writing {
            shared.more.notify_all();
        } else {
            let writer = shared.clone();
            let started = std::thread::Builder::new()
                .name("ferrite-log".into())
                .spawn(move || writer.write());
            match started {
                Ok(_) => state.writing = true,
                Err(e) => state.trouble = Some(e.to_string()),
            }
        }
        if state.trouble.is_some() {
            while state.in_memory > shared.limits.memory_without_file {
                state.lose_oldest();
            }
        }
    }

    /// How many rows there are. A row is a line, or a part of a very long
    /// one.
    pub fn rows(&self) -> u64 {
        let state = self.lock();
        state.rows + state.open.len() as u64
    }

    pub fn lines(&self) -> u64 {
        self.lock().lines
    }

    /// The rows that could not be kept.
    pub fn lost(&self) -> u64 {
        self.lock().lost
    }

    /// Why older lines cannot be written to the disk now.
    pub fn trouble(&self) -> Option<String> {
        self.lock().trouble.clone()
    }

    /// These rows; `None` for one that could not be kept.
    pub fn get(&self, rows: Range<u64>) -> Vec<Option<Row>> {
        let mut found = Vec::new();
        let mut at = rows.start;
        while at < rows.end {
            let Some((index, first, len)) = self.lock().chunk_with(at) else {
                break;
            };
            let chunk = self.chunk(index, true);
            let end = rows.end.min(first + len as u64);
            found.extend((at..end).map(|row| {
                let chunk = chunk.clone()?;
                let index = (row - first) as usize;
                Some(Row { chunk, index })
            }));
            at = end;
        }
        found
    }

    /// How many chunks there are, with the one that lines are added to.
    pub fn chunks(&self) -> usize {
        self.lock().full.len() + 1
    }

    /// The chunk `index`, unless it could not be kept. `again` tells that
    /// it is likely to be read again soon.
    fn chunk(&self, index: usize, again: bool) -> Option<Arc<Chunk>> {
        let (file, at, size, rows) = {
            let mut state = self.lock();
            let Some(kept) = state.full.get(index) else {
                return (index == state.full.len()).then(|| state.open.clone());
            };
            let (size, rows) = (kept.size, kept.rows);
            match &kept.place {
                Place::Memory(chunk) => return Some(chunk.clone()),
                Place::Lost => return None,
                Place::File(at) => {
                    let at = *at;
                    if let Some(i) = state.at_hand.iter().position(|(i, _)| *i == index) {
                        let used = state.at_hand.remove(i)?;
                        state.at_hand.push_back(used.clone());
                        return Some(used.1);
                    }
                    (state.file.clone()?, at, size, rows)
                }
            }
        };
        // Not while the log is locked: the game's next lines wait for it.
        let chunk = Arc::new(Chunk::from_bytes(file.read(at, size).ok()?, rows)?);
        if again {
            let mut state = self.lock();
            if state.at_hand.len() == AT_HAND {
                state.at_hand.pop_front();
            }
            state.at_hand.push_back((index, chunk.clone()));
        }
        Some(chunk)
    }

    /// Go through the lines from the first one on, until `each` returns
    /// `false`. Lines that could not be kept are left out.
    pub fn for_each_row(&self, mut each: impl FnMut(&str) -> bool) {
        let mut index = 0;
        while index < self.chunks() {
            if let Some(chunk) = self.chunk(index, false) {
                for row in 0..chunk.len() {
                    if !each(&chunk.text()[chunk.row(row)]) {
                        return;
                    }
                }
            }
            index += 1;
        }
    }

    /// The text, one line after the other: all of it, or the newest part
    /// of about `most` bytes. Tells whether it is all of it.
    pub fn text(&self, most: usize) -> (String, bool) {
        let end = Spot {
            row: u64::MAX,
            byte: 0,
        };
        self.text_between(Spot::default(), end, most)
    }

    /// The same for the text from `from` to `to`.
    pub fn text_between(&self, from: Spot, to: Spot, most: usize) -> (String, bool) {
        let (first, start, last, size) = {
            let state = self.lock();
            let index_of = |row| state.chunk_with(row).map(|(index, ..)| index);
            let Some(first) = index_of(from.row).filter(|_| from < to) else {
                return (String::new(), true);
            };
            let last = index_of(to.row).unwrap_or(state.full.len());
            let size_of =
                |index: usize| state.full.get(index).map_or(state.open.size(), |k| k.size);
            let (mut start, mut size) = (last, size_of(last));
            while start > first && size + size_of(start - 1) <= most {
                start -= 1;
                size += size_of(start);
            }
            (first, start, last, size)
        };
        let mut text = String::with_capacity(size);
        for index in start..=last {
            let (first_row, rows) = {
                let state = self.lock();
                let kept = state.full.get(index);
                kept.map_or((state.rows, 0), |k| (k.first_row, k.rows))
            };
            let Some(chunk) = self.chunk(index, false) else {
                text.push_str(&format!("[{rows} lines could not be kept]\n"));
                continue;
            };
            let place = |spot: Spot| {
                let index = spot.row.checked_sub(first_row)?;
                let row = (index < chunk.len() as u64).then(|| chunk.row(index as usize))?;
                Some(row.start.saturating_add(spot.byte).min(row.end))
            };
            let begin = if index == first { place(from) } else { None };
            let end = if index == last { place(to) } else { None };
            // Not in the middle of a letter.
            let part = begin.unwrap_or(0)..end.unwrap_or(chunk.text().len());
            text.push_str(chunk.text().get(part).unwrap_or_default());
        }
        (text, start == first)
    }
}

impl State {
    /// The chunk with the row `row`: its index, its first row and how many
    /// it has.
    fn chunk_with(&self, row: u64) -> Option<(usize, u64, usize)> {
        if row >= self.rows {
            let len = self.open.len();
            return (row < self.rows + len as u64).then_some((self.full.len(), self.rows, len));
        }
        let index = self.full.partition_point(|k| k.first_row <= row) - 1;
        let kept = &self.full[index];
        Some((index, kept.first_row, kept.rows))
    }

    fn lose_oldest(&mut self) {
        let kept = &mut self.full[self.unwritten];
        kept.place = Place::Lost;
        self.lost += kept.rows as u64;
        self.in_memory -= kept.size;
        self.unwritten += 1;
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // What a panic left behind can still be read.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Write the oldest chunks to the file until the log is closed.
    fn write(&self) {
        let mut state = self.lock();
        while !state.closed {
            if state.in_memory <= self.limits.memory {
                state = self
                    .more
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let index = state.unwritten;
            let Place::Memory(chunk) = &state.full[index].place else {
                unreachable!("written chunks are before the unwritten ones");
            };
            let (chunk, file) = (chunk.clone(), state.file.clone());
            drop(state);
            let written = self.write_chunk(&chunk, file);
            state = self.lock();
            match written {
                Ok((file, at)) => {
                    state.file = Some(file);
                    state.trouble = None;
                    // It may have been given up meanwhile.
                    if state.unwritten == index {
                        state.full[index].place = Place::File(at);
                        state.in_memory -= chunk.size();
                        state.unwritten += 1;
                    }
                }
                Err(e) => {
                    state.trouble = Some(disk::reason(&e));
                    let (guard, _) = self
                        .more
                        .wait_timeout(state, TRY_AGAIN)
                        .unwrap_or_else(PoisonError::into_inner);
                    state = guard;
                }
            }
        }
    }

    fn write_chunk(
        &self,
        chunk: &Chunk,
        file: Option<Arc<OverflowFile>>,
    ) -> std::io::Result<(Arc<OverflowFile>, u64)> {
        let folder = self.folder.as_deref().unwrap_or(".".as_ref());
        let file = match file {
            Some(file) => file,
            None => Arc::new(OverflowFile::create(folder)?),
        };
        let at = file.append(&chunk.to_bytes(), self.limits.free, folder)?;
        Ok((file, at))
    }
}

#[cfg(test)]
mod tests;
