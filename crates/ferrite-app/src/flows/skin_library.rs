//! A library of skins to choose from later.
//!
//! Minecraft services keep one skin per account and no history of the
//! skins used before, so Ferrite keeps its own list: skins the user adds
//! from files, and every own skin Minecraft services showed on one of the
//! user's accounts while Ferrite read it (see [`remember`]). Choosing a
//! skin from the library is an ordinary skin change; with an account's
//! look kept for every launch, the chosen skin becomes the kept one.
//!
//! The library is shared by all accounts and lives under
//! [`ferrite_paths::Layout::skin_library_dir`]: `library.json` names the
//! skins, and each picture is stored as `<id>.png`. A skin's id is a hash
//! of its pixels as the game draws them, so the same skin is listed once
//! however often it is added or seen.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ferrite_launcher::Launcher;
use ferrite_paths::Layout;
use ferrite_skin::{Image, SkinModel, SkinTexture, TextureError};
use serde::{Deserialize, Serialize};

/// Texture addresses remembered per skin; older ones are dropped.
const MAX_URLS: usize = 8;

/// A skin in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySkin {
    pub id: String,
    /// The name given by the user, or the file name it was added from.
    pub name: Option<String>,
    /// The arm model to use it with: the one last seen or chosen.
    pub model: SkinModel,
    /// The user added it themselves.
    pub added: bool,
    /// When it came into the library, in seconds since 1970.
    pub added_at: u64,
    /// The accounts Minecraft services showed it on, last seen first.
    pub seen: Vec<Seen>,
    /// The ends of the addresses Minecraft services served it at.
    urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// The account's id (its UUID).
    pub account_id: String,
    /// The player name at the time.
    pub account: String,
    /// When it was last seen there, in seconds since 1970.
    pub at: u64,
}

impl LibrarySkin {
    /// When the skin was last added or seen.
    pub fn last_activity(&self) -> u64 {
        self.seen.iter().map(|s| s.at).fold(self.added_at, u64::max)
    }

    /// Whether Minecraft services served this skin at `url`.
    pub fn served_at(&self, url: &str) -> bool {
        let key = texture_key(url);
        self.urls.iter().any(|u| u == key)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("{what} is not a usable skin")]
    BadPicture {
        what: String,
        #[source]
        source: TextureError,
    },
    #[error("cannot read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not a skin library")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("no skin {0:?} in the library")]
    NotFound(String),
    #[error("{query:?} fits more than one skin in the library: {}", .ids.join(", "))]
    Ambiguous { query: String, ids: Vec<String> },
}

#[derive(Serialize, Deserialize, Default)]
struct Stored {
    #[serde(default)]
    skins: Vec<StoredSkin>,
}

#[derive(Serialize, Deserialize)]
struct StoredSkin {
    id: String,
    #[serde(default)]
    name: Option<String>,
    model: String,
    #[serde(default)]
    added: bool,
    #[serde(default)]
    added_at: u64,
    #[serde(default)]
    seen: Vec<Seen>,
    #[serde(default)]
    urls: Vec<String>,
}

impl From<StoredSkin> for LibrarySkin {
    fn from(s: StoredSkin) -> Self {
        Self {
            id: s.id,
            name: s.name,
            model: SkinModel::parse(&s.model).unwrap_or_default(),
            added: s.added,
            added_at: s.added_at,
            seen: s.seen,
            urls: s.urls,
        }
    }
}

impl From<&LibrarySkin> for StoredSkin {
    fn from(s: &LibrarySkin) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            model: s.model.api_name().to_ascii_lowercase(),
            added: s.added,
            added_at: s.added_at,
            seen: s.seen.clone(),
            urls: s.urls.clone(),
        }
    }
}

