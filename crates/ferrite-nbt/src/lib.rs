//! NBT, the game's binary data format: a file's (uncompressed) bytes read
//! into a tree and written back byte for byte. Names and texts stay the
//! bytes they were, so nothing this crate does not know is changed by
//! reading and writing it.

/// Deepest nesting read, the game's own limit. It keeps a hostile file
/// from exhausting the stack.
const MAX_DEPTH: usize = 512;

const END: u8 = 0;
const BYTE: u8 = 1;
const SHORT: u8 = 2;
const INT: u8 = 3;
const LONG: u8 = 4;
const FLOAT: u8 = 5;
const DOUBLE: u8 = 6;
const BYTE_ARRAY: u8 = 7;
const STRING: u8 = 8;
const LIST: u8 = 9;
pub const COMPOUND: u8 = 10;
const INT_ARRAY: u8 = 11;
const LONG_ARRAY: u8 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NbtError {
    #[error("the file ends too early")]
    Truncated,
    #[error("unknown data type {0}")]
    UnknownType(u8),
    #[error("the file does not start with a named group of values")]
    NotACompound,
    #[error("the data is nested too deeply")]
    TooDeep,
    #[error("there is more data after the end")]
    TrailingData,
}

/// One value. Numbers keep their bytes, see [`Compound::long`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tag {
    Byte(i8),
    /// Any other number, or an array: its type and its bytes (with the
    /// length in front for arrays).
    Raw(u8, Vec<u8>),
    /// Modified UTF-8, see [`decode_text`].
    Text(Vec<u8>),
    List {
        /// The type of the items; an empty list may have any.
        kind: u8,
        items: Vec<Tag>,
    },
    Compound(Compound),
}

impl Tag {
    fn kind(&self) -> u8 {
        match self {
            Tag::Byte(_) => BYTE,
            Tag::Raw(kind, _) => *kind,
            Tag::Text(_) => STRING,
            Tag::List { .. } => LIST,
            Tag::Compound(_) => COMPOUND,
        }
    }
}

/// Named values, in the order of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compound(Vec<(Vec<u8>, Tag)>);

impl Compound {
    pub fn get(&self, name: &str) -> Option<&Tag> {
        self.0
            .iter()
            .find(|(n, _)| n == name.as_bytes())
            .map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Tag> {
        self.0
            .iter_mut()
            .find(|(n, _)| n == name.as_bytes())
            .map(|(_, v)| v)
    }

    /// Set `name`, in its place if it is there.
    pub fn set(&mut self, name: &str, value: Tag) {
        match self.get_mut(name) {
            Some(slot) => *slot = value,
            None => self.0.push((name.as_bytes().to_vec(), value)),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| n != name.as_bytes());
    }

    pub fn text(&self, name: &str) -> Option<String> {
        match self.get(name) {
            Some(Tag::Text(t)) => Some(decode_text(t)),
            _ => None,
        }
    }

    pub fn compound(&self, name: &str) -> Option<&Compound> {
        match self.get(name) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        }
    }

    pub fn long(&self, name: &str) -> Option<i64> {
        match self.get(name) {
            Some(Tag::Raw(LONG, bytes)) => Some(i64::from_be_bytes(bytes[..].try_into().ok()?)),
            _ => None,
        }
    }

    pub fn set_text(&mut self, name: &str, value: &str) {
        self.set(name, Tag::Text(encode_text(value)));
    }
}

/// A whole file: the root group and its name (empty in the game's files).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    name: Vec<u8>,
    pub root: Compound,
}

