//! Reads tables out of an SQLite 3 database file.
//!
//! The Modrinth App keeps its instances in one. SQLite itself is not used,
//! because opening another program's database with it writes beside the
//! file: the app keeps a write-ahead log (WAL), and even a reader creates or
//! changes its `-shm` file, or folds the log into the database. What is here
//! only ever reads, and only the tables that are asked for; the same
//! database holds the accounts, whose tables are never looked at.
//!
//! The format is described at <https://www.sqlite.org/fileformat2.html>. A
//! database can change while it is read. [`Database::open`] keeps the log as
//! it was, and [`Database::is_unchanged`] tells whether the file is still
//! the one that was opened, so that the caller can read again.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Largest log that is read. The app's is folded in at a few megabytes.
const MAX_LOG: u64 = 512 << 20;
/// Largest value that is read.
const MAX_PAYLOAD: usize = 64 << 20;
const MAX_ROWS: usize = 1_000_000;
/// How deep a table's tree can be; real ones have three or four levels.
const MAX_DEPTH: usize = 20;

/// One value of a row.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// The JSON it holds, as text or in SQLite's binary form (JSONB).
    pub fn json(&self) -> Option<serde_json::Value> {
        match self {
            Value::Text(t) => serde_json::from_str(t).ok(),
            Value::Blob(b) => jsonb(b),
            _ => None,
        }
    }
}

/// A table that was read.
#[derive(Debug, Default)]
pub struct Table {
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

impl Table {
    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        self.rows.iter().map(|values| Row {
            columns: &self.columns,
            values,
        })
    }

    pub fn has(&self, column: &str) -> bool {
        self.columns.iter().any(|c| c.eq_ignore_ascii_case(column))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    columns: &'a [String],
    values: &'a [Value],
}

impl<'a> Row<'a> {
    /// The value in `column`; null when the table has no such column, or
    /// when the row is older than the column.
    pub fn get(&self, column: &str) -> &'a Value {
        self.columns
            .iter()
            .position(|c| c.eq_ignore_ascii_case(column))
            .and_then(|i| self.values.get(i))
            .unwrap_or(&Value::Null)
    }

    pub fn text(&self, column: &str) -> Option<&'a str> {
        self.get(column).text()
    }

    pub fn int(&self, column: &str) -> Option<i64> {
        self.get(column).int()
    }
}

/// What changes whenever the database does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    size: u64,
    modified: Option<SystemTime>,
    log: Option<(u64, Option<SystemTime>, Vec<u8>)>,
}

impl State {
    fn of(path: &Path) -> io::Result<State> {
        let meta = fs::metadata(path)?;
        let log = match File::open(log_path(path)) {
            Ok(mut f) => {
                let meta = f.metadata()?;
                let mut head = Vec::new();
                (&mut f).take(32).read_to_end(&mut head)?;
                Some((meta.len(), meta.modified().ok(), head))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(State {
            size: meta.len(),
            modified: meta.modified().ok(),
            log,
        })
    }
}

fn log_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push("-wal");
    name.into()
}

fn bad(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("not a readable SQLite database: {what}"),
    )
}

/// An open database.
#[derive(Debug)]
pub struct Database {
    path: PathBuf,
    file: File,
    page_size: usize,
    /// The part of a page that holds data.
    usable: usize,
    log: Vec<u8>,
    /// Where in `log` the newest content of a page is.
    logged: HashMap<u32, usize>,
    state: State,
    /// Name, first page and definition of each table.
    tables: Vec<(String, u32, String)>,
}

impl Database {
    pub fn open(path: &Path) -> io::Result<Database> {
        let state = State::of(path)?;
        let mut file = File::open(path)?;
        let mut head = [0; 100];
        file.read_exact(&mut head)
            .map_err(|_| bad("it is too short"))?;
        if !head.starts_with(b"SQLite format 3\0") {
            return Err(bad("the start is another one"));
        }
        let page_size = match u16::from_be_bytes([head[16], head[17]]) {
            1 => 65536,
            n if n >= 512 && n.is_power_of_two() => usize::from(n),
            _ => return Err(bad("the page size")),
        };
        // 1 is UTF-8, and 0 a database without a table.
        if head[59] > 1 || head[56..59] != [0; 3] {
            return Err(bad("the text is not UTF-8"));
        }
        let mut db = Database {
            path: path.to_owned(),
            file,
            page_size,
            usable: page_size - usize::from(head[20]),
            log: Vec::new(),
            logged: HashMap::new(),
            state,
            tables: Vec::new(),
        };
        if db.usable < 480 {
            return Err(bad("the page size"));
        }
        db.read_log()?;
        let mut tables = Vec::new();
        for (_, row) in db.read_tree(1)? {
            if let [
                Value::Text(kind),
                Value::Text(name),
                _,
                Value::Int(root),
                Value::Text(sql),
            ] = &row[..]
            {
                if let (true, Ok(root)) = (kind == "table", u32::try_from(*root)) {
                    tables.push((name.clone(), root, sql.clone()));
                }
            }
        }
        db.tables = tables;
        Ok(db)
    }