/// The id of a skin: a hash of its pixels as the game draws them, with
/// the colour of invisible pixels left out (Minecraft services may change
/// it when they store a picture).
pub fn skin_id(texture: &SkinTexture) -> String {
    // FNV-1a, 64 bits: stable across versions and enough to tell a few
    // hundred skins apart.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for p in texture.image().pixels.chunks_exact(4) {
        let p = if p[3] == 0 {
            [0; 4]
        } else {
            [p[0], p[1], p[2], p[3]]
        };
        for b in p {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// The arm model a skin file was most likely drawn for: slim skins leave
/// the outer columns of the arms empty.
pub fn guess_model(png: &[u8]) -> SkinModel {
    let Ok(image) = Image::decode_png(png) else {
        return SkinModel::Classic;
    };
    if (image.width, image.height) != (64, 64) {
        return SkinModel::Classic;
    }
    let empty = (54..56).all(|x| (20..32).all(|y| image.get(x, y)[3] == 0));
    if empty {
        SkinModel::Slim
    } else {
        SkinModel::Classic
    }
}

/// The hash a texture address ends in.
fn texture_key(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct Library {
    layout: Layout,
    skins: Vec<LibrarySkin>,
}

impl Library {
    fn open(launcher: &Launcher) -> Result<Self, LibraryError> {
        let layout = Layout::new(launcher.config().root.clone());
        let path = layout.skin_library_file();
        let stored: Stored = match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text)
                .map_err(|source| LibraryError::Parse { path, source })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Stored::default(),
            Err(source) => return Err(LibraryError::Read { path, source }),
        };
        Ok(Self {
            layout,
            // Ids name files: anything but a hash is left out.
            skins: stored
                .skins
                .into_iter()
                .filter(|s| s.id.len() == 16 && s.id.chars().all(|c| c.is_ascii_hexdigit()))
                .map(LibrarySkin::from)
                .collect(),
        })
    }

    fn save(&self) -> Result<(), LibraryError> {
        let stored = Stored {
            skins: self.skins.iter().map(StoredSkin::from).collect(),
        };
        let json = serde_json::to_vec_pretty(&stored).expect("serializable");
        write(&self.layout.skin_library_file(), &json)
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.skins.iter().position(|s| s.id == id)
    }

    /// The entry of `png`, stored now if it is new.
    fn entry_for(
        &mut self,
        png: &[u8],
        model: SkinModel,
        at: u64,
        what: &str,
    ) -> Result<usize, LibraryError> {
        let texture = SkinTexture::from_png(png).map_err(|source| LibraryError::BadPicture {
            what: what.to_owned(),
            source,
        })?;
        let id = skin_id(&texture);
        if let Some(i) = self.position(&id) {
            return Ok(i);
        }
        write(&self.layout.library_skin(&id), png)?;
        self.skins.push(LibrarySkin {
            id,
            name: None,
            model,
            added: false,
            added_at: at,
            seen: Vec::new(),
            urls: Vec::new(),
        });
        Ok(self.skins.len() - 1)
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), LibraryError> {
    let err = |source| LibraryError::Write {
        path: path.to_owned(),
        source,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(err)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

/// Every skin in the library, the one added or seen last first.
pub fn list(launcher: &Launcher) -> Result<Vec<LibrarySkin>, LibraryError> {
    let mut skins = Library::open(launcher)?.skins;
    skins.sort_by_key(|s| std::cmp::Reverse(s.last_activity()));
    Ok(skins)
}

/// The skin `query` names: its id, the start of its id (at least four
/// characters) or its name, ignoring case.
pub fn find<'a>(skins: &'a [LibrarySkin], query: &str) -> Result<&'a LibrarySkin, LibraryError> {
    let q = query.trim();
    if let Some(s) = skins.iter().find(|s| s.id.eq_ignore_ascii_case(q)) {
        return Ok(s);
    }
    let by_name: Vec<_> = skins
        .iter()
        .filter(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(q)))
        .collect();
    let by_prefix: Vec<_> = if q.len() >= 4 {
        skins
            .iter()
            .filter(|s| s.id.starts_with(&q.to_ascii_lowercase()))
            .collect()
    } else {
        Vec::new()
    };
    let matches = if by_name.is_empty() {
        by_prefix
    } else {
        by_name
    };
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(LibraryError::NotFound(q.to_owned())),
        many => Err(LibraryError::Ambiguous {
            query: q.to_owned(),
            ids: many.iter().map(|s| s.id.clone()).collect(),
        }),
    }
}

