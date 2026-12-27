//! Pictures of mods and packs for lists: fetched or read once, shrunk,
//! and kept on disk.
//!
//! A picture comes from the address its source gave (Modrinth's icon,
//! CurseForge's logo thumbnail) or, without one or when that cannot be
//! fetched, from the jar or pack file itself (see
//! [`ferrite_mods::scan::read_icon`]). Either is decoded, shrunk to fit a
//! square of [`ICON_PIXELS`] and saved as PNG under the icon cache, so a
//! list draws small pictures whatever the originals were, and later
//! sessions read them from disk without asking the source again.
//!
//! Everything here blocks; [`crate::models::icons`] runs it on worker
//! threads.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ferrite_net::Client;
use image::{
    DynamicImage, GenericImageView as _, ImageDecoder as _, ImageFormat, RgbaImage, imageops,
};

/// Edge of a cached picture in pixels: lists draw icons at 32 to 40
/// logical pixels, so this is sharp on screens with twice the density.
pub const ICON_PIXELS: u32 = 64;
/// Edge of a picture that a profile has as its icon, which its page shows
/// larger than a list.
const PROFILE_PIXELS: u32 = 128;
/// Largest picture downloaded.
const MAX_DOWNLOAD_BYTES: u64 = 4 << 20;
/// Largest edge decoded, so a huge or hostile picture cannot take much
/// memory.
const MAX_DECODED_EDGE: u32 = 4096;
/// The same for a file that the user chose, which may be a photo.
const MAX_CHOSEN_BYTES: u64 = 64 << 20;
const MAX_CHOSEN_EDGE: u32 = 16384;

/// Where to get one project's picture, in the order tried.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IconRequest {
    /// Address the source gave for the project's icon.
    pub url: Option<String>,
    /// The installed jar or pack (a file or an unzipped pack folder).
    pub file: Option<PathBuf>,
}

impl IconRequest {
    /// `None` when there is nowhere to look.
    pub fn new(url: Option<&str>, file: Option<PathBuf>) -> Option<Self> {
        let url = url
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_owned);
        (url.is_some() || file.is_some()).then_some(Self { url, file })
    }

    pub fn from_url(url: Option<&str>) -> Option<Self> {
        Self::new(url, None)
    }
}

/// The cached picture for `request`, fetching or reading it if it is not
/// cached yet. `None` when no place has a picture that can be decoded.
pub fn load(request: &IconRequest, client: &Client, cache_dir: &Path) -> Option<PathBuf> {
    if let Some(url) = &request.url {
        match from_url(url, client, cache_dir) {
            Ok(path) => return Some(path),
            Err(e) => log(&format!("icon {url}: {e}")),
        }
    }
    if let Some(file) = &request.file {
        match from_file(file, cache_dir) {
            Ok(Some(path)) => return Some(path),
            Ok(None) => {}
            Err(e) => log(&format!("icon of {}: {e}", file.display())),
        }
    }
    None
}

fn from_url(url: &str, client: &Client, cache_dir: &Path) -> Result<PathBuf, String> {
    let cached = cached_from_url(url, cache_dir);
    if !cached.is_file() {
        save(&shrink(&download(url, client)?)?, &cached)?;
    }
    Ok(cached)
}

fn cached_from_url(url: &str, cache_dir: &Path) -> PathBuf {
    cache_dir.join(format!("u-{:016x}.png", fnv1a(url.as_bytes())))
}

fn download(url: &str, client: &Client) -> Result<Vec<u8>, String> {
    let mut body = client.open(url).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    body.by_ref()
        .take(MAX_DOWNLOAD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_DOWNLOAD_BYTES {
        return Err(format!("larger than {MAX_DOWNLOAD_BYTES} bytes"));
    }
    Ok(bytes)
}

/// The picture for `request` as a PNG for a profile's icon: the one that
/// [`load`] shows, but larger when its source can still be read.
pub fn for_profile(
    request: &IconRequest,
    client: &Client,
    cache_dir: &Path,
) -> Result<Vec<u8>, String> {
    let mut problem = "there is no picture".to_owned();
    if let Some(url) = &request.url {
        // A list shows the cached one without asking for it again.
        let bytes = download(url, client)
            .and_then(|bytes| profile_png(&bytes))
            .or_else(|e| match fs::read(cached_from_url(url, cache_dir)) {
                Ok(bytes) => profile_png(&bytes),
                Err(_) => Err(e),
            });
        match bytes {
            Ok(png) => return Ok(png),
            Err(e) => problem = e,
        }
    }
    if let Some(file) = &request.file {
        match ferrite_mods::scan::read_icon(file) {
            Ok(Some(bytes)) => return profile_png(&bytes),
            Ok(None) => {}
            Err(e) => problem = e.to_string(),
        }
    }
    Err(problem)
}

/// The picture `bytes` as a PNG for a profile's icon.
pub fn profile_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    png_of(&fit(decode(bytes, MAX_DECODED_EDGE)?, PROFILE_PIXELS))
}

