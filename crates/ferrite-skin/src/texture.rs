//! Skin and cape pictures: decoding, checking and the conversions the
//! game applies before it draws them.

use std::io::Cursor;

/// Largest skin or cape file read, in bytes. Real ones are a few
/// kilobytes.
pub const MAX_FILE_BYTES: usize = 1 << 20;
/// Largest cape edge accepted (high-resolution capes are multiples of
/// 64 x 32).
const MAX_CAPE_WIDTH: u32 = 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TextureError {
    #[error("the file is larger than {MAX_FILE_BYTES} bytes, so it is no skin or cape")]
    TooLarge,
    #[error("the file is not a PNG picture ({0})")]
    NotPng(String),
    #[error("a skin must be 64 x 64 or 64 x 32 pixels; this picture is {0} x {1}")]
    SkinSize(u32, u32),
    #[error(
        "a cape must be twice as wide as it is tall, 64 x 32 or a multiple; this picture is {0} x {1}"
    )]
    CapeSize(u32, u32),
}

/// An RGBA picture, 8 bits per channel, rows from the top, not
/// premultiplied.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({} x {})", self.width, self.height)
    }
}

impl Image {
    /// A transparent picture.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 4],
        }
    }

    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }

    pub fn set(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[i..i + 4].copy_from_slice(&rgba);
    }

    /// Decode a PNG of any colour type into RGBA.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, TextureError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(TextureError::TooLarge);
        }
        let bad = |e: png::DecodingError| TextureError::NotPng(e.to_string());
        let mut decoder =
            png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: 64 << 20 });
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(bad)?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| TextureError::NotPng("the picture is too large".into()))?;
        let mut buf = vec![0; size];
        let info = reader.next_frame(&mut buf).map_err(bad)?;
        buf.truncate(info.buffer_size());
        let (width, height) = (info.width, info.height);
        let count = width as usize * height as usize;
        let pixels = match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => buf
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::Indexed => {
                return Err(TextureError::NotPng("unexpected indexed colours".into()));
            }
        };
        if pixels.len() != count * 4 {
            return Err(TextureError::NotPng("the picture data is cut short".into()));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Encode as an RGBA PNG.
    pub fn encode_png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("writing to memory");
            writer
                .write_image_data(&self.pixels)
                .expect("writing to memory");
        }
        out
    }

    /// The `w` x `h` rectangle at `(x, y)`.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Image {
        let mut out = Image::new(w, h);
        for dy in 0..h {
            for dx in 0..w {
                out.set(dx, dy, self.get(x + dx, y + dy));
            }
        }
        out
    }
}

/// Arm width of a skin: wide (4 pixels, "Steve") or slim (3 pixels,
/// "Alex").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SkinModel {
    #[default]
    Classic,
    Slim,
}

impl SkinModel {
    /// The name Minecraft services use (`classic`, `slim`).
    pub fn api_name(self) -> &'static str {
        match self {
            SkinModel::Classic => "classic",
            SkinModel::Slim => "slim",
        }
    }

    /// Reads `CLASSIC`, `classic`, `SLIM`, `slim`, and `wide` and
    /// `default` for classic.
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "classic" | "wide" | "default" => Some(SkinModel::Classic),
            "slim" => Some(SkinModel::Slim),
            _ => None,
        }
    }
}

/// A skin as the game draws it: 64 x 64, with an old 64 x 32 skin
/// converted and the base layer made opaque.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinTexture {
    image: Image,
    /// The file was an old 64 x 32 skin.
    pub legacy: bool,
}

impl SkinTexture {
    /// Read a skin file.
    pub fn from_png(bytes: &[u8]) -> Result<Self, TextureError> {
        Self::from_image(Image::decode_png(bytes)?)
    }

    pub fn from_image(image: Image) -> Result<Self, TextureError> {
        let legacy = match (image.width, image.height) {
            (64, 64) => false,
            (64, 32) => true,
            (w, h) => return Err(TextureError::SkinSize(w, h)),
        };
        let mut out = if legacy {
            let mut full = Image::new(64, 64);
            for y in 0..32 {
                for x in 0..64 {
                    full.set(x, y, image.get(x, y));
                }
            }
            convert_legacy(&mut full);
            notch_transparency_hack(&mut full, 32, 0, 64, 32);
            full
        } else {
            image
        };
        // The game draws the base layer without transparency.
        set_opaque(&mut out, 0, 0, 32, 16);
        set_opaque(&mut out, 0, 16, 64, 32);
        set_opaque(&mut out, 16, 48, 48, 64);
        Ok(Self { image: out, legacy })
    }

    pub fn image(&self) -> &Image {
        &self.image
    }
}

/// The left arm and leg of an old skin are mirrored copies of the right
/// ones, as the game makes them.
fn convert_legacy(image: &mut Image) {
    const COPIES: [(u32, u32, i32, i32, u32, u32); 12] = [
        (4, 16, 16, 32, 4, 4),
        (8, 16, 16, 32, 4, 4),
        (0, 20, 24, 32, 4, 12),
        (4, 20, 16, 32, 4, 12),
        (8, 20, 8, 32, 4, 12),
        (12, 20, 16, 32, 4, 12),
        (44, 16, -8, 32, 4, 4),
        (48, 16, -8, 32, 4, 4),
        (40, 20, 0, 32, 4, 12),
        (44, 20, -8, 32, 4, 12),
        (48, 20, -16, 32, 4, 12),
        (52, 20, -8, 32, 4, 12),
    ];
    for (sx, sy, dx, dy, w, h) in COPIES {
        for y in 0..h {
            for x in 0..w {
                let pixel = image.get(sx + x, sy + y);
                let tx = (sx as i32 + dx) as u32 + (w - 1 - x);
                let ty = (sy as i32 + dy) as u32 + y;
                image.set(tx, ty, pixel);
            }
        }
    }
}

