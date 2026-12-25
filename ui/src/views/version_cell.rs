//! The version of something that is installed, with the newer one that is
//! out below it. A click on the newer one puts it in place: it shows how far
//! that is, and then slides up to where the old version was.
//!
//! gpui draws no frames for these animations where nothing moves, and none
//! at all when it is told to reduce motion.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, Div, ElementId, Hsla, IntoElement,
    ParentElement as _, Pixels, SharedString, SpringAnimation, SpringConfig, Styled as _, Window,
    div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::models::updates::{Changed, Entry, Item, OnItsWay};
use crate::strings as s;

/// How high the installed version and the newer one are, and the whole.
const LINE: f32 = 18.;
const PILL: f32 = 20.;
const HEIGHT: f32 = LINE + 1. + PILL;
/// How much further to the right the text of the newer one begins.
const INDENT: f32 = 14.;

/// The new version slides into place and shows a check for a while. Then it
/// looks like the others.
const SLIDE: Duration = Duration::from_millis(320);
const CHECK: Duration = Duration::from_millis(800);
const SETTLE: Duration = Duration::from_millis(250);
/// How often the arrow rises while a version is put in place.
const RISE: Duration = Duration::from_millis(900);
/// How what is done follows the numbers of a download, without overshooting.
const FILL: SpringConfig = SpringConfig::new(170., 26., 1.);

pub type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The newer version of a mod or modpack.
#[derive(Clone)]
pub struct Newer {
    pub version: String,
    /// It is for the Minecraft version and loader that are there.
    pub fits: bool,
    pub downloadable: bool,
}

pub struct VersionCell {
    /// No two cells of a view have the same.
    id: String,
    installed: String,
    newer: Option<Newer>,
    /// Leads to the other versions.
    choose: Option<OnClick>,
    /// Puts the newer one in place. `None` while nothing can be changed.
    update: Option<OnClick>,
    on_its_way: Option<OnItsWay>,
    changed: Option<Changed>,
}

impl VersionCell {
    /// `id` is the one of what has the version `installed`.
    pub fn new(id: impl Into<String>, installed: impl Into<String>, newer: Option<Newer>) -> Self {
        Self {
            id: id.into(),
            installed: installed.into(),
            newer,
            choose: None,
            update: None,
            on_its_way: None,
            changed: None,
        }
    }

    pub fn choose(mut self, open: OnClick) -> Self {
        self.choose = Some(open);
        self
    }

    pub fn update(mut self, start: Option<OnClick>) -> Self {
        self.update = start;
        self
    }

    /// Show what happens to `item`.
    pub fn follow(mut self, item: &Item, entry: Option<&Entry>, cx: &App) -> Self {
        self.on_its_way = entry.and_then(|e| e.on_its_way(item, cx));
        self.changed = entry.and_then(|e| e.just_changed(item)).cloned();
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let line = Line {
            id: self.id.clone(),
            tip: match &self.newer {
                Some(newer) => s::newer_is_out(&newer.version).into(),
                None => s::CHANGE_VERSION.into(),
            },
            version: self.installed.into(),
            choose: self.choose,
            muted: theme.muted_foreground,
            green: theme.success,
        };
        let part = self.on_its_way.as_ref().map(|w| w.part);
        // It can be on its way to another one than the newest.
        let to = self.on_its_way.and_then(|w| w.to);
        let newer = match (to, self.newer) {
            (Some(version), newer) => Some(Newer {
                fits: newer.is_none_or(|n| n.fits || n.version != version),
                downloadable: true,
                version,
            }),
            (None, newer) => newer,
        };
        let pill = newer.map(|n| Pill::new(&self.id, &n, self.update, part, cx));

        let Some(changed) = self.changed.filter(|_| part.is_none()) else {
            return column(line.render(1., 1.), pill.map(|p| p.render())).into_any_element();
        };
        // Where the line rests, where the one before it did, and how far
        // from there the new version was.
        let at = |two: bool| if two { 0. } else { (HEIGHT - LINE) / 2. };
        let (rest, before) = (at(pill.is_some()), at(changed.from_below));
        let way = LINE + 1. - rest;
        let (old, muted) = (SharedString::from(changed.from), theme.muted_foreground);
        let slide = Animation::new(SLIDE).with_easing(slowing);
        let steps = vec![slide, Animation::new(CHECK), Animation::new(SETTLE)];
        let id = SharedString::from(format!("changed-{}-{}", self.id, changed.nth));
        let moving = move |d: Div, step: usize, t: f32| {
            let (slid, settled) = match step {
                0 => (t, 0.),
                1 => (1., 0.),
                _ => (1., t),
            };
            let left = 1. - slid;
            let new = div()
                .relative()
                .max_w_full()
                .top(px(way * left))
                .left(px(INDENT * left))
                .child(line.render(slid, settled));
            let pill = pill.as_ref().map(|p| div().opacity(slid).child(p.render()));
            let old = (left > 0.).then(|| {
                div()
                    .absolute()
                    .left_0()
                    .px_1()
                    .top(px(before - LINE * slid))
                    .opacity(left)
                    .text_color(muted)
                    .child(old.clone())
            });
            d.child(column(new, pill)).children(old)
        };
        div()
            .relative()
            .w_full()
            .h(px(HEIGHT))
            .overflow_hidden()
            .text_xs()
            .whitespace_nowrap()
            .with_animations(id, steps, moving)
            .into_any_element()
    }
}

