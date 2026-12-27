//! Entries that the right-click menus of several kinds of things have.
//!
//! A menu offers what the buttons of its element do, and what a button for
//! would only be in the way. What cannot be undone asks as the button does.

use std::path::PathBuf;

use gpui::{App, SharedString, Window};
use gpui_component::Icon;
use gpui_component::menu::PopupMenuItem;
use gpui_kit_assets::IconName;

use crate::strings as s;

/// An entry that does `act`.
pub fn entry(
    icon: IconName,
    label: impl Into<SharedString>,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .icon(Icon::new(icon))
        .on_click(move |_, window, cx| act(window, cx))
}

/// The folder `dir` in the file manager.
pub fn open_folder(dir: PathBuf) -> PopupMenuItem {
    entry(IconName::FolderOpen, s::OPEN_FOLDER_MENU, move |_, cx| {
        cx.open_with_system(&dir)
    })
}