/// The picture file `path`, which the user chose, as a PNG for a profile's
/// icon.
pub fn profile_png_of_file(path: &Path) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_CHOSEN_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    png_of(&fit(decode(&bytes, MAX_CHOSEN_EDGE)?, PROFILE_PIXELS))
}

fn png_of(picture: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// The picture inside `file`. The cache key includes the file's size and
/// time of change, so an updated jar gets its new picture.
fn from_file(file: &Path, cache_dir: &Path) -> Result<Option<PathBuf>, String> {
    // An unzipped pack's picture is its pack.png, whose time changes when
    // the picture does (the folder's own time does not).
    let stamped = if file.is_dir() {
        let picture = file.join("pack.png");
        if !picture.is_file() {
            return Ok(None);
        }
        picture
    } else {
        file.to_owned()
    };
    let meta = fs::metadata(&stamped).map_err(|e| e.to_string())?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let key = format!("{}\0{}\0{modified}", file.display(), meta.len());
    let cached = cache_dir.join(format!("f-{:016x}.png", fnv1a(key.as_bytes())));
    if cached.is_file() {
        return Ok(Some(cached));
    }
    let Some(bytes) = ferrite_mods::scan::read_icon(file).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    save(&shrink(&bytes)?, &cached)?;
    Ok(Some(cached))
}

/// The cached picture made from `bytes`, a picture that came with
/// something already read (a server's or a world's). `None`
/// when it cannot be decoded.
pub fn from_bytes(bytes: &[u8], cache_dir: &Path) -> Option<PathBuf> {
    let cached = cache_dir.join(format!("b-{:016x}.png", fnv1a(bytes)));
    if !cached.is_file()
        && let Err(e) = shrink(bytes).and_then(|p| save(&p, &cached))
    {
        log(&format!("icon: {e}"));
        return None;
    }
    Some(cached)
}

/// The cached picture made from `bytes`, the icon that the server at
/// `address` sent just now. It takes the place of the one before: some
/// servers send another icon each time they are asked.
pub fn from_server(address: &str, bytes: &[u8], cache_dir: &Path) -> Option<PathBuf> {
    let of_server = format!("s-{:016x}-", fnv1a(address.as_bytes()));
    let name = format!("{of_server}{:016x}.png", fnv1a(bytes));
    let cached = cache_dir.join(&name);
    if cached.is_file() {
        return Some(cached);
    }
    if let Err(e) = shrink(bytes).and_then(|p| save(&p, &cached)) {
        log(&format!("icon of {address:?}: {e}"));
        return None;
    }
    for entry in fs::read_dir(cache_dir).into_iter().flatten().flatten() {
        let other = entry.file_name();
        if other.to_string_lossy().starts_with(&of_server) && *other != *name {
            let _ = fs::remove_file(entry.path());
        }
    }
    Some(cached)
}

/// Decode a picture and fit it into an [`ICON_PIXELS`] square, centred
/// on transparency. Small pixel-art icons are enlarged by whole steps
/// without smoothing, so they stay crisp; larger ones are scaled down.
pub fn shrink(bytes: &[u8]) -> Result<RgbaImage, String> {
    Ok(fit(decode(bytes, MAX_DECODED_EDGE)?, ICON_PIXELS))
}

/// Decode a picture that has something in it and is turned as its camera
/// was held.
fn decode(bytes: &[u8], max_edge: u32) -> Result<DynamicImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let turned = decoder.orientation().map_err(|e| e.to_string())?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    picture.apply_orientation(turned);
    if picture.width() == 0 || picture.height() == 0 {
        return Err("the picture is empty".into());
    }
    Ok(picture)
}

/// Fit `picture` into an `edge` square, as [`shrink`] says.
fn fit(picture: DynamicImage, edge: u32) -> RgbaImage {
    let (w, h) = picture.dimensions();
    let longest = w.max(h);
    let fitted = if longest <= edge / 2 {
        let step = edge / longest;
        picture.resize(w * step, h * step, imageops::FilterType::Nearest)
    } else if longest == edge && w == h {
        picture
    } else {
        picture.resize(edge, edge, imageops::FilterType::Lanczos3)
    }
    .to_rgba8();
    let mut square = RgbaImage::new(edge, edge);
    let x = (edge - fitted.width()) / 2;
    let y = (edge - fitted.height()) / 2;
    imageops::overlay(&mut square, &fitted, x.into(), y.into());
    square
}