    /// Whether the file is as it was when it was opened.
    pub fn is_unchanged(&self) -> bool {
        State::of(&self.path).is_ok_and(|s| s == self.state)
    }

    /// The table `name`; `None` when there is none.
    pub fn table(&mut self, name: &str) -> io::Result<Option<Table>> {
        let Some((_, root, sql)) = self
            .tables
            .iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
        else {
            return Ok(None);
        };
        let (root, columns) = (*root, columns_of(sql));
        let rows = self.read_tree(root)?;
        Ok(Some(Table {
            columns: columns.iter().map(|c| c.name.clone()).collect(),
            rows: rows
                .into_iter()
                .map(|(rowid, mut row)| {
                    // The row's number is not written a second time.
                    for (value, column) in row.iter_mut().zip(&columns) {
                        if column.is_rowid && *value == Value::Null {
                            *value = Value::Int(rowid);
                        }
                    }
                    row
                })
                .collect(),
        }))
    }

    /// Read the log beside the database: the pages that were written and
    /// not yet folded into the file, up to the last finished transaction.
    fn read_log(&mut self) -> io::Result<()> {
        if self.state.log.as_ref().is_none_or(|l| l.0 == 0) {
            return Ok(());
        }
        let mut log = Vec::new();
        File::open(log_path(&self.path))?
            .take(MAX_LOG + 1)
            .read_to_end(&mut log)?;
        if log.len() as u64 > MAX_LOG {
            return Err(bad("the log beside it is too large"));
        }
        let word = |at: usize| u32::from_be_bytes(log[at..at + 4].try_into().unwrap());
        if log.len() < 32 || word(0) & !1 != 0x377f_0682 || word(8) as usize != self.page_size {
            return Ok(());
        }
        let big = word(0) & 1 == 1;
        let salts = (word(16), word(20));
        let mut sum = checksum(&log[..24], (0, 0), big);
        if sum != (word(24), word(28)) {
            return Ok(());
        }
        let mut waiting = Vec::new();
        let mut at = 32;
        while at + 24 + self.page_size <= log.len() {
            let content = at + 24;
            sum = checksum(&log[at..at + 8], sum, big);
            sum = checksum(&log[content..content + self.page_size], sum, big);
            // What follows is left from an older use of the log.
            if (word(at + 8), word(at + 12)) != salts || (word(at + 16), word(at + 20)) != sum {
                break;
            }
            waiting.push((word(at), content));
            if word(at + 4) != 0 {
                self.logged.extend(waiting.drain(..));
            }
            at = content + self.page_size;
        }
        self.log = log;
        Ok(())
    }

    fn page(&mut self, number: u32) -> io::Result<Vec<u8>> {
        if number == 0 {
            return Err(bad("a page is missing"));
        }
        if let Some(&at) = self.logged.get(&number) {
            return Ok(self.log[at..at + self.page_size].to_vec());
        }
        let mut page = vec![0; self.page_size];
        let at = (u64::from(number) - 1) * self.page_size as u64;
        self.file.seek(SeekFrom::Start(at))?;
        self.file
            .read_exact(&mut page)
            .map_err(|_| bad("a page is missing"))?;
        Ok(page)
    }

