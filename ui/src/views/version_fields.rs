//! Minecraft version, mod loader and loader version pickers, shared by
//! the new-profile dialog and the Versions & Java tab.

use ferrite_launcher::ModLoader;
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup};
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, IndexPath, Selectable as _, Sizable as _, h_flex, v_flex};

use crate::models::catalog::Load;
use crate::state::AppState;
use crate::strings as s;

type Choices = Vec<SharedString>;

pub const LATEST_RELEASE: &str = "latest-release";
pub const LATEST_SNAPSHOT: &str = "latest-snapshot";

pub struct VersionFields {
    /// Version id or alias.
    pub version: String,
    pub loader: Option<ModLoader>,
    /// `None`: the newest stable version.
    pub loader_version: Option<String>,
    show_all: bool,
    /// The loader comes from a template and cannot be changed here.
    template_loader: bool,
    version_select: Entity<SelectState<Choices>>,
    loader_version_select: Entity<SelectState<Choices>>,
}

impl VersionFields {
    pub fn new(
        version: String,
        loader: Option<ModLoader>,
        loader_version: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let version_select =
            cx.new(|cx| SelectState::new(Choices::new(), None, window, cx).searchable(true));
        let loader_version_select = cx.new(|cx| SelectState::new(Choices::new(), None, window, cx));
        cx.subscribe_in(
            &version_select,
            window,
            |this, _, e: &SelectEvent<Choices>, window, cx| {
                let SelectEvent::Confirm(Some(v)) = e else {
                    return;
                };
                if this.version != v.as_ref() {
                    this.version = v.to_string();
                    // A pinned NeoForge build is made for one Minecraft version.
                    if this.loader == Some(ModLoader::NeoForge) {
                        this.loader_version = None;
                    }
                    this.sync(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &loader_version_select,
            window,
            |this, _, e: &SelectEvent<Choices>, _, cx| {
                let SelectEvent::Confirm(Some(v)) = e else {
                    return;
                };
                this.loader_version = (v.as_ref() != s::LATEST_STABLE).then(|| v.to_string());
                cx.notify();
            },
        )
        .detach();
        let catalog = AppState::catalog(cx);
        cx.observe_in(&catalog, window, |this, _, window, cx| {
            this.sync(window, cx)
        })
        .detach();
        let show_all = !matches!(version.as_str(), LATEST_RELEASE | LATEST_SNAPSHOT)
            && version.contains(|c: char| c.is_ascii_alphabetic());
        let mut this = Self {
            version,
            loader,
            loader_version,
            show_all,
            template_loader: false,
            version_select,
            loader_version_select,
        };
        catalog.update(cx, |c, cx| c.ensure_versions(cx));
        this.sync(window, cx);
        this
    }

    /// The chosen values, to tell a real change from a redraw.
    pub fn values(&self) -> (String, Option<ModLoader>, Option<String>) {
        (
            self.version.clone(),
            self.loader,
            self.loader_version.clone(),
        )
    }

    /// Put the catalog's lists into the pickers and select the values.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let catalog = AppState::catalog(cx);
        if let Some(loader) = self.loader {
            let mc = self.version.clone();
            catalog.update(cx, |c, cx| c.ensure_loader_versions(loader, &mc, cx));
        }
        let c = catalog.read(cx);
        let mut versions: Choices = vec![LATEST_RELEASE.into(), LATEST_SNAPSHOT.into()];
        if let Some(Load::Ready(list)) = c.versions() {
            versions.extend(
                list.filtered(self.show_all)
                    .map(|v| SharedString::from(v.id.clone())),
            );
        }
        if !versions.iter().any(|v| v.as_ref() == self.version) {
            versions.push(self.version.clone().into());
        }
        let mut loaders: Choices = vec![s::LATEST_STABLE.into()];
        if let Some(loader) = self.loader
            && let Some(Load::Ready(list)) = c.loader_versions(loader, c.resolve(&self.version))
        {
            loaders.extend(
                list.iter()
                    .filter(|l| l.stable || self.show_all)
                    .map(|l| SharedString::from(l.version.clone())),
            );
        }
        if let Some(v) = &self.loader_version
            && !loaders.iter().any(|l| l.as_ref() == v)
        {
            loaders.push(v.clone().into());
        }
        let selected_version = versions.iter().position(|v| v.as_ref() == self.version);
        let selected_loader = match &self.loader_version {
            None => Some(0),
            Some(v) => loaders.iter().position(|l| l.as_ref() == v),
        };
        self.version_select.update(cx, |s, cx| {
            s.set_items(versions, window, cx);
            s.set_selected_index(selected_version.map(IndexPath::new), window, cx);
        });
        self.loader_version_select.update(cx, |s, cx| {
            s.set_items(loaders, window, cx);
            s.set_selected_index(selected_loader.map(IndexPath::new), window, cx);
        });
        cx.notify();
    }

    fn set_loader(
        &mut self,
        loader: Option<ModLoader>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loader != loader {
            self.loader = loader;
            self.loader_version = None;
            self.sync(window, cx);
        }
    }

    /// Use `loader` from a template (newest stable version, not
    /// changeable here), or with `None` let the loader be chosen again.
    pub fn set_template_loader(
        &mut self,
        loader: Option<Option<ModLoader>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.template_loader = loader.is_some();
        if let Some(loader) = loader {
            self.loader = loader;
            self.loader_version = None;
        }
        self.sync(window, cx);
    }

    /// A note about the lists (offline, failed), if any.
    fn status(&self, cx: &App) -> Option<(String, bool)> {
        let c = AppState::get(cx).catalog.read(cx);
        match c.versions() {
            Some(Load::Loading) | None => return Some((s::LOADING_VERSIONS.into(), false)),
            Some(Load::Failed(e)) => return Some((s::versions_failed(e), true)),
            Some(Load::Ready(list)) if list.from_cache => {
                return Some((s::VERSIONS_FROM_CACHE.into(), false));
            }
            _ => {}
        }
        let loader = self.loader?;
        match c.loader_versions(loader, c.resolve(&self.version)) {
            Some(Load::Failed(e)) => Some((s::loader_versions_failed(e), true)),
            Some(Load::Ready(list)) if list.is_empty() => {
                Some((s::no_loader_versions(&loader.to_string()), true))
            }
            _ => None,
        }
    }
}

impl Render for VersionFields {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let loaders = [
            (None, s::VANILLA),
            (Some(ModLoader::Fabric), "Fabric"),
            (Some(ModLoader::NeoForge), "NeoForge"),
        ];
        let current = loaders
            .iter()
            .position(|(l, _)| *l == self.loader)
            .unwrap_or(0);
        let status = self.status(cx);
        v_flex()
            .gap_3()
            .child(label_row(
                s::MINECRAFT_VERSION,
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .w(px(220.))
                            .child(Select::new(&self.version_select).small()),
                    )
                    .child(
                        Switch::new("show-all-versions")
                            .small()
                            .checked(self.show_all)
                            .label(s::SHOW_ALL_VERSIONS)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.show_all = *checked;
                                this.sync(window, cx);
                            })),
                    ),
            ))
            .when(self.template_loader, |d| {
                d.child(label_row(
                    s::MOD_LOADER,
                    div().text_sm().child(s::loader_from_template(
                        self.loader.map_or(s::VANILLA, |l| l.name()),
                    )),
                ))
            })
            .when(!self.template_loader, |d| {
                d.child(label_row(
                    s::MOD_LOADER,
                    ButtonGroup::new("loader")
                        .outline()
                        .small()
                        .children(loaders.iter().enumerate().map(|(i, (_, label))| {
                            Button::new(("loader", i))
                                .label(*label)
                                .selected(i == current)
                        }))
                        .on_click(cx.listener(move |this, selected: &Vec<usize>, window, cx| {
                            if let Some(i) = selected.first() {
                                let loader =
                                    [None, Some(ModLoader::Fabric), Some(ModLoader::NeoForge)][*i];
                                this.set_loader(loader, window, cx);
                            }
                        })),
                ))
            })
            .when(self.loader.is_some() && !self.template_loader, |d| {
                d.child(label_row(
                    s::LOADER_VERSION,
                    div()
                        .w(px(220.))
                        .child(Select::new(&self.loader_version_select).small()),
                ))
            })
            .when_some(status, |d, (text, bad)| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(if bad {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        })
                        .child(text),
                )
            })
    }
}

/// A label on the left, a control on the right.
/// For a control of several lines: the label is beside the first one.
pub fn tall_label_row(text: &'static str, control: impl IntoElement) -> impl IntoElement {
    let label = div().w(px(130.)).flex_shrink_0().pt_1().text_sm();
    h_flex()
        .items_start()
        .gap_3()
        .child(label.child(text))
        .child(div().flex_1().min_w_0().child(control))
}

pub fn label_row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    h_flex()
        .gap_3()
        .child(div().w(px(130.)).flex_shrink_0().text_sm().child(label))
        .child(control)
}
