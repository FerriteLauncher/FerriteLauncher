//! The icon of a profile, which tells it from the others in a list.
//!
//! It is a symbol on a coloured tile, or a picture. A picture is copied
//! into `<root>/profile-icons`, named after a checksum of its bytes: it
//! stays when the mod it was taken from goes, and a copy of the profile
//! shares it. It is deleted with the last profile that has it.

use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::str::FromStr;

use ferrite_paths::Layout;
use serde::{Deserialize, Deserializer, Serialize};

use crate::Profile;
use crate::store::{ProfileStore, ProfilesError, write_atomic};

/// The symbols to choose from, by their names in Lucide, in the order a
/// front end shows them.
pub const SYMBOLS: [&str; 60] = [
    "pickaxe",
    "axe",
    "shovel",
    "hammer",
    "sword",
    "swords",
    "bow-arrow",
    "shield",
    "gem",
    "key",
    "crown",
    "trophy",
    "box",
    "blocks",
    "puzzle",
    "house",
    "castle",
    "tent",
    "factory",
    "train-front",
    "sailboat",
    "rocket",
    "map",
    "compass",
    "tree-pine",
    "trees",
    "mountain",
    "sprout",
    "flower",
    "wheat",
    "apple",
    "cake",
    "egg",
    "fish",
    "cat",
    "rabbit",
    "sun",
    "moon",
    "cloud",
    "snowflake",
    "droplet",
    "flame",
    "zap",
    "earth",
    "skull",
    "ghost",
    "bug",
    "bot",
    "wand-sparkles",
    "flask-round",
    "book-open",
    "cog",
    "cpu",
    "lightbulb",
    "users",
    "gamepad-2",
    "star",
    "heart",
    "music",
    "camera",
];

/// Largest picture kept, in bytes. Front ends shrink pictures first.
pub const MAX_PICTURE_BYTES: usize = 1 << 20;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The tile behind a symbol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconColor {
    Gray,
    Brown,
    Red,
    #[default]
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
}

impl IconColor {
    pub const ALL: [IconColor; 10] = [
        IconColor::Gray,
        IconColor::Brown,
        IconColor::Red,
        IconColor::Orange,
        IconColor::Yellow,
        IconColor::Green,
        IconColor::Teal,
        IconColor::Blue,
        IconColor::Purple,
        IconColor::Pink,
    ];

    /// The key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            IconColor::Gray => "gray",
            IconColor::Brown => "brown",
            IconColor::Red => "red",
            IconColor::Orange => "orange",
            IconColor::Yellow => "yellow",
            IconColor::Green => "green",
            IconColor::Teal => "teal",
            IconColor::Blue => "blue",
            IconColor::Purple => "purple",
            IconColor::Pink => "pink",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ProfileIcon {
    /// One of [`SYMBOLS`], or one that a newer launcher has.
    Symbol { symbol: String, color: IconColor },
    /// A PNG in the folder of pictures; see [`ProfileStore::keep_picture`].
    Picture { file: String },
}

impl ProfileIcon {
    pub fn symbol(symbol: impl Into<String>, color: IconColor) -> Self {
        ProfileIcon::Symbol {
            symbol: symbol.into(),
            color,
        }
    }

    /// Whether the names in it are ones that Ferrite writes, so that they
    /// lead nowhere else as part of a path.
    pub(crate) fn is_valid(&self) -> bool {
        match self {
            ProfileIcon::Symbol { symbol, .. } => {
                (1..=40).contains(&symbol.len())
                    && symbol
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            }
            ProfileIcon::Picture { file } => file.strip_suffix(".png").is_some_and(|name| {
                name.len() == 40 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            }),
        }
    }

    /// The file of a picture, which may have been deleted.
    pub fn picture(&self, layout: &Layout) -> Option<PathBuf> {
        match self {
            ProfileIcon::Picture { file } if self.is_valid() => {
                Some(layout.profile_icons_dir().join(file))
            }
            _ => None,
        }
    }
}

impl fmt::Display for ProfileIcon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileIcon::Symbol { symbol, color } => write!(f, "{symbol}:{}", color.key()),
            ProfileIcon::Picture { .. } => f.write_str("a picture"),
        }
    }
}

impl FromStr for ProfileIcon {
    type Err = String;

    /// Parses `SYMBOL` or `SYMBOL:COLOR`, for example `pickaxe:green`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (symbol, color) = match s.split_once(':') {
            Some((symbol, color)) => (symbol, Some(color)),
            None => (s, None),
        };
        if !SYMBOLS.contains(&symbol) {
            let all = SYMBOLS.join(", ");
            return Err(format!("unknown icon {symbol:?} (expected one of {all})"));
        }
        let color = match color {
            None => IconColor::default(),
            Some(key) => IconColor::ALL
                .into_iter()
                .find(|c| c.key() == key)
                .ok_or_else(|| {
                    let all = IconColor::ALL.map(IconColor::key).join(", ");
                    format!("unknown color {key:?} (expected one of {all})")
                })?,
        };
        Ok(ProfileIcon::symbol(symbol, color))
    }
}

/// An icon this version cannot read (one of a newer launcher) counts as
/// none, so that it does not make the whole profile unreadable.
pub(crate) fn known_icon<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ProfileIcon>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    let icon = value.and_then(|v| serde_json::from_value::<ProfileIcon>(v).ok());
    Ok(icon.filter(ProfileIcon::is_valid))
}