/// Write `picture` as PNG to `path` through a temporary file, so a
/// reader never sees half a picture.
fn save(picture: &RgbaImage, path: &Path) -> Result<(), String> {
    let dir = path.parent().ok_or("the cache path has no folder")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(
        ".{}.{}-{:?}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("icon"),
        std::process::id(),
        std::thread::current().id()
    ));
    picture
        .save_with_format(&tmp, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

/// 64-bit FNV-1a: a stable name for a cache file (std's hasher may change
/// between Rust releases).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A missing icon is no problem worth a dialog; it goes to stderr for
/// whoever runs the app from a terminal.
fn log(message: &str) {
    eprintln!("ferrite-ui: {message}");
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;
    use image::Rgba;

    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let picture = RgbaImage::from_pixel(w, h, Rgba([200, 30, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn jar(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, data) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn requests_need_a_place_to_look() {
        assert_eq!(IconRequest::new(None, None), None);
        assert_eq!(IconRequest::from_url(Some("")), None);
        assert_eq!(IconRequest::from_url(Some("file:///etc/passwd")), None);
        assert!(IconRequest::from_url(Some("https://cdn/x.png")).is_some());
        assert!(IconRequest::new(None, Some("a.jar".into())).is_some());
    }

    #[test]
    fn shrinks_into_a_square() {
        let wide = shrink(&png(400, 100)).unwrap();
        assert_eq!(wide.dimensions(), (ICON_PIXELS, ICON_PIXELS));
        assert_eq!(wide.get_pixel(0, 0)[3], 0, "padding is transparent");
        assert_eq!(wide.get_pixel(32, 32)[3], 255);

        let tiny = shrink(&png(16, 16)).unwrap();
        assert_eq!(tiny.dimensions(), (ICON_PIXELS, ICON_PIXELS));
        assert_eq!(tiny.get_pixel(0, 0)[3], 255, "16 px fills 64 px");

        assert!(shrink(b"not a picture").is_err());
    }

    #[test]
    fn keeps_a_picture_it_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("icons");
        let first = from_bytes(&png(64, 64), &cache).unwrap();
        assert_eq!(image::open(&first).unwrap().dimensions(), (64, 64));
        assert_eq!(from_bytes(&png(64, 64), &cache), Some(first.clone()));
        assert_ne!(from_bytes(&png(32, 32), &cache), Some(first));
        assert_eq!(from_bytes(b"\x89PNG\r\n\x1a\nbroken", &cache), None);
    }

    #[test]
    fn keeps_one_picture_of_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("icons");
        let other = from_server("b.example", &png(64, 64), &cache).unwrap();
        let first = from_server("a.example", &png(64, 64), &cache).unwrap();
        assert_ne!(first, other);
        assert_eq!(
            from_server("a.example", &png(64, 64), &cache),
            Some(first.clone())
        );
        let second = from_server("a.example", &png(32, 32), &cache).unwrap();
        assert!(second.is_file() && other.is_file());
        assert!(!first.exists());
        assert_eq!(from_server("a.example", b"broken", &cache), None);
        assert!(second.is_file());
    }

    #[test]
    fn downloads_once_then_falls_back_to_the_jar() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("icons");
        let t = Arc::new(MemoryTransport::new());
        let client = Client::new(t.clone());
        t.route("https://cdn/a.png", 200, png(128, 128));

        let request = IconRequest::from_url(Some("https://cdn/a.png")).unwrap();
        let first = load(&request, &client, &cache).unwrap();
        assert_eq!(image::open(&first).unwrap().dimensions(), (64, 64));
        assert_eq!(load(&request, &client, &cache).unwrap(), first);
        assert_eq!(t.requests().len(), 1, "the second time comes from disk");

        // The address fails; the jar's own picture is used.
        let file = dir.path().join("b.jar");
        jar(
            &file,
            &[
                ("fabric.mod.json", br#"{"id": "b", "icon": "b.png"}"#),
                ("b.png", &png(32, 32)),
            ],
        );
        let request = IconRequest::new(Some("https://cdn/gone.png"), Some(file.clone())).unwrap();
        let from_jar = load(&request, &client, &cache).unwrap();
        assert!(from_jar.starts_with(&cache));
        assert_ne!(from_jar, first);

        // A profile gets the same ones, larger, also while the address
        // does not answer.
        let edge = |png: Vec<u8>| image::load_from_memory(&png).unwrap().dimensions();
        let made = |r: &IconRequest| for_profile(r, &client, &cache);
        assert_eq!(edge(made(&request).unwrap()), (128, 128));
        let request = IconRequest::from_url(Some("https://cdn/a.png")).unwrap();
        assert_eq!(edge(made(&request).unwrap()), (128, 128));
        t.route("https://cdn/a.png", 500, Vec::new());
        assert_eq!(edge(made(&request).unwrap()), (128, 128));
        let gone = IconRequest::from_url(Some("https://cdn/gone.png")).unwrap();
        assert!(made(&gone).is_err());

        // Nothing anywhere.
        let bare = dir.path().join("c.jar");
        jar(&bare, &[("c.class", b"x")]);
        assert_eq!(
            load(
                &IconRequest::new(None, Some(bare)).unwrap(),
                &client,
                &cache
            ),
            None
        );
        assert!(
            fs::read_dir(&cache).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")),
            "no temporary files are left"
        );
    }
}
