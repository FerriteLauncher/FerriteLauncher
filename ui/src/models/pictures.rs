//! Pictures that a project's page shows, as large as a panel draws them.
//!
//! Views ask [`PicturesModel::get`] while they are drawn; a picture that is
//! not there yet is fetched by a few worker threads and the model notifies
//! when it arrives. Unlike icons (see [`crate::icons`]) they are kept in
//! memory only, and only as long as the dialog that shows them.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::sync::Arc;

use ferrite_net::Client;
use gpui::{Context, RenderImage};
use image::{Frame, GenericImageView as _, RgbaImage, imageops};

/// Pictures fetched at once.
const WORKERS: usize = 4;
/// Largest picture downloaded.
const MAX_DOWNLOAD_BYTES: u64 = 12 << 20;
/// Largest edge decoded, so a huge or hostile picture cannot take much
/// memory.
const MAX_DECODED_EDGE: u32 = 8192;
/// Most memory for decoding one picture.
const MAX_DECODED_BYTES: u64 = 256 << 20;
/// Largest kept: as wide as the panel on a screen with twice the density.
const MAX_WIDTH: u32 = 760;
const MAX_HEIGHT: u32 = 1520;
/// Pictures of projects looked at before are dropped beyond this.
const MAX_KEPT_BYTES: usize = 96 << 20;

/// How far a picture is.
#[derive(Clone)]
pub enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

pub struct PicturesModel {
    states: HashMap<String, Picture>,
    queue: async_channel::Sender<String>,
    kept_bytes: usize,
    /// Texts with pictures that were not asked for (see [`Self::leave_out`]).
    left_out: HashSet<String>,
}

