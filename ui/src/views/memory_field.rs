//! The control for how much memory the game or a server gets: a slider as
//! long as this computer's memory, the exact number beside it, and who
//! decides when nothing is set here.

use ferrite_launcher::{Fit, java_decides, most_that_fits};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::shell::Route;
use crate::state::AppState;
use crate::strings as s;

/// Where the slider begins, in MiB. Less can be typed.
const LEAST: u32 = 512;
/// How long the slider is when the computer does not tell its memory.
const UNKNOWN_COMPUTER: u32 = 16 * 1024;
/// What can be typed, in MiB.
const RANGE: (u32, u32) = ferrite_launcher::MEMORY_RANGE_MB;

/// Whose memory a [`MemoryField`] sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryOf {
    /// The game of a profile, which can go by the default.
    Profile,
    /// The new profiles of a template.
    Template,
    /// The default for all profiles.
    AllProfiles,
    /// A server. It runs beside the game, so the default is not for it.
    Server,
}

impl MemoryOf {
    fn follows_default(self) -> bool {
        matches!(self, MemoryOf::Profile | MemoryOf::Template)
    }
}

/// The user changed the amount or who decides it.
pub struct MemoryChanged;

pub struct MemoryField {
    of: MemoryOf,
    /// There is an amount of its own.
    own: bool,
    /// The amount shown, in MiB: its own, or what it is otherwise.
    mb: u32,
    slider: Entity<SliderState>,
    number: Entity<InputState>,
    /// `number` has something that is no amount.
    unreadable: bool,
}

impl EventEmitter<MemoryChanged> for MemoryField {}

/// The amount that is typed as `text`, in MiB. A number alone is in MB, as
/// in other launchers; one too small for that can only be meant in GB.
fn parse(text: &str) -> Option<u32> {
    let text = text.trim().to_lowercase().replace(',', ".");
    let unit = |names: [&str; 3]| names.iter().find_map(|n| text.strip_suffix(n));
    let (number, factor) = if let Some(n) = unit(["gib", "gb", "g"]) {
        (n, 1024.)
    } else if let Some(n) = unit(["mib", "mb", "m"]) {
        (n, 1.)
    } else {
        (text.as_str(), 0.)
    };
    let number: f64 = number.trim_end().parse().ok()?;
    let factor = match factor {
        0. if number < f64::from(RANGE.0) => 1024.,
        0. => 1.,
        f => f,
    };
    let mb = (number * factor).round();
    let (least, most) = (f64::from(RANGE.0), f64::from(RANGE.1));
    (least..=most).contains(&mb).then_some(mb as u32)
}

fn computer(cx: &App) -> Option<u32> {
    let services = &AppState::get(cx).services;
    services.base_config().computer_memory_mb
}

fn default_for_all(cx: &App) -> Option<u32> {
    AppState::get(cx).services.base_config().default_memory_mb
}

/// Where on the slider `mb` is, from 0 to 1.
fn place(mb: u32, most: u32) -> f32 {
    let along = mb.saturating_sub(LEAST) as f32 / (most - LEAST) as f32;
    along.min(1.)
}

