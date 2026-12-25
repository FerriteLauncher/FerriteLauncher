//! What a mod, modpack, resource pack or shader is about, beside the
//! results of a search: its description, links, license and pictures.
//!
//! In a window that is too narrow for both, the details show in place of
//! the results, once a result is clicked.
//!
//! The author of a project writes its description, so nothing in it runs,
//! its links open only in the browser and only when clicked, and pictures
//! come from the source's own servers unless the user asks for the others.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ferrite_app::Problem;
use ferrite_launcher::details::{Description, LinkKind, ProjectDetails, reference_label};
use ferrite_launcher::{ModSource, Project};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, ImageCacheError, ImageSource,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Window, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::problem::problem_panel;
use crate::background;
use crate::icons::IconRequest;
use crate::models::pictures::{Picture, PicturesModel};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, project_icon};

/// Width of a dialog whose results have no details beside them.
pub const NARROW: Pixels = px(680.);
/// Width of the details, and the space between them and the results.
const WIDTH: Pixels = px(380.);
const GAP: Pixels = px(16.);
/// Narrowest window with the details beside the results.
const BESIDE: Pixels = px(1000.);
const GALLERY_HEIGHT: Pixels = px(200.);

/// Whether the details have room beside the results.
pub fn is_beside(window: &Window) -> bool {
    window.viewport_size().width >= BESIDE
}

/// Width for a dialog that searches.
pub fn dialog_width(window: &Window) -> Pixels {
    match is_beside(window) {
        true => NARROW + GAP + WIDTH,
        false => NARROW,
    }
}

/// Height for a list of results, so that what is under them stays in view in
/// a low window.
pub fn list_height(window: &Window) -> Pixels {
    let room = window.viewport_size().height - px(260.);
    room.clamp(
        px(160.),
        if is_beside(window) {
            px(520.)
        } else {
            px(340.)
        },
    )
}

type Key = (ModSource, String);

fn key(project: &Project) -> Key {
    (project.source, project.id.clone())
}

enum Look {
    Loading,
    Ready(Arc<Known>),
    Failed(Problem),
}

struct Known {
    details: ProjectDetails,
    /// What its Markdown defines (see [`Description::references`]).
    references: HashMap<String, String>,
    is_too_deep: bool,
}

impl Known {
    /// Where a link in the description leads, if that is a web page.
    fn link_target(&self, url: &str, title: Option<&str>) -> Option<String> {
        // gpui-component 1.0.0 forgets what a `[text][label]` refers to and
        // gives the label as the title.
        let label = title.filter(|_| url.is_empty()).map(reference_label);
        let url = match &label {
            Some(label) => self.references.get(label)?,
            None => url,
        };
        self.details.link_target(url)
    }
}

/// The details of one project at a time. Those looked at before are kept.
pub struct DetailsPanel {
    shown: Option<Project>,
    /// The last search found nothing.
    is_empty: bool,
    /// The user clicked it: only then it takes the place of the results.
    is_asked: bool,
    known: HashMap<Key, Look>,
    pictures: Entity<PicturesModel>,
    /// Which picture of the gallery shows.
    picture: usize,
    /// Projects whose pictures from other sites the user wants to see.
    with_others: HashSet<Key>,
    scroll: ScrollHandle,
}