impl PicturesModel {
    pub fn new(client: Client, cx: &mut Context<Self>) -> Self {
        let (queue, jobs) = async_channel::unbounded::<String>();
        let (done_tx, done) = async_channel::unbounded();
        for n in 0..WORKERS {
            let (jobs, done_tx, client) = (jobs.clone(), done_tx.clone(), client.clone());
            // They end when the model, which holds the queue, is gone.
            let spawned = std::thread::Builder::new()
                .name(format!("ferrite-ui-pictures-{n}"))
                .spawn(move || {
                    while let Ok(url) = jobs.recv_blocking() {
                        // Decoders are given what strangers uploaded.
                        let fetch = std::panic::AssertUnwindSafe(|| fetch(&url, &client));
                        let picture = std::panic::catch_unwind(fetch)
                            .unwrap_or_else(|_| Err("it cannot be decoded".into()));
                        if done_tx.send_blocking((url, picture)).is_err() {
                            break;
                        }
                    }
                });
            if let Err(e) = spawned {
                eprintln!("ferrite-ui: could not start a picture worker: {e}");
            }
        }
        cx.spawn(async move |this, cx| {
            while let Ok((url, picture)) = done.recv().await {
                let updated = this.update(cx, |this, cx| {
                    let state = match picture {
                        Ok(picture) => {
                            this.kept_bytes += picture.as_raw().len();
                            Picture::Ready(Arc::new(RenderImage::new([Frame::new(picture)])))
                        }
                        Err(e) => {
                            eprintln!("ferrite-ui: picture {url}: {e}");
                            Picture::Failed
                        }
                    };
                    this.states.insert(url, state);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.on_release(|this, cx| this.drop_all(cx)).detach();
        Self {
            states: HashMap::new(),
            queue,
            kept_bytes: 0,
            left_out: HashSet::new(),
        }
    }

    /// The picture at `url`, which is asked for unless it was already.
    pub fn get(&mut self, url: &str) -> Picture {
        if let Some(picture) = self.states.get(url) {
            return picture.clone();
        }
        let picture = match self.queue.try_send(url.to_owned()) {
            Ok(()) => Picture::Loading,
            Err(_) => Picture::Failed,
        };
        self.states.insert(url.to_owned(), picture.clone());
        picture
    }

    /// The text called `of` has a picture that is not fetched, as its site
    /// is not the source's.
    pub fn leave_out(&mut self, of: &str, cx: &mut Context<Self>) {
        if !self.left_out.contains(of) {
            self.left_out.insert(of.to_owned());
            cx.notify();
        }
    }

    pub fn has_left_out(&self, of: &str) -> bool {
        self.left_out.contains(of)
    }

    /// Another project shows now: make room if there is much.
    pub fn make_room(&mut self, cx: &mut Context<Self>) {
        if self.kept_bytes > MAX_KEPT_BYTES {
            self.drop_all(cx);
        }
    }

    fn drop_all(&mut self, cx: &mut gpui::App) {
        self.states.retain(|_, state| {
            if let Picture::Ready(picture) = state {
                // It is on the graphics card too.
                cx.drop_image(picture.clone(), None);
            }
            matches!(state, Picture::Loading)
        });
        self.kept_bytes = 0;
    }
}

fn fetch(url: &str, client: &Client) -> Result<RgbaImage, String> {
    let body = client.open(url).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    body.take(MAX_DOWNLOAD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_DOWNLOAD_BYTES {
        return Err(format!("larger than {MAX_DOWNLOAD_BYTES} bytes"));
    }
    decode(&bytes)
}

/// The picture in `bytes` (the first one of an animation), scaled down to
/// what a panel can show, in the byte order that gpui draws.
fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODED_EDGE);
    limits.max_image_height = Some(MAX_DECODED_EDGE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let picture = reader.decode().map_err(|e| e.to_string())?;
    let (w, h) = picture.dimensions();
    if w == 0 || h == 0 {
        return Err("the picture is empty".into());
    }
    let mut picture = if w > MAX_WIDTH || h > MAX_HEIGHT {
        picture.resize(MAX_WIDTH, MAX_HEIGHT, imageops::FilterType::Triangle)
    } else {
        picture
    }
    .to_rgba8();
    for pixel in picture.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(picture)
}

#[cfg(test)]
mod tests {
    use ferrite_net::memory::MemoryTransport;
    use gpui::{AppContext as _, TestAppContext};
    use image::{ImageFormat, Rgba};

    use super::*;
    use crate::state::testing::wait_for;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let picture = RgbaImage::from_pixel(w, h, Rgba([200, 30, 10, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn large_pictures_are_scaled_down() {
        let small = decode(&png(30, 20)).unwrap();
        assert_eq!(small.dimensions(), (30, 20));
        assert_eq!(small.get_pixel(0, 0).0, [10, 30, 200, 255], "BGRA");
        assert_eq!(decode(&png(1520, 400)).unwrap().dimensions(), (760, 200));
        assert_eq!(decode(&png(100, 3040)).unwrap().dimensions(), (50, 1520));
        assert!(decode(&png(8193, 1)).is_err(), "too wide");
        assert!(decode(b"<svg/>").is_err());
    }

    #[gpui::test]
    fn each_picture_is_fetched_once(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let t = Arc::new(MemoryTransport::new());
        t.route("https://cdn/a.png", 200, png(30, 20));
        t.route("https://cdn/b.png", 200, "not a picture");
        let model = cx.new(|cx| PicturesModel::new(Client::new(t.clone()), cx));
        let get = |url, cx: &mut TestAppContext| model.update(cx, |m, _| m.get(url));
        for url in [
            "https://cdn/a.png",
            "https://cdn/b.png",
            "https://cdn/a.png",
        ] {
            assert!(matches!(get(url, cx), Picture::Loading));
        }
        wait_for(cx, |cx| {
            let states = &model.read(cx).states;
            states.values().all(|s| !matches!(s, Picture::Loading))
        });
        assert!(matches!(get("https://cdn/a.png", cx), Picture::Ready(_)));
        assert!(matches!(get("https://cdn/b.png", cx), Picture::Failed));
        assert_eq!(t.requests().len(), 2);
        assert_eq!(model.read_with(cx, |m, _| m.kept_bytes), 30 * 20 * 4);
    }
}
