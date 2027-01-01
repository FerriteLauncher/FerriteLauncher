//! Choosing the icon of a profile: a symbol, a file, or pictures of its
//! modpacks, mods, packs and worlds. A click on one takes it.

use std::path::PathBuf;
use std::sync::Arc;

use ferrite_app::flows::{mods, packs};
use ferrite_app::{Problem, Services};
use ferrite_launcher::{ICON_SYMBOLS, IconColor, PackKind, Profile, ProfileEdit, ProfileIcon};
use gpui::{
    App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::profile_icon::{symbol_tile, tile_color};
use crate::background;
use crate::icons::{self, IconRequest};
use crate::models::icons::IconState;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{has_words, picture_tile};

const TILE: f32 = 40.;
/// Twelve of them in a row, and the space around the dialog.
const DIALOG_WIDTH: f32 = 12. * (TILE + 6.) + 28.;
/// More pictures than this can be filtered.
const FEW: usize = 24;

pub fn open(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| IconPicker::new(profile, window, cx));
    show(view, window, cx);
}

fn show(view: Entity<IconPicker>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(s::CHANGE_ICON)
            .w(px(DIALOG_WIDTH))
            .child(view.clone())
    });
}

/// A picture of something in the profile.
struct Candidate {
    title: SharedString,
    picture: Picture,
}

#[derive(Clone)]
enum Picture {
    /// Of a mod or a pack.
    Project(IconRequest),
    /// Of a world: the file, and the small one for lists.
    World(Arc<Vec<u8>>, PathBuf),
}

/// What was clicked.
enum Choice {
    /// `None` takes the icon away.
    Symbol(Option<ProfileIcon>),
    Picture(Picture),
    File(PathBuf),
}

/// The pictures there may be in `profile`: what it was made of first, and
/// mods that only others need last of the mods. What cannot be read has
/// none here; its own tab says why.
fn candidates(services: &Services, profile: &Profile) -> Vec<Candidate> {
    let mut found = Vec::new();
    let mut project = |title: &str, url: Option<&str>, file: Option<PathBuf>| {
        if let Some(request) = IconRequest::new(url, file) {
            found.push(Candidate {
                title: title.to_owned().into(),
                picture: Picture::Project(request),
            });
        }
    };
    let launcher = services.launcher_for(profile);
    if let Some((dir, list)) = launcher
        .mods(profile)
        .ok()
        .and_then(|m| Some((m.mods_dir(), mods::installed(&m).ok()?)))
    {
        for pack in &list.packs {
            project(&pack.record.name, pack.record.icon_url.as_deref(), None);
        }
        for explicit in [true, false] {
            for row in list
                .rows
                .iter()
                .filter(|r| r.installed.explicit == explicit)
            {
                let m = &row.installed;
                let file = (!row.file_missing).then(|| dir.join(m.disk_name()));
                project(&m.title, m.icon_url.as_deref(), file);
            }
            if explicit {
                for jar in &list.untracked {
                    project(&jar.file, None, Some(dir.join(jar.disk_name())));
                }
            }
        }
    }
    for kind in [PackKind::ResourcePack, PackKind::Shader] {
        let Ok(manager) = launcher.packs(profile) else {
            continue;
        };
        let Ok(list) = packs::list(&launcher, profile, kind) else {
            continue;
        };
        for row in &list.rows {
            let url = row.installed.as_ref().and_then(|p| p.icon_url.as_deref());
            let file = (!row.file_missing).then(|| manager.dir(kind).join(&row.name));
            project(row.title(), url, file);
        }
    }
    let cache = launcher.layout().icon_cache_dir();
    for world in launcher.worlds().unwrap_or_default() {
        if let Some(bytes) = world.icon
            && let Some(small) = icons::from_bytes(&bytes, &cache)
        {
            found.push(Candidate {
                title: world.name.into(),
                picture: Picture::World(Arc::new(bytes), small),
            });
        }
    }
    found
}

struct IconPicker {
    profile: Profile,
    /// `None` while they are looked for.
    candidates: Option<Vec<Candidate>>,
    filter: Entity<InputState>,
    color: IconColor,
    error: Option<String>,
    busy: bool,
}

