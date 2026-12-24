//! A stretch of a log: the unit that is kept, written to disk, read back
//! and searched.

use std::ops::Range;

use super::LogStream;

/// A chunk is full at the end of the line that brings it to this size.
pub(super) const FULL: usize = 64 * 1024;
/// ... or in the middle of a line that is longer than this.
const LARGEST: usize = 1024 * 1024;
/// A longer line goes on in another row, as text that long is slow to lay
/// out.
const LONGEST_ROW: usize = 8 * 1024;

/// Lines of a log, cut into rows. The text has a line feed after each
/// line, and none where a line only goes on in the next row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chunk {
    text: String,
    rows: Vec<Start>,
}

/// Where a row starts in the text, times four, plus its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Start(u32);

impl Start {
    fn new(at: usize, stream: LogStream) -> Self {
        let stream = match stream {
            LogStream::Stdout => 0,
            LogStream::Stderr => 1,
            LogStream::Launcher => 2,
        };
        Self((at as u32) << 2 | stream)
    }

    fn at(self) -> usize {
        (self.0 >> 2) as usize
    }

    fn stream(self) -> LogStream {
        match self.0 & 3 {
            0 => LogStream::Stdout,
            1 => LogStream::Stderr,
            _ => LogStream::Launcher,
        }
    }
}

impl Chunk {
    /// Add as much of `line` as fits, and return what does not.
    pub(super) fn push<'a>(&mut self, stream: LogStream, mut line: &'a str) -> Option<&'a str> {
        loop {
            self.rows.push(Start::new(self.text.len(), stream));
            if line.len() <= LONGEST_ROW {
                self.text.push_str(line);
                self.text.push('\n');
                return None;
            }
            let (row, rest) = line.split_at(boundary(line, LONGEST_ROW));
            self.text.push_str(row);
            line = rest;
            if self.text.len() >= LARGEST {
                return Some(line);
            }
        }
    }

    pub(super) fn is_full(&self) -> bool {
        self.text.len() >= FULL
    }

    /// The bytes that it takes in memory and on disk, about.
    pub(super) fn size(&self) -> usize {
        self.text.len() + self.rows.len() * size_of::<Start>()
    }

    /// The whole text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many rows there are.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Where the row `index` is in the text, without its line feed.
    pub fn row(&self, index: usize) -> Range<usize> {
        let start = self.rows[index].at();
        let end = self.rows.get(index + 1);
        let end = end.map_or(self.text.len(), |next| next.at());
        let line_feed = self.text[start..end].ends_with('\n');
        start..end - usize::from(line_feed)
    }

    pub fn stream(&self, index: usize) -> LogStream {
        self.rows[index].stream()
    }

    /// The row with the byte `at` of the text.
    pub fn row_at(&self, at: usize) -> usize {
        self.rows
            .partition_point(|r| r.at() <= at)
            .saturating_sub(1)
    }

    pub(super) fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.size());
        for start in &self.rows {
            bytes.extend(start.0.to_le_bytes());
        }
        bytes.extend(self.text.as_bytes());
        bytes
    }

    /// The other way round; `None` when these are not the bytes of a chunk
    /// with that many rows.
    pub(super) fn from_bytes(mut bytes: Vec<u8>, rows: usize) -> Option<Self> {
        let starts = rows * size_of::<Start>();
        if starts > bytes.len() {
            return None;
        }
        let text = bytes.split_off(starts);
        let chunk = Self {
            rows: bytes
                .chunks_exact(size_of::<Start>())
                .map(|b| Start(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
                .collect(),
            text: String::from_utf8(text).ok()?,
        };
        let fits = chunk.rows.is_sorted_by_key(|r| r.at())
            && chunk
                .rows
                .iter()
                .all(|r| chunk.text.is_char_boundary(r.at()));
        fits.then_some(chunk)
    }
}

/// The last place at or before `at` where `text` can be cut.
fn boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(chunk: &Chunk) -> Vec<(LogStream, &str)> {
        (0..chunk.len())
            .map(|i| (chunk.stream(i), &chunk.text()[chunk.row(i)]))
            .collect()
    }

    #[test]
    fn gives_back_its_rows() {
        let mut c = Chunk::default();
        for (stream, line) in [
            (LogStream::Stdout, "one"),
            (LogStream::Stderr, ""),
            (LogStream::Launcher, "三つ目"),
        ] {
            assert_eq!(c.push(stream, line), None);
        }
        assert_eq!(c.text(), "one\n\n三つ目\n");
        assert_eq!(
            rows(&c),
            [
                (LogStream::Stdout, "one"),
                (LogStream::Stderr, ""),
                (LogStream::Launcher, "三つ目")
            ]
        );
        assert_eq!([0, 3, 4, 5, 8].map(|at| c.row_at(at)), [0, 0, 1, 2, 2]);
        assert_eq!(Chunk::from_bytes(c.to_bytes(), 3), Some(c.clone()));
        // Not what was written.
        for broken in [Vec::new(), vec![0xff; 40]] {
            assert_eq!(Chunk::from_bytes(broken, 3), None);
        }
    }

    #[test]
    fn a_long_line_goes_on_in_other_rows() {
        let mut c = Chunk::default();
        let line = "長い行".repeat(2000);
        assert_eq!(c.push(LogStream::Stderr, &line), None);
        assert_eq!(c.len(), 3);
        assert_eq!(rows(&c).iter().map(|r| r.1).collect::<String>(), line);
        assert!(rows(&c).iter().all(|r| r.0 == LogStream::Stderr));
        assert_eq!(c.text(), format!("{line}\n"));

        // A line that is too long for a chunk.
        let huge = "x".repeat(3 * LARGEST);
        let rest = Chunk::default().push(LogStream::Stdout, &huge).unwrap();
        assert_eq!(rest.len(), 2 * LARGEST);
    }
}