/// How wide the button for a mod is among others: [`VersionCell::small`], or
/// the one that selects it.
pub const BUTTON: f32 = 106.;
/// The part of it that leads to the other versions.
const MORE: f32 = 22.;
const BUTTON_HEIGHT: f32 = 24.;

impl VersionCell {
    /// The same as one button without the versions, which it tells when the
    /// pointer is on it. For where many of them are among other buttons.
    pub fn small(self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let part = self.on_its_way.as_ref().map(|w| w.part);
        let changed = self.changed.filter(|_| part.is_none());
        let choose = self.choose;
        let open = move |e: &ClickEvent, window: &mut Window, cx: &mut App| {
            // Not a click on the row around it.
            cx.stop_propagation();
            if let Some(choose) = &choose {
                choose(e, window, cx)
            }
        };
        let to = self.on_its_way.and_then(|w| w.to);
        let newer = self.newer.filter(|n| n.downloadable);
        let newer = match (to, newer) {
            (Some(version), _) => Some(Newer {
                version,
                fits: true,
                downloadable: true,
            }),
            (None, newer) => newer,
        };
        if let Some(newer) = newer {
            let mut pill = Pill::new(&self.id, &newer, self.update, part, cx);
            pill.tip = s::from_to_version(&self.installed, &newer.version).into();
            pill.label = Some(s::UPDATE);
            let more = Button::new(id("change-version", &self.id))
                .custom(pill.look)
                .small()
                .w(px(MORE))
                .rounded_tl(px(0.))
                .rounded_bl(px(0.))
                .cursor_pointer()
                .tooltip(s::CHOOSE_VERSION)
                .on_click(open)
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(12.))
                        .text_color(pill.color),
                );
            return h_flex()
                .flex_none()
                .w(px(BUTTON))
                .gap_px()
                .child(pill.render())
                .child(more)
                .into_any_element();
        }
        let (muted, green) = (theme.muted_foreground, theme.success);
        let tip = s::installed_version(&self.installed);
        let content = move |settled: f32| {
            let color = green.blend(muted.opacity(settled));
            let icon = |name: IconName| Icon::new(name).size(px(12.));
            let place = || div().absolute().top_0().left_0();
            h_flex()
                .gap_1()
                .text_sm()
                .text_color(color)
                .child(s::INSTALLED)
                .child(
                    div()
                        .relative()
                        .size(px(12.))
                        .child(
                            place()
                                .opacity(settled)
                                .child(icon(IconName::ChevronDown).text_color(muted)),
                        )
                        .child(
                            place()
                                .opacity(1. - settled)
                                .child(icon(IconName::Check).text_color(green)),
                        ),
                )
        };
        let button = Button::new(id("change-version", &self.id))
            .ghost()
            .small()
            .w(px(BUTTON))
            .cursor_pointer()
            .accessibility_label(tip.clone())
            .tooltip(tip)
            .on_click(open);
        let Some(changed) = changed else {
            return button.child(content(1.)).into_any_element();
        };
        let id = SharedString::from(format!("changed-{}-{}", self.id, changed.nth));
        let steps = vec![Animation::new(SLIDE + CHECK), Animation::new(SETTLE)];
        let settling = div().with_animations(id, steps, move |d, step, t| {
            d.child(content(if step == 0 { 0. } else { t }))
        });
        button.child(settling).into_any_element()
    }
}

/// Fast at first, and slow at the end.
pub fn slowing(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

fn column(line: impl IntoElement, below: Option<impl IntoElement>) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .h(px(HEIGHT))
        .justify_center()
        .items_start()
        .gap_px()
        .text_xs()
        .child(line)
        .children(below)
}

/// The installed version.
struct Line {
    id: String,
    version: SharedString,
    tip: SharedString,
    choose: Option<OnClick>,
    muted: Hsla,
    green: Hsla,
}

impl Line {
    /// `slid` is how far it has come to its place, and `settled` how much it
    /// looks like the others again.
    fn render(&self, slid: f32, settled: f32) -> AnyElement {
        let icon = |name: IconName| Icon::new(name).size(px(12.)).flex_none();
        let color = self.green.blend(self.muted.opacity(settled));
        let check = (settled < 1.).then(|| {
            let check = icon(IconName::Check).text_color(self.green);
            let shown = slid * (1. - settled);
            div()
                .absolute()
                .top_0()
                .left_0()
                .opacity(shown)
                .child(check)
        });
        let more = self.choose.is_some().then(|| {
            div()
                .opacity(settled)
                .child(icon(IconName::ChevronDown).text_color(self.muted))
        });
        let text = h_flex()
            .min_w_0()
            .gap_0p5()
            .text_xs()
            .text_color(color)
            .child(div().min_w_0().truncate().child(self.version.clone()))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(12.))
                    .children(more)
                    .children(check),
            );
        let Some(choose) = self.choose.clone() else {
            return text.max_w_full().h(px(LINE)).px_1().into_any_element();
        };
        Button::new(id("change-version", &self.id))
            .ghost()
            .xsmall()
            .h(px(LINE))
            .max_w_full()
            .flex_shrink(1.)
            .cursor_pointer()
            .accessibility_label(self.version.clone())
            .tooltip(self.tip.clone())
            .on_click(move |e, window, cx| {
                // Not a click on the row around it.
                cx.stop_propagation();
                choose(e, window, cx)
            })
            .child(text)
            .into_any_element()
    }
}