    /// The rows of the table whose tree starts at page `root`, with their
    /// numbers.
    fn read_tree(&mut self, root: u32) -> io::Result<Vec<(i64, Vec<Value>)>> {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        // Pages to read, the next one last.
        let mut todo = vec![(root, 0)];
        while let Some((number, depth)) = todo.pop() {
            if !seen.insert(number) || depth > MAX_DEPTH {
                return Err(bad("a table's pages go in circles"));
            }
            let page = self.page(number)?;
            // The first page starts with the file's own head.
            let head = if number == 1 { 100 } else { 0 };
            let u16_at = |at: usize| -> io::Result<usize> {
                let b = page.get(at..at + 2).ok_or_else(|| bad("a page"))?;
                Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
            };
            let u32_at = |at: usize| -> io::Result<u32> {
                let b = page.get(at..at + 4).ok_or_else(|| bad("a page"))?;
                Ok(u32::from_be_bytes(b.try_into().unwrap()))
            };
            let cells = u16_at(head + 3)?;
            match page[head] {
                0x05 => {
                    todo.push((u32_at(head + 8)?, depth + 1));
                    for i in (0..cells).rev() {
                        todo.push((u32_at(u16_at(head + 12 + 2 * i)?)?, depth + 1));
                    }
                }
                0x0d => {
                    for i in 0..cells {
                        if rows.len() >= MAX_ROWS {
                            return Err(bad("a table is too large"));
                        }
                        let at = u16_at(head + 8 + 2 * i)?;
                        let mut cell = page.get(at..).ok_or_else(|| bad("a row"))?;
                        let size = varint(&mut cell).ok_or_else(|| bad("a row"))?;
                        let rowid = varint(&mut cell).ok_or_else(|| bad("a row"))?;
                        let payload = self.payload(cell, size)?;
                        let row = record(&payload).ok_or_else(|| bad("a row"))?;
                        rows.push((rowid, row));
                    }
                }
                _ => return Err(bad("a page")),
            }
        }
        Ok(rows)
    }

    /// The `size` bytes that start at `cell` and go on in other pages when
    /// they are too many for one.
    fn payload(&mut self, cell: &[u8], size: i64) -> io::Result<Vec<u8>> {
        let size = usize::try_from(size)
            .ok()
            .filter(|s| *s <= MAX_PAYLOAD)
            .ok_or_else(|| bad("a row is too large"))?;
        let most = self.usable - 35;
        let here = if size <= most {
            size
        } else {
            let least = (self.usable - 12) * 32 / 255 - 23;
            let k = least + (size - least) % (self.usable - 4);
            if k <= most { k } else { least }
        };
        let mut out = cell.get(..here).ok_or_else(|| bad("a row"))?.to_vec();
        if here == size {
            return Ok(out);
        }
        let next = cell.get(here..here + 4).ok_or_else(|| bad("a row"))?;
        let mut next = u32::from_be_bytes(next.try_into().unwrap());
        while out.len() < size {
            let page = self.page(next)?;
            let n = (size - out.len()).min(self.usable - 4);
            out.extend_from_slice(&page[4..4 + n]);
            next = u32::from_be_bytes(page[..4].try_into().unwrap());
        }
        Ok(out)
    }
}

fn checksum(data: &[u8], (mut a, mut b): (u32, u32), big: bool) -> (u32, u32) {
    let word = |w: &[u8]| {
        let w = w.try_into().unwrap();
        if big {
            u32::from_be_bytes(w)
        } else {
            u32::from_le_bytes(w)
        }
    };
    for pair in data.chunks_exact(8) {
        a = a.wrapping_add(word(&pair[..4])).wrapping_add(b);
        b = b.wrapping_add(word(&pair[4..])).wrapping_add(a);
    }
    (a, b)
}

/// Take SQLite's number of one to nine bytes off the start of `data`.
fn varint(data: &mut &[u8]) -> Option<i64> {
    let mut n = 0u64;
    for i in 0..9 {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        if i == 8 {
            return Some((n << 8 | u64::from(byte)) as i64);
        }
        n = n << 7 | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            break;
        }
    }
    Some(n as i64)
}

fn record(data: &[u8]) -> Option<Vec<Value>> {
    let mut rest = data;
    let head_size = usize::try_from(varint(&mut rest)?).ok()?;
    let mut kinds = data.get(data.len() - rest.len()..head_size)?;
    let mut body = data.get(head_size..)?;
    let mut take = |n: usize| {
        let part = body.get(..n)?;
        body = &body[n..];
        Some(part)
    };
    let mut out = Vec::new();
    while !kinds.is_empty() {
        let kind = varint(&mut kinds)?;
        out.push(match kind {
            0 => Value::Null,
            1..=6 => {
                let bytes = take([1, 2, 3, 4, 6, 8][kind as usize - 1])?;
                let start = if bytes[0] & 0x80 == 0 { 0 } else { -1i64 };
                Value::Int(bytes.iter().fold(start, |n, b| n << 8 | i64::from(*b)))
            }
            7 => Value::Real(f64::from_be_bytes(take(8)?.try_into().ok()?)),
            8 => Value::Int(0),
            9 => Value::Int(1),
            n if n >= 12 => {
                let bytes = take(usize::try_from((n - 12) / 2).ok()?)?;
                if n % 2 == 0 {
                    Value::Blob(bytes.to_vec())
                } else {
                    Value::Text(String::from_utf8_lossy(bytes).into_owned())
                }
            }
            _ => return None,
        });
    }
    Some(out)
}