impl Document {
    pub fn parse(bytes: &[u8]) -> Result<Self, NbtError> {
        let mut r = Reader(bytes);
        if r.u8()? != COMPOUND {
            return Err(NbtError::NotACompound);
        }
        let name = r.text()?;
        let root = r.compound(0)?;
        if !r.0.is_empty() {
            return Err(NbtError::TrailingData);
        }
        Ok(Self { name, root })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![COMPOUND];
        write_text(&mut out, &self.name);
        write_compound(&mut out, &self.root);
        out
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], NbtError> {
        let (head, tail) = self.0.split_at_checked(n).ok_or(NbtError::Truncated)?;
        self.0 = tail;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, NbtError> {
        Ok(self.take(1)?[0])
    }

    /// A length. The game reads a negative one as nothing.
    fn len(&mut self) -> Result<usize, NbtError> {
        let b = self.take(4)?;
        let n = i32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        Ok(usize::try_from(n).unwrap_or(0))
    }

    fn text(&mut self) -> Result<Vec<u8>, NbtError> {
        let b = self.take(2)?;
        let n = usize::from(u16::from_be_bytes([b[0], b[1]]));
        Ok(self.take(n)?.to_vec())
    }

    /// An array: its length and its bytes, as they are in the file.
    fn array(&mut self, item: usize) -> Result<Vec<u8>, NbtError> {
        let start = self.0;
        let bytes = self.len()?.checked_mul(item).ok_or(NbtError::Truncated)?;
        self.take(bytes)?;
        Ok(start[..4 + bytes].to_vec())
    }

    fn compound(&mut self, depth: usize) -> Result<Compound, NbtError> {
        let mut out = Vec::new();
        loop {
            let kind = self.u8()?;
            if kind == END {
                return Ok(Compound(out));
            }
            let name = self.text()?;
            out.push((name, self.value(kind, depth + 1)?));
        }
    }

    fn value(&mut self, kind: u8, depth: usize) -> Result<Tag, NbtError> {
        if depth > MAX_DEPTH {
            return Err(NbtError::TooDeep);
        }
        Ok(match kind {
            BYTE => Tag::Byte(self.u8()? as i8),
            SHORT => Tag::Raw(kind, self.take(2)?.to_vec()),
            INT | FLOAT => Tag::Raw(kind, self.take(4)?.to_vec()),
            LONG | DOUBLE => Tag::Raw(kind, self.take(8)?.to_vec()),
            BYTE_ARRAY => Tag::Raw(kind, self.array(1)?),
            INT_ARRAY => Tag::Raw(kind, self.array(4)?),
            LONG_ARRAY => Tag::Raw(kind, self.array(8)?),
            STRING => Tag::Text(self.text()?),
            LIST => {
                let kind = self.u8()?;
                let len = self.len()?;
                if kind == END {
                    // Items of this type take no bytes, so any length fits.
                    return Ok(Tag::List {
                        kind,
                        items: Vec::new(),
                    });
                }
                // Every item takes a byte at least, so the file's size
                // bounds the list; the length alone is not trusted.
                let mut items = Vec::new();
                for _ in 0..len {
                    items.push(self.value(kind, depth + 1)?);
                }
                Tag::List { kind, items }
            }
            COMPOUND => Tag::Compound(self.compound(depth)?),
            other => return Err(NbtError::UnknownType(other)),
        })
    }
}

fn write_text(out: &mut Vec<u8>, text: &[u8]) {
    // Texts come from a file, where they fit, or are far shorter.
    let len = u16::try_from(text.len()).expect("a text of at most 65535 bytes");
    out.extend(len.to_be_bytes());
    out.extend(text);
}

fn write_compound(out: &mut Vec<u8>, c: &Compound) {
    for (name, value) in &c.0 {
        out.push(value.kind());
        write_text(out, name);
        write_value(out, value);
    }
    out.push(END);
}

fn write_value(out: &mut Vec<u8>, value: &Tag) {
    match value {
        Tag::Byte(b) => out.push(*b as u8),
        Tag::Raw(_, bytes) => out.extend(bytes),
        Tag::Text(t) => write_text(out, t),
        Tag::List { kind, items } => {
            out.push(*kind);
            let len = i32::try_from(items.len()).expect("as many items as were read");
            out.extend(len.to_be_bytes());
            for item in items {
                write_value(out, item);
            }
        }
        Tag::Compound(c) => write_compound(out, c),
    }
}

/// `text` without the game's formatting codes (`§` and the character
/// after it), which the game turns into colors, and without spaces around
/// it.
pub fn plain_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// Text as Java writes it: UTF-8, but characters beyond U+FFFF as two
/// surrogates of three bytes each, and U+0000 as two bytes.
pub fn encode_text(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for unit in text.encode_utf16() {
        match unit {
            0x0001..=0x007f => out.push(unit as u8),
            0 | 0x0080..=0x07ff => {
                out.extend([0xc0 | (unit >> 6) as u8, 0x80 | (unit & 0x3f) as u8]);
            }
            _ => out.extend([
                0xe0 | (unit >> 12) as u8,
                0x80 | (unit >> 6 & 0x3f) as u8,
                0x80 | (unit & 0x3f) as u8,
            ]),
        }
    }
    out
}

/// The reverse of [`encode_text`]; bytes that are neither read as U+FFFD.
pub fn decode_text(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&first, tail)) = rest.split_first() {
        let follow = |i: usize| {
            tail.get(i)
                .filter(|b| **b & 0xc0 == 0x80)
                .map(|b| u16::from(b & 0x3f))
        };
        let (unit, used) = match first {
            0x00..=0x7f => (Some(u16::from(first)), 0),
            0xc0..=0xdf => (follow(0).map(|a| u16::from(first & 0x1f) << 6 | a), 1),
            0xe0..=0xef => (
                follow(0)
                    .zip(follow(1))
                    .map(|(a, b)| u16::from(first & 0x0f) << 12 | a << 6 | b),
                2,
            ),
            _ => (None, 0),
        };
        match unit {
            Some(u) => {
                units.push(u);
                rest = &tail[used..];
            }
            None => {
                units.push(0xfffd);
                rest = tail;
            }
        }
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One value of every type, some of them in lists.
    fn everything() -> Vec<u8> {
        let mut b = vec![COMPOUND, 0, 2, b'h', b'i'];
        let mut field = |kind: u8, name: &str, data: &[u8]| {
            b.push(kind);
            write_text(&mut b, name.as_bytes());
            b.extend(data);
        };
        field(BYTE, "byte", &[0xff]);
        field(SHORT, "short", &[1, 2]);
        field(INT, "int", &[1, 2, 3, 4]);
        field(LONG, "long", &[1, 2, 3, 4, 5, 6, 7, 8]);
        field(FLOAT, "float", &[0x7f, 0xc0, 0, 1]);
        field(DOUBLE, "double", &[9; 8]);
        field(BYTE_ARRAY, "bytes", &[0, 0, 0, 2, 7, 8]);
        field(STRING, "text", &[0, 3, 0xe3, 0x81, 0x82]);
        field(LIST, "none", &[END, 0, 0, 0, 0]);
        field(LIST, "shorts", &[SHORT, 0, 0, 0, 2, 0, 1, 0, 2]);
        field(COMPOUND, "group", &[BYTE, 0, 1, b'x', 1, END]);
        field(INT_ARRAY, "ints", &[0, 0, 0, 1, 1, 2, 3, 4]);
        field(LONG_ARRAY, "longs", &[0, 0, 0, 1, 1, 2, 3, 4, 5, 6, 7, 8]);
        b.push(END);
        b
    }

    #[test]
    fn writes_back_the_same_bytes() {
        let bytes = everything();
        let doc = Document::parse(&bytes).unwrap();
        assert_eq!(doc.root.get("byte"), Some(&Tag::Byte(-1)));
        assert_eq!(doc.root.text("text").as_deref(), Some("あ"));
        assert_eq!(doc.root.long("long"), Some(0x0102_0304_0506_0708));
        assert_eq!(doc.root.long("int"), None);
        let group = doc.root.compound("group").unwrap();
        assert_eq!(group.get("x"), Some(&Tag::Byte(1)));
        assert_eq!(doc.to_bytes(), bytes);
    }

    #[test]
    fn a_cut_file_is_an_error_at_every_length() {
        let bytes = everything();
        for n in 0..bytes.len() {
            assert_eq!(
                Document::parse(&bytes[..n]),
                Err(NbtError::Truncated),
                "{n}"
            );
        }
        let longer = [&bytes[..], &[0]].concat();
        assert_eq!(Document::parse(&longer), Err(NbtError::TrailingData));
    }

    #[test]
    fn hostile_files_are_refused() {
        assert_eq!(Document::parse(b"{\"a\": 1}"), Err(NbtError::NotACompound));
        assert_eq!(
            Document::parse(&[COMPOUND, 0, 0, 99, 0, 0]),
            Err(NbtError::UnknownType(99))
        );
        // A list that claims two thousand million items.
        let huge = [COMPOUND, 0, 0, LIST, 0, 0, INT, 0x7f, 0xff, 0xff, 0xff, 1];
        assert_eq!(Document::parse(&huge), Err(NbtError::Truncated));
        let mut deep = vec![COMPOUND, 0, 0, LIST, 0, 0];
        for _ in 0..100_000 {
            deep.extend([LIST, 0, 0, 0, 1]);
        }
        assert_eq!(Document::parse(&deep), Err(NbtError::TooDeep));
    }

    #[test]
    fn formatting_codes_are_taken_out() {
        assert_eq!(plain_text(" §aGreen§r and §lbold§"), "Green and bold");
    }

    #[test]
    fn text_is_written_as_java_does() {
        for (text, bytes) in [
            ("abc", &b"abc"[..]),
            ("é", &[0xc3, 0xa9]),
            ("あ", &[0xe3, 0x81, 0x82]),
            ("\0", &[0xc0, 0x80]),
            ("🎮", &[0xed, 0xa0, 0xbc, 0xed, 0xbe, 0xae]),
        ] {
            assert_eq!(encode_text(text), bytes, "{text:?}");
            assert_eq!(decode_text(bytes), text);
        }
        assert_eq!(
            decode_text(&[b'a', 0xff, 0xe3, 0x81]),
            "a\u{fffd}\u{fffd}\u{fffd}"
        );
    }
}