/// The newer version, to be clicked, or on its way.
struct Pill {
    id: String,
    version: SharedString,
    tip: SharedString,
    /// Said in place of the version, on a button of the usual size.
    label: Option<&'static str>,
    color: Hsla,
    look: ButtonCustomVariant,
    radius: Pixels,
    update: Option<OnClick>,
    downloadable: bool,
    /// How much of it is done.
    part: Option<f32>,
}

impl Pill {
    fn new(id: &str, newer: &Newer, update: Option<OnClick>, part: Option<f32>, cx: &App) -> Self {
        let theme = cx.theme();
        let color = if newer.fits {
            theme.success
        } else {
            theme.warning
        };
        let shade = |alpha: f32| color.opacity(alpha);
        // As much as such a button has at rest.
        let (still, rest) = (part.is_some(), 0.2);
        let look = ButtonCustomVariant::new(cx)
            .foreground(color)
            .hover_foreground(color)
            .color(color)
            .hover(shade(if still { rest } else { 0.32 }))
            .active(shade(if still { rest } else { 0.42 }));
        Self {
            id: id.to_owned(),
            version: newer.version.clone().into(),
            tip: s::update_mod_to(&newer.version).into(),
            label: None,
            color,
            look,
            radius: theme.radius,
            update,
            downloadable: newer.downloadable,
            part,
        }
    }

    fn render(&self) -> AnyElement {
        let arrow = || {
            Icon::new(IconName::ArrowUp)
                .size(px(12.))
                .text_color(self.color)
        };
        let said = self.label.map(SharedString::from);
        let version = div()
            .min_w_0()
            .truncate()
            .child(said.unwrap_or_else(|| self.version.clone()));
        let is_small = self.label.is_some();
        let text = |arrow: AnyElement| {
            h_flex()
                .min_w_0()
                .map(|d| match is_small {
                    true => d.gap_1().text_sm(),
                    false => d.gap_0p5().text_xs(),
                })
                .font_medium()
                .text_color(self.color)
                .child(arrow)
                .child(version)
        };
        if !self.downloadable {
            // The way to it is by hand.
            let still = arrow().flex_none().into_any_element();
            let text = text(still).max_w_full().h(px(PILL)).px_1();
            return text.into_any_element();
        }
        let button = Button::new(id("update", &self.id))
            .custom(self.look)
            .xsmall()
            .h(px(PILL))
            .px_0()
            .max_w_full()
            .flex_shrink(1.)
            .when(is_small, |b| {
                b.h(px(BUTTON_HEIGHT))
                    .w(px(BUTTON - MORE - 1.))
                    .rounded_tr(px(0.))
                    .rounded_br(px(0.))
            })
            .accessibility_label(s::update_mod_to(&self.version));
        let Some(part) = self.part else {
            let update = self.update.clone();
            return button
                .when(update.is_some(), |b| b.cursor_pointer())
                .tooltip(self.tip.clone())
                .on_click(move |e, window, cx| {
                    cx.stop_propagation();
                    if let Some(update) = &update {
                        update(e, window, cx)
                    }
                })
                .child(text(arrow().flex_none().into_any_element()).px_1())
                .into_any_element();
        };
        // Nothing to click, but the row around it is no aim either.
        let rising = div().relative().child(arrow()).with_animation(
            id("rising", &self.id),
            Animation::new(RISE).repeat(),
            |d, t| {
                // It is clear in the middle, and stays there for a while.
                let way = (2. * t - 1.).powi(3);
                d.top(px(-9. * way)).opacity(1. - way.abs())
            },
        );
        let rising = div().flex_none().size(px(12.)).child(rising);
        let done = div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .rounded_l(self.radius)
            .when(!is_small, |d| d.rounded_r(self.radius))
            .bg(self.color.opacity(0.28))
            .with_spring(
                id("done", &self.id),
                SpringAnimation::new(FILL).to(part).from(0.),
                |d, part: f32| d.w(relative(part.clamp(0., 1.))),
            );
        button
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .when(is_small, |d| d.w_full().justify_center())
                    .px_1()
                    .child(done)
                    .child(text(rising.into_any_element())),
            )
            .into_any_element()
    }
}

fn id(what: &str, of: &str) -> ElementId {
    SharedString::from(format!("{what}-{of}")).into()
}