/// Old skins often filled the hat layer with an opaque colour; when the
/// whole area is opaque the game shows none of it.
fn notch_transparency_hack(image: &mut Image, x0: u32, y0: u32, x1: u32, y1: u32) {
    for y in y0..y1 {
        for x in x0..x1 {
            if image.get(x, y)[3] < 128 {
                return;
            }
        }
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let mut p = image.get(x, y);
            p[3] = 0;
            image.set(x, y, p);
        }
    }
}

fn set_opaque(image: &mut Image, x0: u32, y0: u32, x1: u32, y1: u32) {
    for y in y0..y1 {
        for x in x0..x1 {
            let mut p = image.get(x, y);
            p[3] = 255;
            image.set(x, y, p);
        }
    }
}

/// A cape picture: 64 x 32 (the cape itself is the 22 x 17 area at the
/// top left; an elytra uses the rest), or a whole multiple of that size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapeTexture {
    image: Image,
}

impl CapeTexture {
    pub fn from_png(bytes: &[u8]) -> Result<Self, TextureError> {
        Self::from_image(Image::decode_png(bytes)?)
    }

    pub fn from_image(image: Image) -> Result<Self, TextureError> {
        let (w, h) = (image.width, image.height);
        if w == 0 || w % 64 != 0 || h * 2 != w || w > MAX_CAPE_WIDTH {
            return Err(TextureError::CapeSize(w, h));
        }
        Ok(Self { image })
    }

    pub fn image(&self) -> &Image {
        &self.image
    }

    /// Texture pixels per cape model pixel (1 for 64 x 32).
    pub fn scale(&self) -> u32 {
        self.image.width / 64
    }

    /// The outer side of the cape, the part seen from behind the player:
    /// 10 x 16 model pixels.
    pub fn outside(&self) -> Image {
        let s = self.scale();
        self.image.crop(s, s, 10 * s, 16 * s)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Image {
        let mut i = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                i.set(x, y, rgba);
            }
        }
        i
    }

    #[test]
    fn png_round_trip() {
        let mut i = solid(3, 2, [1, 2, 3, 4]);
        i.set(2, 1, [200, 100, 50, 255]);
        let back = Image::decode_png(&i.encode_png()).unwrap();
        assert_eq!(back, i);
    }

    #[test]
    fn rejects_other_sizes_and_files() {
        assert_eq!(
            SkinTexture::from_image(solid(32, 32, [0; 4])),
            Err(TextureError::SkinSize(32, 32))
        );
        assert!(matches!(
            SkinTexture::from_png(b"not a png"),
            Err(TextureError::NotPng(_))
        ));
        assert_eq!(
            CapeTexture::from_image(solid(64, 64, [0; 4])),
            Err(TextureError::CapeSize(64, 64))
        );
        assert!(CapeTexture::from_image(solid(128, 64, [0; 4])).is_ok());
        assert_eq!(
            Image::decode_png(&vec![0; MAX_FILE_BYTES + 1]),
            Err(TextureError::TooLarge)
        );
    }

    #[test]
    fn legacy_skin_gets_mirrored_left_limbs() {
        let mut old = Image::new(64, 32);
        // Right leg, front face: (4..8, 20..32). Mark its leftmost column.
        for y in 20..32 {
            old.set(4, y, [255, 0, 0, 255]);
        }
        // An opaque hat layer everywhere: the game hides it.
        for y in 0..32 {
            for x in 32..64 {
                old.set(x, y, [0, 0, 255, 255]);
            }
        }
        let skin = SkinTexture::from_image(old).unwrap();
        assert!(skin.legacy);
        let i = skin.image();
        assert_eq!((i.width, i.height), (64, 64));
        // Left leg front is at (20..24, 52..64), mirrored: the marked
        // column lands on its right edge.
        assert_eq!(i.get(23, 52), [255, 0, 0, 255]);
        assert_eq!(i.get(20, 52)[0], 0);
        assert_eq!(i.get(40, 8)[3], 0);
    }

    #[test]
    fn base_layer_is_opaque_and_overlay_keeps_alpha() {
        let skin = SkinTexture::from_image(solid(64, 64, [9, 9, 9, 0])).unwrap();
        assert_eq!(skin.image().get(8, 8)[3], 255);
        assert_eq!(skin.image().get(40, 8)[3], 0);
        assert!(!skin.legacy);
    }

    #[test]
    fn models() {
        assert_eq!(SkinModel::parse("SLIM"), Some(SkinModel::Slim));
        assert_eq!(SkinModel::parse("classic"), Some(SkinModel::Classic));
        assert_eq!(SkinModel::parse("x"), None);
        assert_eq!(SkinModel::Slim.api_name(), "slim");
    }
}