impl IconPicker {
    fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let icons = AppState::get(cx).icons.clone();
        cx.observe(&icons, |_, _, cx| cx.notify()).detach();
        let placeholder = s::filter_placeholder(s::ICONS_WORD);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
            if let InputEvent::Change = e {
                cx.notify();
            }
        })
        .detach();
        // Without its folder there is nothing to look at.
        let known = profile.folder.problem.is_none();
        if known {
            let (services, p) = (AppState::services(cx), profile.clone());
            let work = background::run(move || candidates(&services, &p));
            cx.spawn(async move |this, cx| {
                let found = work.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.candidates = Some(found);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        Self {
            profile: profile.clone(),
            candidates: (!known).then(Vec::new),
            filter,
            color: match &profile.icon {
                Some(ProfileIcon::Symbol { color, .. }) => *color,
                _ => IconColor::default(),
            },
            error: None,
            busy: false,
        }
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let services = AppState::services(cx);
        let id = self.profile.id.clone();
        let work = background::run(move || {
            let store = services.profiles();
            let cache = store.layout().icon_cache_dir();
            let png = match choice {
                Choice::Symbol(icon) => Err(icon),
                Choice::Picture(Picture::Project(request)) => {
                    Ok(icons::for_profile(&request, services.client(), &cache))
                }
                Choice::Picture(Picture::World(bytes, _)) => Ok(icons::profile_png(&bytes)),
                Choice::File(path) => Ok(icons::profile_png_of_file(&path)),
            };
            let text = |e| Problem::from_error(&e).full_text();
            let icon = match png {
                Err(icon) => icon,
                Ok(png) => {
                    let png = png.map_err(|e| s::icon_failed(&e))?;
                    Some(store.keep_picture(&png).map_err(text)?)
                }
            };
            // Only the icon: what else changed meanwhile is kept.
            let edit = ProfileEdit {
                icon: Some(icon),
                ..Default::default()
            };
            store.update(&id, &edit).map_err(text)
        });
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await.unwrap_or_else(Err);
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(p) => {
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(p, cx));
                        window.close_dialog(cx);
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::CHANGE_ICON.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.choose(Choice::File(path), window, cx);
                    }
                }
                Ok(Err(e)) => {
                    this.error = Some(s::file_picker_failed(&e.to_string()));
                    cx.notify();
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// The pictures from the profile, unless it has none.
    fn render_candidates(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let muted = cx.theme().muted;
        let heading = h_flex()
            .h(px(24.))
            .justify_between()
            .child(heading(s::ICONS_OF_PROFILE));
        let Some(candidates) = &self.candidates else {
            return Some(
                v_flex()
                    .gap_2()
                    .child(heading)
                    .child(h_flex().h(px(TILE)).child(Spinner::new()))
                    .into_any_element(),
            );
        };
        let typed = self.filter.read(cx).value().to_lowercase();
        let words: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
        let icons = AppState::get(cx).icons.clone();
        let mut with_picture = 0;
        let mut tiles = Vec::new();
        for (ix, c) in candidates.iter().enumerate() {
            let picture = match &c.picture {
                Picture::World(_, small) => Some(small.clone()),
                Picture::Project(request) => {
                    match icons.update(cx, |icons, _| icons.state(request)) {
                        IconState::Ready(path) => Some(path),
                        IconState::Loading => None,
                        IconState::Missing => continue,
                    }
                }
            };
            with_picture += 1;
            if !has_words(&words, &[&c.title]) {
                continue;
            }
            let Some(picture) = picture else {
                tiles.push(
                    div()
                        .size(px(TILE))
                        .m(px(3.))
                        .rounded(px(6.))
                        .bg(muted)
                        .into_any_element(),
                );
                continue;
            };
            let image = picture_tile(Some(picture), &c.title, px(TILE), cx);
            let choice = c.picture.clone();
            tiles.push(
                tile(("icon-of-profile", ix), c.title.clone(), false, cx)
                    .child(image)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(Choice::Picture(choice.clone()), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if with_picture == 0 {
            return None;
        }
        let nothing = tiles.is_empty();
        Some(
            v_flex()
                .gap_2()
                .child(heading.when(with_picture > FEW, |d| {
                    d.child(
                        div()
                            .w(px(200.))
                            .child(Input::new(&self.filter).xsmall().cleanable(true)),
                    )
                }))
                .child(
                    h_flex()
                        .id("icons-of-profile")
                        .flex_wrap()
                        // The rings of the outer ones reach the edge.
                        .mx(px(-3.))
                        .max_h(px(4. * (TILE + 6.)))
                        .overflow_y_scroll()
                        .children(tiles)
                        .when(nothing, |d| {
                            d.px(px(3.)).child(crate::widgets::nothing_matches(cx))
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_symbols(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let color = self.color;
        let now = self.profile.icon.as_ref();
        let ring = cx.theme().foreground;
        let colors = IconColor::ALL.map(|c| {
            div()
                .id(c.key())
                .debug_selector(|| format!("color-{}", c.key()))
                .p(px(2.))
                .rounded_full()
                .border_2()
                .border_color(if c == color {
                    ring
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .child(div().size(px(16.)).rounded_full().bg(tile_color(c)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = c;
                    cx.notify();
                }))
        });
        let symbols = ICON_SYMBOLS.map(|symbol| {
            let icon = ProfileIcon::symbol(symbol, color);
            let chosen = matches!(now, Some(ProfileIcon::Symbol { symbol: s, .. }) if s == symbol);
            tile(symbol, s::symbol_name(symbol).into(), chosen, cx)
                .debug_selector(|| format!("symbol-{symbol}"))
                .child(symbol_tile(symbol, color, px(TILE)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(Choice::Symbol(Some(icon.clone())), window, cx)
                }))
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .h(px(24.))
                    .justify_between()
                    .child(heading(s::ICON_SYMBOLS))
                    .child(h_flex().gap_1().children(colors)),
            )
            .child(h_flex().flex_wrap().mx(px(-3.)).children(symbols))
    }
}

fn heading(text: &'static str) -> impl IntoElement {
    div().text_sm().font_medium().child(text)
}

/// The place of one icon to choose, with a ring around it under the pointer
/// and when it is `chosen`.
fn tile(
    id: impl Into<ElementId>,
    name: SharedString,
    chosen: bool,
    cx: &App,
) -> Stateful<gpui::Div> {
    let theme = cx.theme();
    let (ring, over) = (theme.foreground, theme.muted_foreground);
    div()
        .id(id)
        .p(px(1.))
        .rounded(px(8.))
        .border_2()
        .border_color(if chosen {
            ring
        } else {
            gpui::transparent_black()
        })
        .when(!chosen, |d| d.hover(|d| d.border_color(over)))
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
}

impl Render for IconPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        // The pictures come and go while they are looked for. They are under
        // the rest, or it would move away from a pointer about to click.
        v_flex()
            .gap_4()
            .child(self.render_symbols(cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("icon-from-file")
                            .outline()
                            .icon(Icon::new(IconName::Image))
                            .label(s::ICON_FROM_FILE)
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                            ),
                    )
                    .when(self.profile.icon.is_some(), |d| {
                        d.child(
                            Button::new("remove-icon")
                                .ghost()
                                .label(s::REMOVE_ICON)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.choose(Choice::Symbol(None), window, cx)
                                })),
                        )
                    }),
            )
            .children(self.render_candidates(cx))
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(danger).child(e))
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::testing::{Empty, wait_for, window_with};

    fn png(edge: u32) -> Vec<u8> {
        let picture =
            image::RgbaImage::from_pixel(edge, edge, image::Rgba([9, 99, (edge % 256) as u8, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn profile(cx: &App) -> Profile {
        AppState::get(cx)
            .profiles
            .read(cx)
            .get("p")
            .unwrap()
            .clone()
    }

    fn click(what: &'static str, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let at = cx.debug_bounds(what).expect(what).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_click_on_a_symbol_takes_it(cx: &mut TestAppContext) {
        let (dir, _view, mut cx) = window_with(&["P"], cx, |_, _| Empty);
        let cx = &mut cx;
        cx.update(|window, cx| {
            let p = profile(cx);
            open(&p, window, cx)
        });
        click("color-teal", cx);
        click("symbol-gem", cx);
        let gem = Some(ProfileIcon::symbol("gem", IconColor::Teal));
        wait_for(cx, |cx| profile(cx).icon == gem);
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        let saved = std::fs::read_to_string(dir.path().join("profiles/p.json")).unwrap();
        assert!(saved.contains(r#""symbol": "gem""#), "{saved}");
    }

    /// A click that is on its way while the pictures are looked for lands on
    /// what it was meant for.
    #[gpui::test]
    fn the_symbols_stay_where_they_are(cx: &mut TestAppContext) {
        let (dir, _view, mut cx) = window_with(&["P"], cx, |_, _| Empty);
        let cx = &mut cx;
        let world = dir.path().join("instances/p/saves/Home");
        for pictures in [0, 1] {
            if pictures == 1 {
                std::fs::create_dir_all(&world).unwrap();
                std::fs::write(world.join("icon.png"), png(64)).unwrap();
                std::fs::write(world.join("level.dat"), b"damaged").unwrap();
            }
            let picker = cx.update(|window, cx| {
                let p = profile(cx);
                let picker = cx.new(|cx| IconPicker::new(&p, window, cx));
                show(picker.clone(), window, cx);
                picker
            });
            let places = |cx: &mut VisualTestContext| {
                ["color-teal", "symbol-gem", "symbol-tree-pine"]
                    .map(|what| cx.debug_bounds(what).expect(what))
            };
            let found = |cx: &App| picker.read(cx).candidates.as_ref().map(Vec::len);
            // What other threads found is taken in only by `wait_for`.
            let before = places(cx);
            assert_eq!(cx.read(found), None);
            wait_for(cx, |cx| found(cx).is_some());
            assert_eq!(cx.read(found), Some(pictures));
            assert_eq!(places(cx), before);
            cx.update(|window, cx| window.close_dialog(cx));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn pictures_are_copied(cx: &mut TestAppContext) {
        let (dir, _view, mut cx) = window_with(&["P"], cx, |_, _| Empty);
        let cx = &mut cx;
        let world = dir.path().join("instances/p/saves/Home");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("icon.png"), png(64)).unwrap();
        std::fs::write(world.join("level.dat"), b"damaged").unwrap();
        let p = cx.update(|_, cx| profile(cx));
        let picker = cx.update(|window, cx| cx.new(|cx| IconPicker::new(&p, window, cx)));
        let found = picker.clone();
        wait_for(cx, move |cx| found.read(cx).candidates.is_some());
        let choice = picker.read_with(cx, |v, _| {
            let all = v.candidates.as_ref().unwrap();
            assert_eq!(all.len(), 1);
            all[0].picture.clone()
        });

        let kept = |cx: &App| {
            let layout = ferrite_paths::Layout::new(AppState::get(cx).root.clone());
            profile(cx).icon.and_then(|i| i.picture(&layout))
        };
        picker.update_in(cx, |v, window, cx| {
            v.choose(Choice::Picture(choice), window, cx)
        });
        wait_for(cx, |cx| kept(cx).is_some());
        let first = cx.read(kept).unwrap();
        assert_eq!(image::image_dimensions(&first).unwrap(), (128, 128));
        std::fs::remove_dir_all(&world).unwrap();
        assert!(first.is_file());

        // A file of the user's own takes its place.
        let file = dir.path().join("photo.png");
        std::fs::write(&file, png(300)).unwrap();
        picker.update_in(cx, |v, window, cx| v.choose(Choice::File(file), window, cx));
        let before = first.clone();
        wait_for(cx, move |cx| kept(cx).is_some_and(|now| now != before));
        assert!(!first.exists());

        // One that is no picture changes nothing.
        let text = dir.path().join("notes.png");
        std::fs::write(&text, "hello").unwrap();
        let before = cx.read(kept);
        picker.update_in(cx, |v, window, cx| v.choose(Choice::File(text), window, cx));
        let failed = picker.clone();
        wait_for(cx, move |cx| failed.read(cx).error.is_some());
        assert_eq!(cx.read(kept), before);

        picker.update_in(cx, |v, window, cx| {
            v.choose(Choice::Symbol(None), window, cx)
        });
        wait_for(cx, |cx| profile(cx).icon.is_none());
        let left = std::fs::read_dir(dir.path().join("profile-icons")).unwrap();
        assert_eq!(left.count(), 0);
    }

    #[test]
    fn symbols_have_names() {
        assert_eq!(s::symbol_name("tree-pine"), "Tree pine");
        assert_eq!(s::symbol_name("gamepad-2"), "Gamepad");
    }
}
