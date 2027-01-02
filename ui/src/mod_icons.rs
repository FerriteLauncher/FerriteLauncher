//! The pictures of installed mods for places that only know what a mod is
//! called: a finding of the mods check, a question before mods are switched
//! off, a crash. Each is looked for by the title, the file or the id that
//! the place has.

use std::collections::HashMap;
use std::path::Path;

use ferrite_app::flows::mods::InstalledMods;
use ferrite_launcher::{InstalledMod, PackRuns, Profile};
use gpui::{
    App, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, StyleRefinement,
    Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::icons::IconRequest;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::project_icon;

/// The edge of a mod's picture in a line of text.
pub const IN_TEXT: Pixels = px(18.);

/// Windows below this width have no room for names beside other things.
const NARROW: Pixels = px(1000.);

/// The title of each mod in a mods folder and where its picture is, by what
/// the mod is called.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ModIcons(HashMap<String, (String, Option<IconRequest>)>);

fn key(name: &str) -> String {
    let name = name.strip_suffix(".disabled").unwrap_or(name);
    name.to_lowercase()
}

impl ModIcons {
    /// Those of `list`, the mods in `dir`.
    pub fn new(list: &InstalledMods, dir: &Path) -> Self {
        let rows = list.rows.iter().map(|r| {
            let m = &r.installed;
            let file = (!r.file_missing).then(|| dir.join(m.disk_name()));
            let icon = IconRequest::new(m.icon_url.as_deref(), file);
            let names = [Some(&m.file_name), Some(&m.title), m.slug.as_ref()];
            (names.map(|n| n.map(String::as_str)), (&m.title, icon))
        });
        let jars = list.untracked.iter().map(|u| {
            let icon = IconRequest::new(None, Some(dir.join(u.disk_name())));
            let project = list.project_of(&u.file).map(|p| p.project.title());
            ((&u.file, project), icon)
        });
        let jars: Vec<_> = jars.collect();
        let jars = jars.iter().map(|((file, project), icon)| {
            let title = project.as_ref().unwrap_or(file);
            let names = [Some(file.as_str()), project.as_deref(), None];
            (names, (title, icon.clone()))
        });
        let packs = list.packs.iter().map(|p| {
            let icon = IconRequest::from_url(p.record.icon_url.as_deref());
            let name = &p.record.name;
            ([None, Some(name.as_str()), None], (name, icon))
        });
        let all: Vec<_> = rows.chain(jars).chain(packs).collect();
        let mut icons = HashMap::new();
        // Two mods can have a name in common. A file tells most, an id least.
        for i in 0..3 {
            for (names, (title, icon)) in &all {
                if let Some(name) = names[i] {
                    let of = || ((*title).clone(), icon.clone());
                    icons.entry(key(name)).or_insert_with(of);
                }
            }
        }
        Self(icons)
    }

    pub fn get(&self, name: &str) -> Option<&IconRequest> {
        self.0.get(&key(name))?.1.as_ref()
    }

    pub fn title(&self, name: &str) -> Option<&str> {
        Some(&self.0.get(&key(name))?.0)
    }
}

/// The mods of a profile, or those of its server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModsOf {
    pub profile: String,
    pub server: bool,
}

impl ModsOf {
    pub fn new(profile: &Profile, runs: PackRuns) -> Self {
        Self {
            profile: profile.id.clone(),
            server: runs == PackRuns::Server,
        }
    }

    /// The picture of the one that is called `name`.
    pub fn icon(&self, name: impl Into<SharedString>) -> ModIcon {
        ModIcon {
            of: Some(self.clone()),
            ..ModIcon::new(name, None)
        }
    }

    /// The title of the installed mod with this id, or the id as it is.
    pub fn title(&self, id: &str, cx: &App) -> String {
        let icons = AppState::get(cx).icons.read(cx);
        icons.title_of(self, id).unwrap_or(id).to_owned()
    }

    /// The mods called `names`, each with its picture.
    pub fn names(&self, names: impl IntoIterator<Item = impl Into<SharedString>>) -> ModNames {
        let icons = names.into_iter().map(|n| self.icon(n)).collect();
        ModNames::new(icons)
    }
}