/// The picture of library skin `id`: the file and the skin as drawn.
pub fn picture(launcher: &Launcher, id: &str) -> Result<(Vec<u8>, SkinTexture), LibraryError> {
    let library = Library::open(launcher)?;
    if library.position(id).is_none() {
        return Err(LibraryError::NotFound(id.to_owned()));
    }
    let path = library.layout.library_skin(id);
    let png = std::fs::read(&path).map_err(|source| LibraryError::Read {
        path: path.clone(),
        source,
    })?;
    let texture = SkinTexture::from_png(&png).map_err(|source| LibraryError::BadPicture {
        what: path.display().to_string(),
        source,
    })?;
    Ok((png, texture))
}

/// Add a skin picture. `model` `None` guesses it from the picture. A
/// skin already in the library is marked as added, and gets `name` and
/// `model` when they are given.
pub fn add(
    launcher: &Launcher,
    png: &[u8],
    name: Option<&str>,
    model: Option<SkinModel>,
) -> Result<LibrarySkin, LibraryError> {
    add_with(launcher, png, name, None, model)
}

/// [`add`], with `fallback` as the name of a skin that has none.
fn add_with(
    launcher: &Launcher,
    png: &[u8],
    name: Option<&str>,
    fallback: Option<&str>,
    model: Option<SkinModel>,
) -> Result<LibrarySkin, LibraryError> {
    let mut library = Library::open(launcher)?;
    let at = now();
    let guessed = model.unwrap_or_else(|| guess_model(png));
    let i = library.entry_for(png, guessed, at, "the picture")?;
    let skin = &mut library.skins[i];
    if !skin.added {
        skin.added = true;
        skin.added_at = at;
    }
    let clean = |n: Option<&str>| {
        n.map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
    };
    if let Some(name) = clean(name) {
        skin.name = Some(name);
    } else if skin.name.is_none() {
        skin.name = clean(fallback);
    }
    if let Some(model) = model {
        skin.model = model;
    }
    let skin = skin.clone();
    library.save()?;
    Ok(skin)
}

/// Add a skin file, named after the file unless `name` is given or the
/// skin already has a name.
pub fn add_file(
    launcher: &Launcher,
    path: &Path,
    name: Option<&str>,
    model: Option<SkinModel>,
) -> Result<LibrarySkin, LibraryError> {
    let png = std::fs::read(path).map_err(|source| LibraryError::Read {
        path: path.to_owned(),
        source,
    })?;
    SkinTexture::from_png(&png).map_err(|source| LibraryError::BadPicture {
        what: path.display().to_string(),
        source,
    })?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    add_with(launcher, &png, name, stem.as_deref(), model)
}

/// Give library skin `id` another name; `None` takes the name away.
pub fn rename(
    launcher: &Launcher,
    id: &str,
    name: Option<&str>,
) -> Result<LibrarySkin, LibraryError> {
    let mut library = Library::open(launcher)?;
    let i = library
        .position(id)
        .ok_or_else(|| LibraryError::NotFound(id.to_owned()))?;
    library.skins[i].name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned);
    let skin = library.skins[i].clone();
    library.save()?;
    Ok(skin)
}

/// Take library skin `id` out of the library. The skin on any account
/// stays as it is; seen again there, it comes back.
pub fn remove(launcher: &Launcher, id: &str) -> Result<LibrarySkin, LibraryError> {
    let mut library = Library::open(launcher)?;
    let i = library
        .position(id)
        .ok_or_else(|| LibraryError::NotFound(id.to_owned()))?;
    let skin = library.skins.remove(i);
    library.save()?;
    let path = library.layout.library_skin(id);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(LibraryError::Write { path, source }),
    }
    Ok(skin)
}