impl DetailsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let client = AppState::services(cx).client().clone();
        let pictures = cx.new(|cx| PicturesModel::new(client, cx));
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        Self {
            shown: None,
            is_empty: false,
            is_asked: false,
            known: HashMap::new(),
            pictures,
            picture: 0,
            with_others: HashSet::new(),
            scroll: ScrollHandle::new(),
        }
    }

    /// The user wants to read about `project`.
    pub fn open(&mut self, project: &Project, cx: &mut Context<Self>) {
        if !self.is_asked {
            self.is_asked = true;
            self.scroll = ScrollHandle::new();
        }
        self.show(project, cx);
    }

    /// Back to the results, where they and the details have no room side by
    /// side.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_asked = false;
        cx.notify();
    }

    /// Go back to the top. The step before or after a list of results lays
    /// the text out anew, which would leave it at some other place.
    pub fn scroll_to_top(&mut self, cx: &mut Context<Self>) {
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    pub fn shown(&self) -> Option<&Project> {
        self.shown.as_ref()
    }

    pub fn is_shown(&self, project: &Project) -> bool {
        let is = |s: &Project| s.source == project.source && s.id == project.id;
        self.shown.as_ref().is_some_and(is)
    }

    /// Whether the details take the place of the results in this window.
    pub fn covers_results(&self, window: &Window) -> bool {
        self.is_asked && self.shown.is_some() && !is_beside(window)
    }

    /// A search ended with `results`: go on with what shows if it is among
    /// them, and otherwise with the first, so that the panel is never about
    /// something that is not in the list.
    pub fn follow(&mut self, results: &[Project], window: &Window, cx: &mut Context<Self>) {
        self.is_empty = results.is_empty();
        if results.iter().any(|p| self.is_shown(p)) {
            return;
        }
        match results.first() {
            Some(first) if is_beside(window) => {
                self.is_asked = false;
                self.show(first, cx);
            }
            _ if self.shown.is_some() => {
                self.shown = None;
                self.is_asked = false;
                cx.notify();
            }
            _ => {}
        }
    }

    /// Show `project` where there is room for it.
    pub fn show(&mut self, project: &Project, cx: &mut Context<Self>) {
        if !self.is_shown(project) {
            self.shown = Some(project.clone());
            self.picture = 0;
            self.scroll = ScrollHandle::new();
            self.pictures.update(cx, |p, cx| p.make_room(cx));
            if !self.known.contains_key(&key(project)) {
                self.load(key(project), cx);
            }
        }
        cx.notify();
    }

    fn load(&mut self, key: Key, cx: &mut Context<Self>) {
        let (services, (source, id)) = (AppState::services(cx), key.clone());
        let work = background::run(move || services.launcher().project_details(source, &id));
        self.known.insert(key.clone(), Look::Loading);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let look = match work.await {
                Ok(Ok(details)) => Look::Ready(Arc::new(Known {
                    references: details.description.references(),
                    is_too_deep: details.description.is_too_deep(),
                    details,
                })),
                Ok(Err(e)) => Look::Failed(Problem::from_error(&e)),
                Err(e) => Look::Failed(Problem::new(e)),
            };
            this.update(cx, |this, cx| {
                this.known.insert(key, look);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_header(&self, project: &Project, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = IconRequest::from_url(project.icon_url.as_deref());
        let icon = project_icon(icon.as_ref(), &project.title, px(48.), cx);
        let mut meta = vec![s::downloads(project.downloads)];
        if let Some(author) = &project.author {
            meta.insert(0, s::by_author(author));
        }
        v_flex()
            .gap_2()
            .child(
                h_flex().gap_3().child(icon).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_semibold().child(project.title.clone()))
                        .child(help(meta.join(" · "), cx)),
                ),
            )
            .when(!project.summary.trim().is_empty(), |d| {
                d.child(div().text_sm().child(project.summary.clone()))
            })
    }

    /// The project's page at its source, which is known without asking, and
    /// where else its author is.
    fn render_links(
        &self,
        project: &Project,
        details: Option<&ProjectDetails>,
    ) -> impl IntoElement {
        let page = project.page_url.clone().map(|url| {
            let label = s::page_at(project.source.name());
            link_button("page", IconName::ExternalLink, label, url).outline()
        });
        let links = details.map(|d| d.links.as_slice()).unwrap_or_default();
        let links = links.iter().enumerate().map(|(i, link)| {
            let (icon, label) = match &link.kind {
                LinkKind::Source => (IconName::CodeXml, s::LINK_SOURCE.to_owned()),
                LinkKind::Issues => (IconName::Bug, s::LINK_ISSUES.to_owned()),
                LinkKind::Wiki => (IconName::BookOpen, s::LINK_WIKI.to_owned()),
                LinkKind::Discord => (IconName::MessageCircle, s::LINK_DISCORD.to_owned()),
                LinkKind::Donate(at) => (IconName::Heart, s::donate_at(at)),
            };
            link_button(("link", i), icon, label, link.url.clone()).ghost()
        });
        h_flex().flex_wrap().gap_1().children(page).children(links)
    }

    fn render_facts(&self, details: &ProjectDetails, cx: &App) -> impl IntoElement {
        let day = |time: &Option<String>| {
            let time = time.as_deref()?;
            Some(time.get(..10).unwrap_or(time).to_owned())
        };
        let list = |of: Vec<String>| (!of.is_empty()).then(|| of.join(", "));
        // What every resource pack says tells nothing.
        let loaders = details.loaders.iter().filter(|l| *l != "minecraft");
        let categories = details.categories.iter();
        let facts = [
            (s::FACT_UPDATED, day(&details.updated)),
            (s::FACT_PUBLISHED, day(&details.published)),
            (
                s::FACT_WORKS_WITH,
                list(loaders.map(|l| s::loader_name(l)).collect()),
            ),
            (s::FACT_MINECRAFT, versions(&details.game_versions)),
            (
                s::FACT_CATEGORIES,
                list(
                    categories
                        .map(|c| s::capitalized(&c.replace('-', " ")))
                        .collect(),
                ),
            ),
        ];
        let row = |label: &'static str, value: AnyElement| {
            h_flex()
                .items_start()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .w(px(76.))
                        .flex_none()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let license = details.license.as_ref().map(|license| {
            let name = SharedString::from(license.name.clone());
            let value = match license.url.clone() {
                Some(url) => link_text("license", name, url, cx),
                None => name.into_any_element(),
            };
            row(s::FACT_LICENSE, value)
        });
        let facts = facts.into_iter().filter_map(|(label, value)| {
            Some(row(label, SharedString::from(value?).into_any_element()))
        });
        v_flex().gap_1().children(facts).children(license)
    }

    /// One picture of the gallery, with the way to the others.
    fn render_gallery(&self, details: &ProjectDetails, cx: &mut Context<Self>) -> AnyElement {
        let total = details.pictures.len();
        let at = self.picture.min(total - 1);
        let picture = &details.pictures[at];
        let loaded = self.pictures.update(cx, |p, _| p.get(&picture.url));
        let theme = cx.theme();
        let placeholder = |text: &'static str| help(text, cx).into_any_element();
        let inside = match loaded {
            Picture::Ready(image) => img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Picture::Loading => placeholder(s::LOADING),
            Picture::Failed => placeholder(s::PICTURE_FAILED),
        };
        let (url, shown_url) = (picture.url.clone(), picture.url.clone());
        let step = |id, icon, tip, to: usize, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .ghost()
                .icon(Icon::new(icon))
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.picture = to;
                    cx.notify();
                }))
        };
        let frame = div()
            .id("gallery")
            .h(GALLERY_HEIGHT)
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius)
            .overflow_hidden()
            .bg(theme.muted)
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(shown_url.clone()).build(window, cx))
            .on_click(move |_, _, cx| cx.open_url(&url))
            .child(inside);
        let title = s::picture_of(at + 1, total, picture.title.as_deref());
        let title = div().flex_1().min_w_0().truncate().child(help(title, cx));
        let (back, on) = ((at + total - 1) % total, (at + 1) % total);
        v_flex()
            .gap_1()
            .child(frame)
            .when(total > 1 || picture.title.is_some(), |d| {
                d.child(h_flex().gap_1().child(title).when(total > 1, |d| {
                    let left = IconName::ChevronLeft;
                    let right = IconName::ChevronRight;
                    d.child(step("picture-back", left, s::PREVIOUS_PICTURE, back, cx))
                        .child(step("picture-on", right, s::NEXT_PICTURE, on, cx))
                }))
            })
            .into_any_element()
    }

    fn render_description(
        &self,
        key: &Key,
        known: &Arc<Known>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let details = &known.details;
        if details.description.is_empty() {
            return help(s::NO_DESCRIPTION, cx).into_any_element();
        }
        if known.is_too_deep {
            return help(s::UNREADABLE_DESCRIPTION, cx).into_any_element();
        }
        let id = SharedString::from(format!("description-{}-{}", key.0.key(), key.1));
        let text = SharedString::from(details.description.text().to_owned());
        let view = match details.description {
            Description::Markdown(_) => TextView::markdown(id.clone(), text),
            Description::Html(_) => TextView::html(id.clone(), text),
        };
        let others = self.with_others.contains(key);
        let has_left_out = !others && self.pictures.read(cx).has_left_out(&id);
        let (of, pictures) = (known.clone(), self.pictures.downgrade());
        let view = view
            .text_sm()
            .style(
                TextViewStyle::default().heading_font_size(|level, base| match level {
                    1 => base * 1.3,
                    2 => base * 1.15,
                    _ => base,
                }),
            )
            .selectable(true)
            .image_source(move |uri| {
                let (url, id, pictures) = (uri.to_string(), id.clone(), pictures.clone());
                let is_other = !of.details.is_own_picture(&url);
                let is_https = url.starts_with("https://");
                ImageSource::from(move |_: &mut Window, cx: &mut App| {
                    let picture = pictures.update(cx, |p, cx| {
                        if is_other && !(others && is_https) {
                            if is_https {
                                p.leave_out(&id, cx);
                            }
                            return Picture::Failed;
                        }
                        p.get(&url)
                    });
                    match picture {
                        Ok(Picture::Ready(image)) => Some(Ok(image)),
                        Ok(Picture::Loading) => None,
                        Ok(Picture::Failed) | Err(_) => {
                            Some(Err(ImageCacheError::Asset("not loaded".into())))
                        }
                    }
                })
            })
            .link({
                let of = known.clone();
                move |link, _| {
                    let to = of.link_target(&link.url, link.title.as_deref())?;
                    Some(link.clone().url(to))
                }
            })
            .link_tooltip(|url, window, cx| Tooltip::new(url.clone()).build(window, cx));
        let key = key.clone();
        v_flex()
            .gap_2()
            .when(has_left_out, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(help(s::PICTURES_LEFT_OUT, cx)),
                        )
                        .child(
                            Button::new("load-pictures")
                                .xsmall()
                                .outline()
                                .label(s::LOAD_PICTURES)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_others.insert(key.clone());
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(view)
            .into_any_element()
    }
}