/// The picture of a mod, or a tile with its first letter.
#[derive(IntoElement, Clone)]
pub struct ModIcon {
    title: SharedString,
    request: Option<IconRequest>,
    /// Where it is looked for by name without a `request`.
    of: Option<ModsOf>,
    names: Vec<SharedString>,
    size: Pixels,
}

impl ModIcon {
    pub fn new(title: impl Into<SharedString>, request: Option<IconRequest>) -> Self {
        let title = title.into();
        Self {
            names: vec![title.clone()],
            title,
            request,
            of: None,
            size: IN_TEXT,
        }
    }

    pub fn from_url(title: impl Into<SharedString>, url: Option<&str>) -> Self {
        Self::new(title, IconRequest::from_url(url))
    }

    pub fn installed(m: &InstalledMod) -> Self {
        Self::from_url(m.title.clone(), m.icon_url.as_deref())
    }

    /// Look for it among these mods when its address is not known.
    pub fn or_of(mut self, of: &ModsOf) -> Self {
        self.of = Some(of.clone());
        self
    }

    /// It may be known by this name, too.
    pub fn or_named(mut self, name: impl Into<SharedString>) -> Self {
        self.names.push(name.into());
        self
    }

    /// Say this, while the picture stays that of the name it has.
    pub fn titled(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// The picture and what the mod is called, in a line.
    pub fn with_title(self) -> gpui::Div {
        let title = self.title.clone();
        self.beside(div().min_w_0().truncate().child(title))
    }

    /// The picture with `text` beside it, which can take several lines.
    pub fn beside(self, text: impl IntoElement) -> gpui::Div {
        h_flex()
            .min_w_0()
            .gap_1p5()
            .child(self)
            .child(div().min_w_0().child(text))
    }
}

impl RenderOnce for ModIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let request = self.request.or_else(|| {
            let icons = AppState::get(cx).icons.clone();
            let of = self.of?;
            icons.update(cx, |icons, cx| {
                let mut names = self.names.iter();
                names.find_map(|name| icons.of_mod(&of, name, cx))
            })
        });
        project_icon(request.as_ref(), &self.title, self.size, cx)
    }
}

/// Mods in lines, as many as fit into each.
#[derive(IntoElement)]
pub struct ModNames {
    mods: Vec<ModIcon>,
    most: usize,
    one_line: bool,
    style: StyleRefinement,
}

impl ModNames {
    pub fn new(mods: Vec<ModIcon>) -> Self {
        Self {
            mods,
            most: 12,
            one_line: false,
            style: StyleRefinement::default(),
        }
    }

    /// Only the first few, in a line that is cut where the room ends. In a
    /// narrow window only their pictures.
    pub fn in_one_line(self) -> Self {
        Self {
            most: 5,
            one_line: true,
            ..self
        }
    }
}

impl Styled for ModNames {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for ModNames {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let narrow = window.viewport_size().width < NARROW;
        let more = self.mods.len().saturating_sub(self.most);
        // One more takes no more room than saying so.
        let (most, more) = match more {
            0 | 1 => (self.mods.len(), 0),
            more => (self.most, more),
        };
        let mods = self.mods.into_iter().take(most);
        let one_line = self.one_line;
        h_flex()
            .when(!one_line, |d| d.flex_wrap())
            .gap_x_3()
            .gap_y_1()
            .text_sm()
            .children(mods.map(|m| match one_line {
                true if narrow => m.into_any_element(),
                true => m.with_title().flex_none().into_any_element(),
                false => m.with_title().max_w_full().into_any_element(),
            }))
            .when(more > 0, |d| {
                let muted = cx.theme().muted_foreground;
                let more = div().flex_none().text_color(muted).child(s::and_more(more));
                d.child(more)
            })
            .refine_style(&self.style)
    }
}

/// A line of what a dialog tells: the picture of the mod it is about, and
/// what is said about it.
#[derive(Clone)]
pub struct Line {
    pub icon: Option<ModIcon>,
    pub text: SharedString,
    /// Something that the user has to know.
    pub warning: bool,
}

impl Line {
    pub fn new(icon: ModIcon, text: impl Into<SharedString>) -> Self {
        Self {
            icon: Some(icon),
            text: text.into(),
            warning: false,
        }
    }