/// A skin Minecraft services showed on an account.
#[derive(Debug, Clone, Copy)]
pub struct Sighting<'a> {
    pub account_id: &'a str,
    pub account: &'a str,
    /// Where Minecraft services serve it.
    pub url: &'a str,
    pub model: SkinModel,
    /// Its picture as served, when it could be fetched.
    pub png: Option<&'a [u8]>,
    /// The picture just uploaded that Minecraft services now serve at
    /// `url`. They may store it changed, so it decides the entry.
    pub uploaded: Option<&'a [u8]>,
    /// It is the skin in use. An earlier skin Minecraft services still
    /// list is seen once per account: listing it again is no new use.
    pub in_use: bool,
}

/// Whether the library already has the skin served at `url`, so its
/// picture need not be fetched to [`remember`] it.
pub fn knows(launcher: &Launcher, url: &str) -> Result<bool, LibraryError> {
    Ok(Library::open(launcher)?
        .skins
        .iter()
        .any(|s| s.served_at(url)))
}

/// Remember that Minecraft services showed a skin on an account. Returns
/// the library skin, or `None` when there is no picture to keep (it is
/// neither known by its address nor fetched).
pub fn remember(
    launcher: &Launcher,
    sighting: &Sighting,
) -> Result<Option<LibrarySkin>, LibraryError> {
    remember_at(launcher, sighting, now())
}