/// The releases among `versions` (snapshots have other names), or all of
/// them when there is none.
fn versions(all: &[String]) -> Option<String> {
    let is_release = |v: &&str| v.split('.').all(|n| n.parse::<u32>().is_ok());
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let releases: Vec<&str> = all.iter().copied().filter(is_release).collect();
    let shown = if releases.is_empty() { all } else { releases };
    (!shown.is_empty()).then(|| s::versions_list(&shown))
}

fn link_button(
    id: impl Into<gpui::ElementId>,
    icon: IconName,
    label: String,
    url: String,
) -> Button {
    Button::new(id)
        .xsmall()
        .icon(Icon::new(icon))
        .label(label)
        .tooltip(url.clone())
        .on_click(move |_, _, cx| cx.open_url(&url))
}

fn link_text(id: &'static str, text: SharedString, url: String, cx: &App) -> AnyElement {
    let shown = url.clone();
    div()
        .id(id)
        .cursor_pointer()
        .text_color(cx.theme().link)
        .hover(|d| d.underline())
        .tooltip(move |window, cx| Tooltip::new(shown.clone()).build(window, cx))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(text)
        .into_any_element()
}

impl Render for DetailsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(project) = self.shown.clone() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .when(!self.is_empty, |d| d.child(help(s::DETAILS_HINT, cx)))
                .into_any_element();
        };
        let key = key(&project);
        let mut body = v_flex()
            .gap_3()
            .pr_3()
            .child(self.render_header(&project, cx));
        body = match self.known.get(&key) {
            None | Some(Look::Loading) => body
                .child(self.render_links(&project, None))
                .child(help(s::LOADING_DETAILS, cx)),
            Some(Look::Failed(problem)) => {
                let again = key.clone();
                let panel = problem_panel("details", problem, None, cx);
                body.child(self.render_links(&project, None))
                    .child(panel)
                    .child(
                        h_flex().child(
                            Button::new("details-again")
                                .small()
                                .outline()
                                .icon(Icon::new(IconName::RefreshCw))
                                .label(s::TRY_AGAIN)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.load(again.clone(), cx);
                                })),
                        ),
                    )
            }
            Some(Look::Ready(known)) => {
                let known = known.clone();
                let details = &known.details;
                body.child(self.render_links(&project, Some(details)))
                    .child(self.render_facts(details, cx))
                    .when(!details.pictures.is_empty(), |d| {
                        d.child(self.render_gallery(details, cx))
                    })
                    .child(self.render_description(&key, &known, cx))
            }
        };
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("details")
                    .size_full()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(body),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}

