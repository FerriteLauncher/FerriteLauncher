//! Selecting text of a console with the mouse.
//!
//! What is selected is known by its place in the log and not on the screen,
//! so it stays the same while lines are added and while it is scrolled out
//! of sight.

use std::ops::Range;

use ferrite_app::log::Spot;

/// What the mouse selects at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Letter,
    Word,
    Row,
}

impl Unit {
    /// The unit of the first, second and third click at one place.
    pub fn of_click(count: usize) -> Self {
        match count % 3 {
            1 => Unit::Letter,
            2 => Unit::Word,
            _ => Unit::Row,
        }
    }

    /// The unit around `spot`, which is in a row with `text`.
    fn around(self, spot: Spot, text: &str) -> Range<Spot> {
        let byte = text.floor_char_boundary(spot.byte);
        let part = match self {
            Unit::Letter => byte..byte,
            Unit::Word => word_at(text, byte),
            Unit::Row => 0..text.len(),
        };
        let at = |byte| Spot { byte, ..spot };
        at(part.start)..at(part.end)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    unit: Unit,
    /// Where it was begun, and where the mouse is.
    begin: Range<Spot>,
    head: Range<Spot>,
}

impl Selection {
    /// Begin at `spot`, which is in a row with `text`.
    pub fn new(spot: Spot, text: &str, unit: Unit) -> Self {
        let begin = unit.around(spot, text);
        Self {
            unit,
            head: begin.clone(),
            begin,
        }
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }

    pub fn all(rows: u64) -> Self {
        let last = Spot {
            row: rows.saturating_sub(1),
            byte: usize::MAX,
        };
        Self {
            unit: Unit::Letter,
            begin: Spot::default()..Spot::default(),
            head: last..last,
        }
    }

    /// Go on to `spot`, which is in a row with `text`.
    pub fn extend(&mut self, spot: Spot, text: &str) {
        self.head = self.unit.around(spot, text);
    }

    pub fn range(&self) -> Range<Spot> {
        self.begin.start.min(self.head.start)..self.begin.end.max(self.head.end)
    }

    pub fn is_empty(&self) -> bool {
        self.range().is_empty()
    }

    /// The bytes of the row `row` that are selected, if it has a part in
    /// it, and whether the selection goes on in the next row. A byte behind
    /// the end of the row stands for that end.
    pub fn in_row(&self, row: u64) -> Option<(Range<usize>, bool)> {
        let Range { start, end } = self.range();
        if self.is_empty() || row < start.row || row > end.row {
            return None;
        }
        let from = if row == start.row { start.byte } else { 0 };
        let goes_on = row < end.row;
        let to = if goes_on { usize::MAX } else { end.byte };
        Some((from..to, goes_on))
    }
}

/// The word with the byte `at`, or the spaces or signs there.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    // Behind the last letter, it is the last word.
    let Some(here) = text[at..].chars().next().or(text.chars().next_back()) else {
        return at..at;
    };
    let same = |c: &char| kind(*c) == kind(here);
    let before = text[..at].chars().rev().take_while(same);
    let after = text[at..].chars().take_while(same);
    let len = |c: char| c.len_utf8();
    at - before.map(len).sum::<usize>()..at + after.map(len).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(row: u64, byte: usize) -> Spot {
        Spot { row, byte }
    }

    #[test]
    fn finds_words() {
        let text = "[main/INFO]: 日本語 a_b";
        let word = |at| &text[word_at(text, at)];
        assert_eq!([0, 1, 5, 6, 10].map(word), ["[", "main", "/", "INFO", "]:"]);
        assert_eq!(
            [12, 16, 23, text.len()].map(word),
            [" ", "日本語", "a_b", "a_b"]
        );
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn goes_both_ways_from_where_it_began() {
        let mut s = Selection::new(spot(5, 3), "one two", Unit::Letter);
        assert!(s.is_empty());
        assert_eq!(s.in_row(5), None);
        s.extend(spot(7, 1), "three");
        assert_eq!(s.range(), spot(5, 3)..spot(7, 1));
        assert_eq!(s.in_row(4), None);
        assert_eq!(s.in_row(5), Some((3..usize::MAX, true)));
        assert_eq!(s.in_row(6), Some((0..usize::MAX, true)));
        assert_eq!(s.in_row(7), Some((0..1, false)));
        s.extend(spot(2, 4), "zero");
        assert_eq!(s.range(), spot(2, 4)..spot(5, 3));

        // Whole words, with the one it began at.
        let mut s = Selection::new(spot(5, 5), "one two three", Unit::Word);
        assert_eq!(s.range(), spot(5, 4)..spot(5, 7));
        s.extend(spot(5, 1), "one two three");
        assert_eq!(s.range(), spot(5, 0)..spot(5, 7));
        s.extend(spot(5, 9), "one two three");
        assert_eq!(s.range(), spot(5, 4)..spot(5, 13));

        assert_eq!(Selection::all(3).in_row(2), Some((0..usize::MAX, false)));
        assert!(!Selection::all(1).is_empty());
    }
}
