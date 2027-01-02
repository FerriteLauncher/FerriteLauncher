//! Views: the window layout, its pages and dialogs.

pub mod accounts;
pub mod add_dialog;
pub mod add_files;
pub mod add_modpack;
pub mod add_profile;
pub mod advanced_tab;
pub mod appearance;
pub mod carry;
pub mod console;
pub mod crash;
pub mod culprit;
pub mod folder;
pub mod going_back;
pub mod groups;
pub mod history_tab;
pub mod icon_picker;
pub mod import_modpack;
pub mod installed_mods;
pub mod jobs;
pub mod memory_field;
pub mod menu;
pub mod migrate;
pub mod mod_change;
pub mod mod_fix;
pub mod mod_list;
pub mod mod_project;
pub mod mod_undo;
pub mod mods_tab;
pub mod multiplayer_tab;
pub mod new_profile;
pub mod overview;
pub mod pack_picker;
pub mod pack_update;
pub mod packs_tab;
pub mod play;
pub mod problem;
pub mod profile;
pub mod profile_actions;
pub mod profile_icon;
pub mod project_details;
pub mod reorder;
pub mod sandbox_tab;
pub mod server_tab;
pub mod settings;
pub mod shell;
pub mod template_edit;
pub mod templates;
pub mod version_cell;
pub mod version_fields;
pub mod versions_tab;
pub mod worlds_tab;

#[cfg(test)]
mod tests {
    use ferrite_launcher::Profile;
    use gpui::{App, TestAppContext, Window};
    use gpui_component::WindowExt as _;

    use super::*;
    use crate::state::AppState;
    use crate::state::testing::{Empty, press, window_with};

    /// Enter in a text field must not close the dialog around it as if it
    /// was cancelled: what was typed would be lost.
    #[gpui::test]
    fn enter_closes_no_dialog_that_is_not_done(cx: &mut TestAppContext) {
        type Open = fn(&Profile, &mut Window, &mut App);
        let dialogs: [(&str, &'static str, Open); 6] = [
            // The first field is the template there.
            ("new profile", "tab enter", |_, w, cx| {
                add_profile::open(add_profile::Way::New, w, cx)
            }),
            ("new template", "enter", |_, w, cx| {
                templates::open_new(None, w, cx)
            }),
            ("add mods", "enter", |p, w, cx| {
                add_dialog::open(p, add_dialog::Adding::Mods, w, cx)
            }),
            ("add mod project", "enter", |p, w, cx| {
                mod_project::open_add(p, gpui::WeakEntity::new_invalid(), w, cx)
            }),
            ("export list", "enter", mod_list::open_export),
            ("import list", "enter", mod_list::open_import),
        ];
        let (_dir, _view, mut cx) = window_with(&["P"], cx, |_, _| Empty);
        let cx = &mut cx;
        let mut closed = Vec::new();
        for (name, keys, open) in dialogs {
            cx.update(|window, cx| {
                let p = AppState::get(cx).profiles.read(cx).get("p").cloned();
                open(&p.unwrap(), window, cx);
            });
            if !press(keys, cx) {
                closed.push(name);
            }
            cx.update(|window, cx| window.close_all_dialogs(cx));
            cx.run_until_parked();
        }
        assert!(closed.is_empty(), "{closed:?}");
    }
}