/// `results` with the details beside them, or in their place when the window
/// is too narrow for both and a result was clicked. `action` is what the
/// result has as its button, and `there` the version of it that is installed.
pub fn with_details(
    results: AnyElement,
    details: &Entity<DetailsPanel>,
    action: Option<AnyElement>,
    there: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    if details.read(cx).covers_results(window) {
        let back = details.clone();
        return v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("details-back")
                            .small()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronLeft))
                            .label(s::BACK_TO_LIST)
                            .on_click(move |_, _, cx| back.update(cx, |d, cx| d.close(cx))),
                    )
                    .children(there.or(action)),
            )
            .child(
                div()
                    .h(list_height(window) + px(40.))
                    .child(details.clone()),
            )
            .into_any_element();
    }
    beside_with(results, Some(details), there, window, cx)
}

/// `left` with the details beside it where there is room.
pub fn beside(
    left: AnyElement,
    details: Option<&Entity<DetailsPanel>>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    beside_with(left, details, None, window, cx)
}

fn beside_with(
    left: AnyElement,
    details: Option<&Entity<DetailsPanel>>,
    below: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let Some(details) = details.filter(|_| is_beside(window)) else {
        return left;
    };
    h_flex()
        .items_stretch()
        .gap(GAP)
        .min_h(list_height(window))
        .child(div().flex_1().min_w_0().child(left))
        .child(
            div()
                .w(WIDTH)
                .flex_none()
                .relative()
                .border_l_1()
                .border_color(cx.theme().border)
                // As high as the results, however long the text is.
                .child(
                    v_flex()
                        .absolute()
                        .inset_0()
                        .pl_4()
                        .gap_2()
                        .child(div().flex_1().min_h_0().child(details.clone()))
                        // The rest stays in place when it comes and goes.
                        .children(below),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use gpui::{TestAppContext, VisualTestContext, size};
    use serde_json::json;

    use super::super::pack_picker::{PackPicker, Picked};
    use super::*;
    use crate::state::testing::{MODRINTH, wait_for, window_with_net};

    fn project(id: &str) -> Project {
        Project {
            source: ModSource::Modrinth,
            id: id.into(),
            slug: Some(id.into()),
            title: format!("Project {id}"),
            summary: "Short.".into(),
            author: Some("dev".into()),
            downloads: 5,
            page_url: Some(format!("https://modrinth.com/mod/{id}")),
            icon_url: None,
            server: None,
        }
    }

    fn url(id: &str) -> String {
        format!("{MODRINTH}/project/{id}")
    }

    fn answer(t: &MemoryTransport, id: &str, body: &str) {
        let details = json!({"id": id, "body": body});
        t.route(&url(id), 200, details.to_string());
    }

    /// A panel in a window of its own, with what the projects `a` and `b`
    /// say.
    fn panel(
        cx: &mut TestAppContext,
    ) -> (
        Arc<MemoryTransport>,
        tempfile::TempDir,
        Entity<DetailsPanel>,
        VisualTestContext,
    ) {
        let t = Arc::new(MemoryTransport::new());
        answer(&t, "a", "About a");
        answer(&t, "b", "About b");
        let client = Client::new(t.clone());
        let (dir, view, cx) =
            window_with_net(&[], client, cx, |_, cx: &mut Context<DetailsPanel>| {
                DetailsPanel::new(cx)
            });
        (t, dir, view, cx)
    }

    fn wait_for_look(view: &Entity<DetailsPanel>, cx: &mut VisualTestContext) {
        wait_for(cx, |cx| {
            let panel = view.read(cx);
            let shown = panel.shown.as_ref().map(key);
            let look = shown.and_then(|k| panel.known.get(&k));
            matches!(look, Some(Look::Ready(_) | Look::Failed(_)))
        });
    }

    #[gpui::test]
    fn what_was_looked_at_is_kept(cx: &mut TestAppContext) {
        let (t, _dir, view, mut cx) = panel(cx);
        let cx = &mut cx;
        for id in ["a", "b", "a"] {
            view.update(cx, |v, cx| v.open(&project(id), cx));
            wait_for_look(&view, cx);
            assert!(view.read_with(cx, |v, _| v.is_shown(&project(id))));
        }
        assert_eq!(t.requests().len(), 2);
    }

    #[gpui::test]
    fn a_failed_look_up_can_be_tried_again(cx: &mut TestAppContext) {
        let (t, _dir, view, mut cx) = panel(cx);
        let cx = &mut cx;
        t.route(&url("c"), 500, "{}");
        view.update(cx, |v, cx| v.open(&project("c"), cx));
        wait_for_look(&view, cx);
        let key = key(&project("c"));
        view.update(cx, |v, cx| {
            assert!(matches!(v.known[&key], Look::Failed(_)));
            answer(&t, "c", "Now it works");
            v.load(key.clone(), cx);
        });
        wait_for_look(&view, cx);
        view.read_with(cx, |v, _| assert!(matches!(v.known[&key], Look::Ready(_))));
    }

    #[gpui::test]
    fn a_hostile_description_is_no_crash(cx: &mut TestAppContext) {
        let (t, _dir, view, mut cx) = panel(cx);
        let cx = &mut cx;
        for (i, open) in ["<ul><li>", "- ", "> ", "<svg><tr>", "*a _b "]
            .iter()
            .enumerate()
        {
            let id = format!("deep{i}");
            answer(&t, &id, &open.repeat(10_000));
            view.update(cx, |v, cx| v.open(&project(&id), cx));
            wait_for_look(&view, cx);
        }
    }

    #[test]
    fn links_lead_only_to_web_pages() {
        let text = "[a][Wiki], [b](x)\n\n[wiki]: https://a.example/wiki\n[bad]: file:///x\n";
        let description = Description::Markdown(text.into());
        let known = Known {
            references: description.references(),
            is_too_deep: false,
            details: ProjectDetails {
                source: ModSource::Modrinth,
                id: "a".into(),
                description,
                links: Vec::new(),
                license: None,
                published: None,
                updated: None,
                categories: Vec::new(),
                loaders: Vec::new(),
                game_versions: Vec::new(),
                pictures: Vec::new(),
            },
        };
        let to = |url, title| known.link_target(url, title);
        let wiki = Some("https://a.example/wiki".to_owned());
        assert_eq!(to("", Some("Wiki")), wiki);
        assert_eq!(to("https://a.example/wiki", Some("Any title")), wiki);
        assert_eq!(
            to("/mod/b", None).as_deref(),
            Some("https://modrinth.com/mod/b")
        );
        for (url, title) in [
            ("", None),
            ("", Some("bad")),
            ("", Some("none")),
            ("x", None),
        ] {
            assert_eq!(to(url, title), None, "{url:?} {title:?}");
        }
    }

    #[test]
    fn releases_come_before_snapshots() {
        let all = |of: &[&str]| of.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
        assert_eq!(versions(&[]), None);
        assert_eq!(versions(&all(&["26w10a"])).as_deref(), Some("26w10a"));
        let many = all(&[
            "26.2", "26.2-rc1", "26.1", "1.21.1", "1.21", "1.20", "1.19", "1.18",
        ]);
        assert_eq!(
            versions(&many).as_deref(),
            Some("26.2, 26.1, 1.21.1, 1.21, 1.20 and 2 older")
        );
    }

    /// The modpack search with the packs `a` and `b`.
    fn picker(
        cx: &mut TestAppContext,
    ) -> (
        Arc<MemoryTransport>,
        tempfile::TempDir,
        Entity<PackPicker>,
        VisualTestContext,
    ) {
        let t = Arc::new(MemoryTransport::new());
        let hit = |id: &str| json!({"project_id": id, "slug": id, "title": id});
        t.route(
            &format!(
                "{MODRINTH}/search?query=&facets=%5B%5B%22project_type%3Amodpack%22%5D%5D\
                 &index=relevance&limit=20&offset=0"
            ),
            200,
            json!({"hits": [hit("a"), hit("b")], "total_hits": 2}).to_string(),
        );
        answer(&t, "a", "About a");
        answer(&t, "b", "About b");
        let client = Client::new(t.clone());
        let (dir, view, cx) = window_with_net(&[], client, cx, |window, cx| {
            PackPicker::new(None, None, true, Vec::new(), window, cx)
        });
        (t, dir, view, cx)
    }

    fn click(on: &'static str, from_right: Pixels, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let row = cx.debug_bounds(on).expect("the result shows");
        let at = gpui::point(row.right() - from_right, row.center().y);
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_details_are_beside_the_results(cx: &mut TestAppContext) {
        let (t, _dir, view, mut cx) = picker(cx);
        let cx = &mut cx;
        cx.simulate_resize(size(px(1100.), px(720.)));
        let details = view.read_with(cx, |v, _| v.details().cloned().unwrap());
        wait_for(cx, |cx| details.read(cx).is_shown(&project("a")));
        wait_for_look(&details, cx);
        click("result-b", px(200.), cx);
        wait_for_look(&details, cx);
        cx.update(|window, cx| {
            let details = details.read(cx);
            assert!(details.is_shown(&project("b")));
            assert!(!details.covers_results(window));
        });
        assert_eq!(t.requests().len(), 3, "the search and two look-ups");
    }

    #[gpui::test]
    fn in_a_narrow_window_a_click_shows_the_details(cx: &mut TestAppContext) {
        let (t, _dir, view, mut cx) = picker(cx);
        let cx = &mut cx;
        cx.simulate_resize(size(px(820.), px(560.)));
        let picked = Rc::new(Cell::new(0));
        cx.update(|_, cx| {
            let picked = picked.clone();
            cx.subscribe(&view, move |_, _: &Picked, _| picked.set(picked.get() + 1))
                .detach();
        });
        let details = view.read_with(cx, |v, _| v.details().cloned().unwrap());
        wait_for(cx, |cx| view.read(cx).has_results());
        assert_eq!(t.requests().len(), 1, "looked up before it was asked for");

        // Its button takes the pack without going to the details.
        let covers = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| details.read(cx).covers_results(window))
        };
        click("result-b", px(30.), cx);
        assert_eq!(picked.get(), 1);
        assert!(!covers(cx));

        click("result-a", px(200.), cx);
        wait_for_look(&details, cx);
        assert!(covers(cx));
        assert!(cx.debug_bounds("result-a").is_none());
        assert_eq!(picked.get(), 1);
        details.update(cx, |d, cx| d.close(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("result-a").is_some());
    }
}
