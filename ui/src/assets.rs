//! Embedded images: the Lucide icons gpui-component draws, and Ferrite's
//! own mark.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Path of the app mark (the block without the tile).
pub const MARK: &str = "ferrite/mark.svg";
/// Path of the app icon (block on its tile).
pub const ICON: &str = "ferrite/icon-128.png";

const MARK_SVG: &[u8] = include_bytes!("../../assets/icons/ferrite-mark.svg");
const ICON_PNG: &[u8] = include_bytes!("../../assets/icons/png/ferrite-128.png");

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            MARK => Ok(Some(Cow::Borrowed(MARK_SVG))),
            ICON => Ok(Some(Cow::Borrowed(ICON_PNG))),
            _ => gpui_kit_assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut list = gpui_kit_assets::AllAssets.list(path)?;
        list.extend(
            [MARK, ICON]
                .into_iter()
                .filter(|p| p.starts_with(path))
                .map(SharedString::from),
        );
        Ok(list)
    }
}