#[derive(Debug, PartialEq, Eq)]
struct Column {
    name: String,
    /// Another name of the row's number (`INTEGER PRIMARY KEY`).
    is_rowid: bool,
}

/// The columns in a `CREATE TABLE` statement, which SQLite keeps as it was
/// written, comments included.
fn columns_of(sql: &str) -> Vec<Column> {
    let mut parts: Vec<Vec<String>> = Vec::new();
    let mut depth = 0;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        let word = match c {
            '-' if chars.peek() == Some(&'-') => {
                chars.by_ref().find(|c| *c == '\n');
                continue;
            }
            '/' if chars.peek() == Some(&'*') => {
                let mut before = ' ';
                chars.by_ref().find(|c| {
                    let end = before == '*' && *c == '/';
                    before = *c;
                    end
                });
                continue;
            }
            '(' => {
                depth += 1;
                if depth == 1 {
                    parts.push(Vec::new());
                }
                continue;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                continue;
            }
            ',' if depth == 1 => {
                parts.push(Vec::new());
                continue;
            }
            '"' | '\'' | '`' | '[' => {
                let end = if c == '[' { ']' } else { c };
                let mut word = String::new();
                while let Some(c) = chars.next() {
                    if c != end {
                        word.push(c);
                    } else if chars.peek() == Some(&end) && end != ']' {
                        // Twice stands for the character itself.
                        word.push(end);
                        chars.next();
                    } else {
                        break;
                    }
                }
                word
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut word = c.to_string();
                while let Some(&c) = chars.peek() {
                    if !(c.is_alphanumeric() || c == '_' || c == '$') {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                word
            }
            _ => continue,
        };
        if depth == 1 {
            if let Some(part) = parts.last_mut() {
                part.push(word);
            }
        }
    }
    const NOT_COLUMNS: [&str; 5] = ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"];
    let is = |w: Option<&String>, text: &str| w.is_some_and(|w| w.eq_ignore_ascii_case(text));
    parts
        .into_iter()
        .filter(|p| !p.is_empty() && !NOT_COLUMNS.iter().any(|n| p[0].eq_ignore_ascii_case(n)))
        .map(|p| Column {
            is_rowid: is(p.get(1), "INTEGER")
                && p.windows(2)
                    .any(|w| is(w.first(), "PRIMARY") && is(w.get(1), "KEY")),
            name: p.into_iter().next().unwrap_or_default(),
        })
        .collect()
}

/// SQLite's binary JSON as a value; see <https://sqlite.org/jsonb.html>.
fn jsonb(data: &[u8]) -> Option<serde_json::Value> {
    let mut rest = data;
    let value = jsonb_element(&mut rest, 0)?;
    rest.is_empty().then_some(value)
}

fn jsonb_element(data: &mut &[u8], depth: usize) -> Option<serde_json::Value> {
    use serde_json::Value as Json;
    if depth > 100 {
        return None;
    }
    let (&head, rest) = data.split_first()?;
    let more = match head >> 4 {
        12 => 1,
        13 => 2,
        14 => 4,
        15 => 8,
        _ => 0,
    };
    let size = match more {
        0 => u64::from(head >> 4),
        _ => rest
            .get(..more)?
            .iter()
            .fold(0, |n, b| n << 8 | u64::from(*b)),
    };
    let rest = &rest[more..];
    let size = usize::try_from(size).ok()?;
    let mut body = rest.get(..size)?;
    *data = &rest[size..];
    let text = || std::str::from_utf8(body).ok();
    Some(match head & 15 {
        0 => Json::Null,
        1 => Json::Bool(true),
        2 => Json::Bool(false),
        3 | 5 => serde_json::from_str(text()?).ok()?,
        7 | 10 => Json::String(text()?.to_owned()),
        // With escapes as in JSON.
        8 => serde_json::from_str(&format!("\"{}\"", text()?)).ok()?,
        11 => {
            let mut out = Vec::new();
            while !body.is_empty() {
                out.push(jsonb_element(&mut body, depth + 1)?);
            }
            Json::Array(out)
        }
        12 => {
            let mut out = serde_json::Map::new();
            while !body.is_empty() {
                let Json::String(key) = jsonb_element(&mut body, depth + 1)? else {
                    return None;
                };
                out.insert(key, jsonb_element(&mut body, depth + 1)?);
            }
            Json::Object(out)
        }
        // Forms that only JSON5 has; no program writes them by itself.
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