impl ProfileStore {
    /// Keep the PNG `png` as a picture for a profile's icon. It is deleted
    /// once a profile that had it has another icon or is deleted.
    pub fn keep_picture(&self, png: &[u8]) -> Result<ProfileIcon, ProfilesError> {
        if !png.starts_with(PNG) || png.len() > MAX_PICTURE_BYTES {
            return Err(ProfilesError::NotAPicture);
        }
        let mut sha1 = sha1_smol::Sha1::new();
        sha1.update(png);
        let file = format!("{}.png", sha1.digest());
        let path = self.layout().profile_icons_dir().join(&file);
        if !fs::read(&path).is_ok_and(|there| there == png) {
            write_atomic(&path, png)?;
        }
        Ok(ProfileIcon::Picture { file })
    }

    /// Delete the picture of `icon` unless one of `profiles` has it.
    pub(crate) fn drop_picture<'a>(
        &self,
        icon: Option<&ProfileIcon>,
        profiles: impl IntoIterator<Item = &'a Profile>,
    ) {
        let Some(path) = icon.and_then(|i| i.picture(self.layout())) else {
            return;
        };
        if profiles.into_iter().any(|p| p.icon.as_ref() == icon) {
            return;
        }
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                eprintln!("warning: {} was not deleted: {e}", path.display());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProfileEdit;

    fn png(end: &[u8]) -> Vec<u8> {
        [PNG, end].concat()
    }

    fn icon(icon: Option<ProfileIcon>) -> ProfileEdit {
        ProfileEdit {
            icon: Some(icon),
            ..Default::default()
        }
    }

    #[test]
    fn symbols_are_written_and_read() {
        for symbol in SYMBOLS {
            let icon: ProfileIcon = symbol.parse().unwrap();
            assert!(icon.is_valid(), "{symbol}");
        }
        for color in IconColor::ALL {
            let icon = ProfileIcon::symbol("gem", color);
            assert_eq!(icon.to_string().parse(), Ok(icon.clone()));
            let mut p = Profile::new("a", "A", "1.21.1");
            p.icon = Some(icon.clone());
            p.validate().unwrap();
            let json = serde_json::to_value(&p).unwrap();
            assert_eq!(json["icon"]["color"], color.key());
            assert_eq!(serde_json::from_value::<Profile>(json).unwrap(), p);
        }
        assert!("gems".parse::<ProfileIcon>().is_err());
        assert!("gem:grey".parse::<ProfileIcon>().is_err());
    }

    #[test]
    fn an_icon_that_is_not_known_is_none() {
        for value in [
            r#""grass""#,
            r#"{"mode":"video","file":"a.mp4"}"#,
            r#"{"mode":"symbol","symbol":"gem","color":"plaid"}"#,
            r#"{"mode":"symbol","symbol":"../gem","color":"red"}"#,
            r#"{"mode":"picture","file":"../../secret.png"}"#,
            "null",
        ] {
            let json = format!(r#"{{"id":"b","name":"B","version":"1.8.9","icon":{value}}}"#);
            let p: Profile = serde_json::from_str(&json).unwrap();
            assert_eq!(p.icon, None, "{value}");
        }
        // One more symbol is no reason to lose it.
        let json = r#"{"mode":"symbol","symbol":"new-one","color":"red"}"#;
        let json = format!(r#"{{"id":"b","name":"B","version":"1.8.9","icon":{json}}}"#);
        let p: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(p.icon, Some(ProfileIcon::symbol("new-one", IconColor::Red)));

        let mut p = Profile::new("a", "A", "1.21.1");
        p.icon = Some(ProfileIcon::Picture {
            file: "../x.png".into(),
        });
        assert!(p.validate().is_err());
    }

    #[test]
    fn a_picture_goes_with_the_last_profile_that_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        let kept = || fs::read_dir(store.layout().profile_icons_dir()).map_or(0, |d| d.count());

        let first = store.keep_picture(&png(b"first")).unwrap();
        assert_eq!(store.keep_picture(&png(b"first")).unwrap(), first);
        let path = first.picture(store.layout()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), png(b"first"));

        store
            .create("A", "1.21.1", &icon(Some(first.clone())))
            .unwrap();
        let copy = store.duplicate("a", "B").unwrap();
        assert_eq!(copy.icon, Some(first));

        let second = store.keep_picture(&png(b"second")).unwrap();
        store.update("a", &icon(Some(second.clone()))).unwrap();
        assert_eq!(kept(), 2, "the copy still has the first one");
        store.update("b", &icon(Some(second))).unwrap();
        assert_eq!(kept(), 1);
        assert!(!path.exists());

        store.delete("a", false).unwrap();
        assert_eq!(kept(), 1);
        store.update("b", &icon(None)).unwrap();
        assert_eq!(kept(), 0);
    }

    #[test]
    fn a_picture_stays_while_a_profile_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        let picture = store.keep_picture(&png(b"x")).unwrap();
        let path = picture.picture(store.layout()).unwrap();
        for name in ["A", "B"] {
            store
                .create(name, "1.21.1", &icon(Some(picture.clone())))
                .unwrap();
        }
        fs::write(store.layout().profile_file("b"), "{").unwrap();
        store.update("a", &icon(None)).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn only_small_pngs_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        for bytes in [&b"GIF89a"[..], &png(&vec![0; MAX_PICTURE_BYTES])] {
            assert!(matches!(
                store.keep_picture(bytes),
                Err(ProfilesError::NotAPicture)
            ));
        }
        assert!(!store.layout().profile_icons_dir().exists());
    }
}