impl MemoryField {
    pub fn new(
        of: MemoryOf,
        value: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let most = computer(cx).unwrap_or(UNKNOWN_COMPUTER).max(2 * LEAST);
        // Fine enough to choose by, and coarse enough to hit a round number.
        let step = if most > 64 * 1024 { 1024. } else { 512. };
        let slider = cx.new(|_| {
            SliderState::new()
                .min(LEAST as f32)
                .max(most as f32)
                .step(step)
        });
        let number = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&slider, window, |this, _, e: &SliderEvent, window, cx| {
            let SliderEvent::Change(SliderValue::Single(v)) = e else {
                return;
            };
            (this.own, this.mb) = (true, *v as u32);
            this.show_number(window, cx);
            this.changed(cx);
        })
        .detach();
        cx.subscribe_in(
            &number,
            window,
            |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::Change => this.typed(window, cx),
                InputEvent::Blur | InputEvent::PressEnter { .. } => this.tidy(window, cx),
                InputEvent::Focus => {}
            },
        )
        .detach();
        // The default for all profiles may change while this shows.
        cx.observe_global_in::<AppState>(window, |this, window, cx| this.follow(window, cx))
            .detach();
        let mut this = Self {
            of,
            own: false,
            mb: LEAST,
            slider,
            number,
            unreadable: false,
        };
        this.set_value(value, window, cx);
        this
    }

    /// Show `value`; with `None` nothing is set here.
    pub fn set_value(&mut self, value: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.own = value.is_some();
        self.mb = value.or_else(|| self.otherwise(cx)).unwrap_or(4 * 1024);
        self.show_slider(window, cx);
        self.show_number(window, cx);
        cx.notify();
    }

    /// The amount that is set here, `None` when there is none; or what is
    /// wrong with what is typed.
    pub fn value(&self) -> Result<Option<u32>, String> {
        match (self.own, self.unreadable) {
            (false, _) => Ok(None),
            (true, false) => Ok(Some(self.mb)),
            (true, true) => Err(s::NOT_AN_AMOUNT.to_owned()),
        }
    }

    /// What it is when nothing is set here, if that is known.
    fn otherwise(&self, cx: &App) -> Option<u32> {
        let default = default_for_all(cx).filter(|_| self.of.follows_default());
        default.or_else(|| computer(cx).map(java_decides))
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.own && self.otherwise(cx).is_some_and(|mb| mb != self.mb) {
            self.set_value(None, window, cx);
        }
    }

    fn show_slider(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mb = self.mb as f32;
        self.slider.update(cx, |s, cx| s.set_value(mb, window, cx));
    }

    fn show_number(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unreadable = false;
        let mb = self.mb.to_string();
        self.number.update(cx, |i, cx| i.set_value(mb, window, cx));
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.emit(MemoryChanged);
        cx.notify();
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.number.read(cx).value();
        if !self.own && *text == self.mb.to_string() {
            // Enter ends with a change that changes nothing.
            return;
        }
        let amount = parse(&text);
        self.own = true;
        self.unreadable = amount.is_none();
        if let Some(mb) = amount {
            self.mb = mb;
            self.show_slider(window, cx);
        }
        self.changed(cx);
    }

    /// Typing is done: write the amount as it was understood. Without one,
    /// nothing is set here.
    fn tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.number.read(cx).value().trim().is_empty() {
            self.set_value(None, window, cx);
        } else if self.own && !self.unreadable {
            self.show_number(window, cx);
        }
    }

    fn choose(&mut self, own: bool, window: &mut Window, cx: &mut Context<Self>) {
        if own == self.own {
            return;
        }
        // Its own begins with what it was, as far as it can be given.
        let value = own.then_some(self.mb.clamp(RANGE.0, RANGE.1));
        self.set_value(value, window, cx);
        self.changed(cx);
    }

    fn render_scale(&self, most: u32, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let fits = place(most_that_fits(most), most);
        let zones = computer(cx).is_some();
        let bar = move |color| div().h_full().bg(color);
        v_flex()
            .w_full()
            .gap_0p5()
            .child(
                h_flex()
                    .h(px(3.))
                    .w_full()
                    .rounded_full()
                    .overflow_hidden()
                    .when(zones, |d| {
                        let too_much = place(most / 10 * 9, most);
                        d.child(bar(theme.border).w(relative(fits)))
                            .child(bar(theme.warning).w(relative(too_much - fits)))
                            .child(bar(theme.danger).flex_1())
                    }),
            )
            .child(
                div()
                    .relative()
                    .h(px(16.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children((1..=4).map(|n| {
                        let mb = most / 4 * n;
                        // Centred under its place; the last one ends there.
                        div()
                            .absolute()
                            .w(px(80.))
                            .left(relative(place(mb, most)))
                            .ml(if n == 4 { px(-80.) } else { px(-40.) })
                            .flex()
                            .map(|d| match n {
                                4 => d.justify_end(),
                                _ => d.justify_center(),
                            })
                            .child(s::memory_size(mb))
                    })),
            )
    }

    /// Who decides the amount, and what it is.
    fn render_line(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let default = default_for_all(cx).filter(|_| self.of.follows_default());
        let known = self.own || self.otherwise(cx).is_some();
        let amount = s::memory_size(self.mb);
        let who = if self.own {
            match self.of {
                MemoryOf::Profile => s::MEMORY_ONLY_HERE,
                MemoryOf::Template => s::MEMORY_ONLY_TEMPLATE,
                MemoryOf::AllProfiles => s::MEMORY_EACH_PROFILE,
                MemoryOf::Server => s::SERVER_MEMORY_HELP,
            }
        } else if default.is_some() {
            s::MEMORY_BY_DEFAULT
        } else {
            s::MEMORY_BY_JAVA
        };
        let about = !self.own && default.is_none();
        let link = (!self.own && self.of.follows_default()).then(|| {
            Button::new("memory-default")
                .link()
                .xsmall()
                .label(match default {
                    Some(_) => s::CHANGE_IN_SETTINGS,
                    None => s::SET_IN_SETTINGS,
                })
                .on_click(|_, _, cx| AppState::navigate(Route::Settings, cx))
        });
        let size = h_flex()
            .gap_1()
            .text_sm()
            .when(known, |d| {
                d.child(div().font_semibold().child(match about {
                    true => s::about(&amount),
                    false => amount,
                }))
            })
            .when_some(computer(cx).filter(|_| known), |d, all| {
                d.child(s::of_computer(all))
            });
        let who = h_flex()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(who)
            .children(link);
        v_flex().gap_0p5().child(size).child(who)
    }
}

impl Render for MemoryField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let all = computer(cx);
        let most = self.slider.read(cx).max_value() as u32;
        let fit = all.map_or(Fit::Fine, |all| Fit::of(self.mb, all));
        let color = match fit {
            Fit::Fine => theme.primary,
            Fit::Tight => theme.warning,
            Fit::TooMuch => theme.danger,
        };
        let color = if self.own { color } else { color.opacity(0.45) };
        let warning = match (fit, all) {
            (Fit::TooMuch, Some(all)) => {
                let text = s::memory_too_much(self.mb, all, most_that_fits(all));
                Some((text, theme.danger))
            }
            (Fit::Tight, Some(all)) => Some((s::memory_tight(all - self.mb), theme.warning)),
            _ => None,
        };
        let labels = match self.of.follows_default() {
            true => [
                s::AS_FOR_ALL_PROFILES,
                match self.of {
                    MemoryOf::Template => s::ONLY_THIS_TEMPLATE,
                    _ => s::ONLY_THIS_PROFILE,
                },
            ],
            false => [s::LET_JAVA_DECIDE, s::SET_AN_AMOUNT],
        };
        v_flex()
            .w_full()
            .max_w(px(460.))
            .gap_2()
            .child(
                ButtonGroup::new("memory-who")
                    .outline()
                    .small()
                    .children(labels.into_iter().enumerate().map(|(i, label)| {
                        Button::new(("memory-who", i))
                            .label(label)
                            .selected((i == 1) == self.own)
                    }))
                    .on_click(cx.listener(|this, sel: &Vec<usize>, window, cx| {
                        if let Some(i) = sel.first() {
                            this.choose(*i == 1, window, cx);
                        }
                    })),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Slider::new(&self.slider)
                                    .accessibility_label(s::MEMORY)
                                    .bg(color),
                            )
                            .child(self.render_scale(most, cx)),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1p5()
                            .text_sm()
                            .child(div().w(px(76.)).child(Input::new(&self.number).small()))
                            .child("MB"),
                    ),
            )
            .child(self.render_line(cx))
            .when(self.own && self.unreadable, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(s::NOT_AN_AMOUNT),
                )
            })
            .when_some(warning.filter(|_| !self.unreadable), |d, (text, color)| {
                d.child(
                    h_flex()
                        .items_start()
                        .gap_1p5()
                        .text_xs()
                        .text_color(color)
                        .child(Icon::new(IconName::TriangleAlert).xsmall())
                        .child(div().flex_1().min_w_0().child(text)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::testing::window_with;

    #[test]
    fn amounts_in_words() {
        for (mb, text) in [
            (512, "512 MB"),
            (1024, "1 GB"),
            (6656, "6.5 GB"),
            (3000, "3000 MB"),
        ] {
            assert_eq!(s::memory_size(mb), text);
        }
        let less = s::recommended_memory_add(6144, Some(4096), false);
        assert!(less.contains("has 4 GB"), "{less}");
        let enough = s::recommended_memory_add(6144, Some(8192), false);
        assert_eq!(enough, "The pack recommends 6 GB of memory.");
    }

    #[test]
    fn what_is_typed() {
        for (text, mb) in [
            ("4096", Some(4096)),
            (" 4096 MB", Some(4096)),
            ("6 GB", Some(6144)),
            ("6g", Some(6144)),
            ("1.5 GiB", Some(1536)),
            ("1,5gb", Some(1536)),
            // Too small for MB, so it can only be GB.
            ("8", Some(8192)),
            ("512", Some(512)),
            ("8 MB", None),
            ("", None),
            ("lots", None),
            ("-4", None),
            ("9999999999", None),
        ] {
            assert_eq!(parse(text), mb, "{text:?}");
        }
    }

    fn field(
        of: MemoryOf,
        value: Option<u32>,
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<MemoryField>, VisualTestContext) {
        window_with(&[], cx, |window, cx| {
            // On a computer with 16 GB.
            let state = AppState::get(cx);
            let mut config = state.services.base_config().clone();
            config.computer_memory_mb = Some(16 * 1024);
            let services = state.services.reconfigured(config);
            let settings = state.settings.clone();
            AppState::set_settings(settings, services, cx);
            MemoryField::new(of, value, window, cx)
        })
    }

    /// The value, the number shown and the place of the slider.
    fn shown(
        field: &Entity<MemoryField>,
        cx: &mut VisualTestContext,
    ) -> (Result<Option<u32>, String>, String, f32) {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let f = field.read(cx);
            let number = f.number.read(cx).value().to_string();
            (f.value(), number, f.slider.read(cx).value().end())
        })
    }

    fn type_in(field: &Entity<MemoryField>, text: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let number = field.read(cx).number.clone();
            number.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
        });
        cx.simulate_input(text);
    }

    #[gpui::test]
    fn the_default_is_followed_until_an_amount_is_set(cx: &mut TestAppContext) {
        let (_dir, field, mut cx) = field(MemoryOf::Profile, None, cx);
        let cx = &mut cx;
        assert_eq!(shown(&field, cx), (Ok(None), "4096".into(), 4096.));
        cx.update(|_, cx| AppState::set_default_memory(Some(6144), cx));
        assert_eq!(shown(&field, cx), (Ok(None), "6144".into(), 6144.));

        // Its own begins there, and stays when the default changes.
        cx.update(|window, cx| field.update(cx, |f, cx| f.choose(true, window, cx)));
        assert_eq!(shown(&field, cx), (Ok(Some(6144)), "6144".into(), 6144.));
        cx.update(|_, cx| AppState::set_default_memory(Some(2048), cx));
        assert_eq!(shown(&field, cx), (Ok(Some(6144)), "6144".into(), 6144.));
        cx.update(|window, cx| field.update(cx, |f, cx| f.choose(false, window, cx)));
        assert_eq!(shown(&field, cx), (Ok(None), "2048".into(), 2048.));
    }

    #[gpui::test]
    fn the_default_is_not_for_servers(cx: &mut TestAppContext) {
        let (_dir, field, mut cx) = field(MemoryOf::Server, None, cx);
        let cx = &mut cx;
        cx.update(|_, cx| AppState::set_default_memory(Some(6144), cx));
        assert_eq!(shown(&field, cx), (Ok(None), "4096".into(), 4096.));
    }

    #[gpui::test]
    fn the_slider_and_the_number_go_together(cx: &mut TestAppContext) {
        let (_dir, field, mut cx) = field(MemoryOf::Profile, None, cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            let slider = field.read(cx).slider.clone();
            slider.update(cx, |s, cx| s.step_thumb(false, 512., window, cx));
        });
        assert_eq!(shown(&field, cx), (Ok(Some(4608)), "4608".into(), 4608.));

        type_in(&field, "3000", cx);
        assert_eq!(shown(&field, cx), (Ok(Some(3000)), "3000".into(), 3000.));
        type_in(&field, "5 gb", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(&field, cx), (Ok(Some(5120)), "5120".into(), 5120.));

        // More than the computer has can be typed; the slider ends there.
        type_in(&field, "20480", cx);
        assert_eq!(shown(&field, cx).0, Ok(Some(20480)));

        type_in(&field, "lots", cx);
        assert!(shown(&field, cx).0.is_err());
        type_in(&field, " ", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(&field, cx), (Ok(None), "4096".into(), 4096.));
    }

    #[gpui::test]
    fn an_exact_amount_is_kept(cx: &mut TestAppContext) {
        let (_dir, field, mut cx) = field(MemoryOf::Profile, Some(3333), cx);
        assert_eq!(
            shown(&field, &mut cx),
            (Ok(Some(3333)), "3333".into(), 3333.)
        );
    }
}