fn remember_at(
    launcher: &Launcher,
    s: &Sighting,
    at: u64,
) -> Result<Option<LibrarySkin>, LibraryError> {
    let mut library = Library::open(launcher)?;
    let key = texture_key(s.url).to_owned();
    let i = if let Some(up) = s.uploaded {
        library.entry_for(up, s.model, at, "the uploaded skin")?
    } else if let Some(i) = library.skins.iter().position(|e| e.served_at(s.url)) {
        i
    } else if let Some(png) = s.png {
        library.entry_for(png, s.model, at, "the skin picture")?
    } else {
        return Ok(None);
    };
    let skin = &mut library.skins[i];
    skin.model = s.model;
    if !key.is_empty() && !skin.urls.contains(&key) {
        skin.urls.insert(0, key);
        skin.urls.truncate(MAX_URLS);
    }
    let before = skin
        .seen
        .iter()
        .position(|seen| seen.account_id == s.account_id);
    if !s.in_use && before.is_some() {
        let skin = skin.clone();
        library.save()?;
        return Ok(Some(skin));
    }
    skin.seen.retain(|seen| seen.account_id != s.account_id);
    skin.seen.insert(
        0,
        Seen {
            account_id: s.account_id.to_owned(),
            account: s.account.to_owned(),
            at,
        },
    );
    let skin = skin.clone();
    library.save()?;
    Ok(Some(skin))
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::LauncherConfig;
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;

    use super::*;

    fn png(rgba: [u8; 4]) -> Vec<u8> {
        let mut i = Image::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                i.set(x, y, rgba);
            }
        }
        i.encode_png()
    }

    fn slim(rgba: [u8; 4]) -> Vec<u8> {
        let mut i = Image::decode_png(&png(rgba)).unwrap();
        for y in 16..32 {
            for x in 54..56 {
                i.set(x, y, [0; 4]);
            }
        }
        i.encode_png()
    }

    fn setup() -> (tempfile::TempDir, Launcher) {
        let dir = tempfile::tempdir().unwrap();
        let config = LauncherConfig::new(dir.path());
        let launcher = Launcher::with_client(
            config,
            Client::new(std::sync::Arc::new(MemoryTransport::new())),
        );
        (dir, launcher)
    }

    fn seen<'a>(url: &'a str, png: Option<&'a [u8]>) -> Sighting<'a> {
        Sighting {
            account_id: "069a79f444e94726a5befca90e38aaf5",
            account: "Alex",
            url,
            model: SkinModel::Classic,
            png,
            uploaded: None,
            in_use: true,
        }
    }

    #[test]
    fn the_id_is_the_pixels_as_drawn() {
        let a = SkinTexture::from_png(&png([1, 2, 3, 255])).unwrap();
        let b = SkinTexture::from_png(&png([1, 2, 3, 255])).unwrap();
        assert_eq!(skin_id(&a), skin_id(&b));
        assert_eq!(skin_id(&a).len(), 16);
        // Invisible pixels of any colour are the same skin.
        let mut i = Image::decode_png(&png([1, 2, 3, 255])).unwrap();
        i.set(40, 8, [0, 0, 0, 0]);
        let x = SkinTexture::from_image(i.clone()).unwrap();
        i.set(40, 8, [9, 9, 9, 0]);
        let y = SkinTexture::from_image(i).unwrap();
        assert_eq!(skin_id(&x), skin_id(&y));
        assert_ne!(skin_id(&x), skin_id(&a));
    }

    #[test]
    fn guesses_slim_arms() {
        assert_eq!(guess_model(&png([1, 2, 3, 255])), SkinModel::Classic);
        assert_eq!(guess_model(&slim([1, 2, 3, 255])), SkinModel::Slim);
        assert_eq!(guess_model(b"no"), SkinModel::Classic);
    }

    #[test]
    fn adds_renames_and_removes() {
        let (dir, launcher) = setup();
        assert!(list(&launcher).unwrap().is_empty());
        let file = dir.path().join("Red Knight.png");
        std::fs::write(&file, slim([200, 0, 0, 255])).unwrap();
        let red = add_file(&launcher, &file, None, None).unwrap();
        assert_eq!(red.name.as_deref(), Some("Red Knight"));
        assert_eq!(red.model, SkinModel::Slim);
        assert!(red.added);
        assert!(
            dir.path()
                .join(format!("skin-library/{}.png", red.id))
                .is_file()
        );

        // The same pixels again are the same skin.
        let again = add(
            &launcher,
            &slim([200, 0, 0, 255]),
            None,
            Some(SkinModel::Classic),
        )
        .unwrap();
        assert_eq!(again.id, red.id);
        assert_eq!(again.name.as_deref(), Some("Red Knight"));
        assert_eq!(again.model, SkinModel::Classic);
        let blue = add(&launcher, &png([0, 0, 200, 255]), Some("Blue"), None).unwrap();
        assert_eq!(list(&launcher).unwrap().len(), 2);

        let skins = list(&launcher).unwrap();
        assert_eq!(find(&skins, "red knight").unwrap().id, red.id);
        assert_eq!(find(&skins, &red.id[..6]).unwrap().id, red.id);
        assert!(matches!(
            find(&skins, "green"),
            Err(LibraryError::NotFound(_))
        ));
        assert!(matches!(
            find(&skins, &red.id[..3]),
            Err(LibraryError::NotFound(_))
        ));

        let renamed = rename(&launcher, &blue.id, Some(" Ocean ")).unwrap();
        assert_eq!(renamed.name.as_deref(), Some("Ocean"));
        // Added again from a file, it keeps the name given.
        let file = dir.path().join("blue.png");
        std::fs::write(&file, png([0, 0, 200, 255])).unwrap();
        let again = add_file(&launcher, &file, None, None).unwrap();
        assert_eq!(again.name.as_deref(), Some("Ocean"));
        let (png_back, _) = picture(&launcher, &blue.id).unwrap();
        assert_eq!(png_back, png([0, 0, 200, 255]));

        remove(&launcher, &red.id).unwrap();
        assert!(matches!(
            remove(&launcher, &red.id),
            Err(LibraryError::NotFound(_))
        ));
        assert!(
            !dir.path()
                .join(format!("skin-library/{}.png", red.id))
                .exists()
        );
        assert_eq!(list(&launcher).unwrap().len(), 1);

        assert!(matches!(
            add(&launcher, b"not a picture", None, None),
            Err(LibraryError::BadPicture { .. })
        ));
    }

    #[test]
    fn names_that_fit_two_skins_are_refused() {
        let (_d, launcher) = setup();
        add(&launcher, &png([1, 1, 1, 255]), Some("Same"), None).unwrap();
        add(&launcher, &png([2, 2, 2, 255]), Some("same"), None).unwrap();
        let skins = list(&launcher).unwrap();
        assert!(matches!(
            find(&skins, "Same"),
            Err(LibraryError::Ambiguous { ids, .. }) if ids.len() == 2
        ));
    }

    #[test]
    fn remembers_skins_seen_on_accounts() {
        let (_d, launcher) = setup();
        let picture = png([5, 5, 5, 255]);
        // Neither known nor fetched: nothing to keep.
        assert_eq!(
            remember_at(&launcher, &seen("http://t/texture/aaa", None), 10).unwrap(),
            None
        );
        let first = remember_at(&launcher, &seen("http://t/texture/aaa", Some(&picture)), 10)
            .unwrap()
            .unwrap();
        assert!(!first.added);
        assert_eq!(first.seen[0].account, "Alex");
        assert!(knows(&launcher, "https://t/texture/aaa").unwrap());
        assert!(!knows(&launcher, "http://t/texture/bbb").unwrap());

        // Known by its address: no picture needed; the time moves on.
        let again = remember_at(&launcher, &seen("https://t/texture/aaa", None), 20)
            .unwrap()
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(again.seen.len(), 1);
        assert_eq!(again.last_activity(), 20);

        // Another account adds a second sighting, first in the list.
        let mut other = seen("http://t/texture/aaa", None);
        other.account_id = "11111111111111111111111111111111";
        other.account = "Sam";
        let both = remember_at(&launcher, &other, 30).unwrap().unwrap();
        assert_eq!(
            both.seen
                .iter()
                .map(|s| s.account.as_str())
                .collect::<Vec<_>>(),
            ["Sam", "Alex"]
        );
        assert_eq!(list(&launcher).unwrap().len(), 1);

        // Listed again as an earlier skin, it is not used again.
        let mut earlier = seen("http://t/texture/aaa", None);
        earlier.in_use = false;
        let same = remember_at(&launcher, &earlier, 90).unwrap().unwrap();
        assert_eq!(same.last_activity(), 30);
        // An earlier skin new to the library is seen once.
        let other_png = png([6, 6, 6, 255]);
        let mut new = seen("http://t/texture/ddd", Some(&other_png));
        new.in_use = false;
        let first_time = remember_at(&launcher, &new, 95).unwrap().unwrap();
        assert_eq!(first_time.last_activity(), 95);
    }

    #[test]
    fn an_upload_decides_the_entry_of_what_is_served() {
        let (_d, launcher) = setup();
        let mine = add(&launcher, &png([7, 7, 7, 255]), Some("Mine"), None).unwrap();
        // Minecraft services serve a changed file; it is still "Mine".
        let changed = png([7, 7, 8, 255]);
        let uploaded = png([7, 7, 7, 255]);
        let mut s = seen("http://t/texture/ccc", Some(&changed));
        s.model = SkinModel::Slim;
        s.uploaded = Some(&uploaded);
        let skin = remember_at(&launcher, &s, 40).unwrap().unwrap();
        assert_eq!(skin.id, mine.id);
        assert_eq!(skin.model, SkinModel::Slim);
        assert!(skin.served_at("http://t/texture/ccc"));
        // Seen later by its address alone, it is found again.
        let later = remember_at(&launcher, &seen("http://t/texture/ccc", Some(&changed)), 50)
            .unwrap()
            .unwrap();
        assert_eq!(later.id, mine.id);
        assert_eq!(list(&launcher).unwrap().len(), 1);
    }
}
