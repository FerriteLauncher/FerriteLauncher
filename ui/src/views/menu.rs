//! Entries that the right-click menus of several kinds of things have.
//!
//! A menu offers what the buttons of its element do, and what a button for
//! would only be in the way. What cannot be undone asks as the button does.

use std::path::PathBuf;

use ferrite_launcher::{ModSource, PageOf, project_page};
use gpui::{App, ClipboardItem, SharedString, Window};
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

/// An entry for one of many things of a kind, which needs no picture.
pub fn plain_entry(
    label: impl Into<SharedString>,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, window, cx| act(window, cx))
}

/// How the entry that switches something on or off looks.
pub fn switch_look(on: bool) -> (IconName, &'static str) {
    match on {
        true => (IconName::ToggleRight, s::SWITCH_MOD_ON),
        false => (IconName::ToggleLeft, s::SWITCH_MOD_OFF),
    }
}

/// The page of a project of `source` in the browser.
pub fn open_page(source: ModSource, of: PageOf, id: &str, slug: Option<&str>) -> PopupMenuItem {
    let page = project_page(source, of, id, slug);
    let label = s::open_page_on(source.name());
    entry(IconName::ExternalLink, label, move |_, cx| {
        cx.open_url(&page)
    })
}

/// `file` in its folder, in the file manager.
pub fn show_file(file: PathBuf) -> PopupMenuItem {
    entry(IconName::FolderOpen, s::SHOW_IN_FOLDER, move |_, cx| {
        cx.reveal_path(&file)
    })
}

/// `text` for the clipboard.
pub fn copy_text(label: &'static str, text: String) -> PopupMenuItem {
    entry(IconName::ClipboardCopy, label, move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
    })
}

/// Take something out, which asks first.
pub fn remove(act: impl Fn(&mut Window, &mut App) + 'static) -> PopupMenuItem {
    entry(IconName::Trash, s::REMOVE_MENU, act).danger()
}

/// The folder `dir` in the file manager.
pub fn open_folder(dir: PathBuf) -> PopupMenuItem {
    entry(IconName::FolderOpen, s::OPEN_FOLDER_MENU, move |_, cx| {
        cx.open_with_system(&dir)
    })
}