    /// It is not about a mod.
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            text: text.into(),
            warning: false,
        }
    }

    pub fn warning(self, warning: bool) -> Self {
        Self { warning, ..self }
    }
}

/// `lines` below each other, warnings in the warning colour.
pub fn lines_panel(lines: impl IntoIterator<Item = Line>, cx: &App) -> gpui::Div {
    let color = cx.theme().warning;
    let alert = move || {
        let icon = Icon::new(IconName::TriangleAlert).small();
        icon.flex_none().text_color(color)
    };
    let line = |l: Line| {
        let start = match l.icon {
            Some(icon) => icon.into_any_element(),
            None => h_flex()
                .flex_none()
                .size(IN_TEXT)
                .justify_center()
                .map(|d| match l.warning {
                    true => d.child(alert()),
                    false => d.child(Icon::new(IconName::Dot).small()),
                })
                .into_any_element(),
        };
        h_flex()
            .gap_2()
            .items_start()
            .text_sm()
            .child(div().flex_none().mt(px(1.)).child(start))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(l.warning, |d| d.text_color(color))
                    .child(l.text),
            )
    };
    v_flex().gap_1p5().children(lines.into_iter().map(line))
}

/// The title of a dialog about a mod, with its picture.
pub fn dialog_title(icon: ModIcon, title: impl Into<SharedString>) -> impl IntoElement {
    let title = div().min_w_0().truncate().child(title.into());
    h_flex()
        .gap_2()
        // Not under the button that closes the dialog.
        .pr_6()
        .child(icon.size(px(24.)))
        .child(title)
}

/// `button` with the picture of the mod it is about before `label`.
pub fn button_with(button: Button, icon: ModIcon, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    let text = div().min_w_0().truncate().child(label.clone());
    button.accessibility_label(label).child(
        h_flex()
            .min_w_0()
            .gap_1p5()
            .child(icon.size(px(14.)))
            .child(text),
    )
}

#[cfg(test)]
mod tests {
    use ferrite_app::flows::mods::{InstalledRow, UntrackedJar};
    use ferrite_launcher::{ModLoader, Target};

    use super::*;

    #[test]
    fn a_mod_is_found_by_each_of_its_names() {
        let row = |title: &str, slug: &str, file: &str, icon: Option<&str>| InstalledRow {
            installed: serde_json::from_value(serde_json::json!({
                "source": "modrinth", "project_id": slug, "slug": slug, "title": title,
                "version_id": "v", "version_number": "1", "channel": "release",
                "file_name": file, "explicit": true, "icon_url": icon,
                "target": {"game_version": "1.21.1", "loader": "fabric"},
            }))
            .unwrap(),
            required_by: Vec::new(),
            other_target: false,
            file_missing: false,
        };
        let url = "https://cdn/extra.png";
        let list = InstalledMods {
            target: Target::new("1.21.1", ModLoader::Fabric),
            rows: vec![
                // Its id is what the next one is called.
                row("Other", "sodium", "other.jar", None),
                row("Sodium", "sodium-new", "sodium-1.jar", None),
                row("Sodium Extra", "sodium-extra", "extra.jar", Some(url)),
            ],
            untracked: vec![UntrackedJar {
                file: "own.jar".into(),
                off: true,
            }],
            packs: Vec::new(),
            projects: Vec::new(),
        };
        let icons = ModIcons::new(&list, Path::new("mods"));
        let file = |name: &str| icons.get(name).unwrap().file.clone().unwrap();
        for name in ["Sodium Extra", "sodium-extra", "EXTRA.jar"] {
            let icon = icons.get(name).unwrap();
            assert_eq!(icon.url.as_deref(), Some(url), "{name}");
        }
        assert_eq!(file("sodium"), Path::new("mods/sodium-1.jar"));
        assert_eq!(file("own.jar"), Path::new("mods/own.jar.disabled"));
        assert_eq!(file("own.jar.disabled"), file("own.jar"));
        assert_eq!(icons.get("lithium"), None);
        assert_eq!(icons.title("sodium-extra"), Some("Sodium Extra"));
        assert_eq!(icons.title("lithium"), None);
    }
}
