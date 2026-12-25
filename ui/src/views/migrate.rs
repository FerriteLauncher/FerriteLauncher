//! Profiles of other launchers, a way of the New profile dialog: find the
//! launchers on this computer (or look in a folder), choose profiles, see
//! what is copied and what is not, and copy them as one job.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ferrite_app::Problem;
use ferrite_app::flows::migrate::{self, Obstacle, Offer, Outcome, Source};
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::{
    Instance, LauncherKind, MigrateChoice, MigratePlan, ModsChoice, Part, RESERVE_BYTES,
    VersionCheck, size_text,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::progress::Progress;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::new_profile::check_panel;
use super::problem::problem_panel;
use super::shell::Route;
use crate::background;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

/// A profile that was chosen.
struct Item {
    instance: Instance,
    obstacle: Option<Obstacle>,
    mods: ModsChoice,
    name: Entity<InputState>,
    /// For one that does not say which Minecraft it is.
    version: Option<Entity<InputState>>,
    plan: Option<Result<MigratePlan, Problem>>,
    check: Option<VersionCheck>,
    /// Whether what is not copied is shown.
    details: bool,
}

impl Item {
    fn typed_version(&self, cx: &App) -> Option<String> {
        let version = self.version.as_ref()?.read(cx).value();
        Some(version.trim().to_owned()).filter(|v| !v.is_empty())
    }

    /// What has to be done before it can be copied.
    fn hindrance(&self, cx: &App) -> Option<String> {
        if self.version.is_some() && self.typed_version(cx).is_none() {
            return Some(s::VERSION_MISSING.to_owned());
        }
        match &self.plan {
            Some(Ok(plan)) => plan.open_world().map(s::close_world),
            Some(Err(_)) | None => Some(String::new()),
        }
    }
}

/// How much of a list is ticked, as far as ticking all of it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ticked {
    All,
    Some,
    None,
    /// Nothing is ticked, and all there is can only be ticked one by one.
    OnlyByHand,
}

enum Step {
    Choose,
    Review,
    Copy(Entity<Job>),
}

pub struct MigrateView {
    step: Step,
    looking: bool,
    sources: Vec<Source>,
    /// By the place of the source and of the offer in it.
    chosen: BTreeSet<(usize, usize)>,
    problem: Option<Problem>,
    items: Vec<Item>,
    parts: BTreeSet<Part>,
    follow_links: bool,
    /// Counts the plans asked for: an older answer that comes late does
    /// not count.
    asked: usize,
    planning: bool,
    cancel: CancelToken,
    outcomes: Vec<Outcome>,
}

impl MigrateView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Nobody waits for the answers any more.
        cx.on_release(|this, _| this.cancel.cancel()).detach();
        Self {
            step: Step::Choose,
            looking: false,
            sources: Vec::new(),
            chosen: BTreeSet::new(),
            problem: None,
            items: Vec::new(),
            parts: Part::ALL.into(),
            follow_links: false,
            asked: 0,
            planning: false,
            cancel: CancelToken::new(),
            outcomes: Vec::new(),
        }
    }

    /// Whether something is being copied, or is there.
    pub fn is_started(&self) -> bool {
        matches!(self.step, Step::Copy(_))
    }

    /// Look in a folder that was dropped on the dialog.
    pub fn take_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if let Step::Choose = self.step {
            self.look_in(folder, cx);
        }
    }

    #[cfg(test)]
    pub fn has_source(&self, root: &Path) -> bool {
        self.sources.iter().any(|s| s.root == root)
    }

    pub fn find(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        self.look(cx, move || migrate::find(&services.launcher()));
    }

    fn look_in(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        self.look(cx, move || {
            Ok(vec![migrate::look_in(&services.launcher(), &folder)?])
        });
    }

    /// Add what `work` finds to the list.
    fn look(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<Vec<Source>, ferrite_launcher::LauncherError> + Send + 'static,
    ) {
        let work = background::run(work);
        self.looking = true;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.looking = false;
                match result {
                    Ok(Ok(found)) => this.add(found),
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add(&mut self, found: Vec<Source>) {
        for source in found {
            let known = self.sources.iter().position(|o| o.root == source.root);
            let at = known.unwrap_or(self.sources.len());
            self.chosen.retain(|(n, _)| *n != at);
            match known {
                Some(at) => self.sources[at] = source,
                None => self.sources.push(source),
            }
        }
    }

    /// The places of the offers of one source, or of all.
    fn places(&self, source: Option<usize>) -> Vec<(usize, usize)> {
        let sources = self.sources.iter().enumerate();
        sources
            .filter(|(n, _)| source.is_none_or(|s| s == *n))
            .flat_map(|(n, s)| (0..s.offers.len()).map(move |i| (n, i)))
            .collect()
    }

    fn is_plain(&self, (n, i): (usize, usize)) -> bool {
        self.sources[n].offers[i].is_plain()
    }

    fn ticked(&self, source: Option<usize>) -> Ticked {
        let places = self.places(source);
        let mut plain = places.iter().filter(|p| self.is_plain(**p)).peekable();
        let any = places.iter().any(|p| self.chosen.contains(p));
        match plain.peek().is_some() {
            true if plain.all(|p| self.chosen.contains(p)) => Ticked::All,
            _ if any => Ticked::Some,
            true => Ticked::None,
            false => Ticked::OnlyByHand,
        }
    }

    /// Tick what can be copied just like that, or untick everything when
    /// that is ticked.
    fn tick_all(&mut self, source: Option<usize>) {
        let places = self.places(source);
        let plain = || places.iter().filter(|p| self.is_plain(**p)).copied();
        let missing: Vec<_> = plain().filter(|p| !self.chosen.contains(p)).collect();
        match missing.is_empty() {
            true => self.chosen.retain(|p| !places.contains(p)),
            false => self.chosen.extend(missing),
        }
    }

    /// The box that ticks all profiles of `source`, or of every launcher.
    fn all_box(&self, source: Option<usize>, cx: &mut Context<Self>) -> Checkbox {
        let id = match source {
            Some(n) => format!("all-of-{n}"),
            None => "all".to_owned(),
        };
        let ticked = self.ticked(source);
        Checkbox::new(SharedString::from(id))
            .checked(ticked == Ticked::All)
            .indeterminate(ticked == Ticked::Some)
            .disabled(ticked == Ticked::OnlyByHand)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tick_all(source);
                cx.notify();
            }))
    }

    /// Let the profile that an offer was copied to before count the time it
    /// was played in its launcher.
    fn add_play_time(&mut self, at: (usize, usize), window: &mut Window, cx: &mut Context<Self>) {
        let offer = self.sources[at.0].offers[at.1].clone();
        let instance = offer.instance.clone();
        let services = AppState::services(cx);
        let work =
            background::run(move || migrate::take_over_play_time(&services.launcher(), [&offer]));
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(changed)) => {
                        let mut offers = this.sources.iter_mut().flat_map(|s| &mut s.offers);
                        if let Some(o) = offers.find(|o| o.instance == instance) {
                            o.lacks_time = false;
                        }
                        let names: Vec<String> = changed.into_iter().map(|p| p.name).collect();
                        if !names.is_empty() {
                            window.push_notification(
                                Notification::success(s::play_time_added(&names)),
                                cx,
                            );
                        }
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.reload(cx));
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(s::WAY_LAUNCHER.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        this.look_in(p, cx);
                    }
                }
                Ok(Err(e)) => window.push_notification(
                    Notification::error(s::file_picker_failed(&e.to_string())),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offers: Vec<Offer> = self
            .chosen
            .iter()
            .map(|(n, i)| self.sources[*n].offers[*i].clone())
            .collect();
        self.items = offers
            .into_iter()
            .map(|o| {
                let name =
                    cx.new(|cx| InputState::new(window, cx).default_value(o.instance.name.clone()));
                let version = o.instance.minecraft.is_none().then(|| {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx).placeholder(s::MOVE_VERSION_PLACEHOLDER)
                    });
                    cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
                        InputEvent::PressEnter { .. } | InputEvent::Blur => this.plan(cx),
                        _ => cx.notify(),
                    })
                    .detach();
                    input
                });
                Item {
                    mods: MigrateChoice::for_instance(&o.instance).mods,
                    obstacle: o.obstacle,
                    instance: o.instance,
                    name,
                    version,
                    plan: None,
                    check: None,
                    details: false,
                }
            })
            .collect();
        self.step = Step::Review;
        self.plan(cx);
    }

    fn choice(&self, item: &Item, cx: &App) -> MigrateChoice {
        MigrateChoice {
            name: None,
            // Until it is typed, any will do to look at the files.
            minecraft: item.version.as_ref().map(|_| {
                item.typed_version(cx)
                    .unwrap_or_else(|| "latest-release".to_owned())
            }),
            mods: item.mods,
            parts: self.parts.clone(),
            follow_links: self.follow_links,
        }
    }

    /// Find out what the choices made so far mean, and then whether the
    /// versions can be used, which can take the network.
    fn plan(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let cancel = self.cancel.clone();
        let wanted: Vec<(Instance, MigrateChoice, Option<MigratePlan>)> = self
            .items
            .iter()
            .map(|i| {
                let before = i.plan.as_ref().and_then(|p| p.as_ref().ok()).cloned();
                (i.instance.clone(), self.choice(i, cx), before)
            })
            .collect();
        let launcher = services.clone();
        let work = background::run(move || {
            let launcher = launcher.launcher();
            wanted
                .iter()
                .map(|(instance, choice, before)| {
                    match before {
                        Some(plan) => launcher.replan_migration(plan, choice, &cancel),
                        None => launcher.plan_migration(instance, choice, &cancel),
                    }
                    .map_err(|e| Problem::from_error(&e))
                })
                .collect::<Vec<_>>()
        });
        self.asked += 1;
        let asked = self.asked;
        self.planning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let to_check = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return Vec::new();
                }
                this.planning = false;
                cx.notify();
                match result {
                    Ok(plans) => this.set_plans(plans, cx),
                    Err(e) => {
                        this.problem = Some(Problem::new(e));
                        Vec::new()
                    }
                }
            });
            let Ok(to_check) = to_check else { return };
            for (n, profile) in to_check {
                let services = services.clone();
                let check =
                    background::run(move || services.launcher().check_versions(&profile)).await;
                let is_wanted = this.update(cx, |this, cx| {
                    let is_wanted = this.asked == asked;
                    if let (true, Ok(check), Some(item)) = (is_wanted, check, this.items.get_mut(n))
                    {
                        item.check = Some(check);
                        cx.notify();
                    }
                    is_wanted
                });
                if !is_wanted.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Take `plans`, and return the profiles whose versions are to be
    /// checked.
    fn set_plans(
        &mut self,
        plans: Vec<Result<MigratePlan, Problem>>,
        cx: &App,
    ) -> Vec<(usize, ferrite_launcher::Profile)> {
        let mut out = Vec::new();
        for (n, (item, plan)) in self.items.iter_mut().zip(plans).enumerate() {
            let versions = |p: &Option<Result<MigratePlan, Problem>>| {
                let profile = &p.as_ref()?.as_ref().ok()?.profile;
                Some((profile.version.clone(), profile.loader.clone()))
            };
            let before = versions(&item.plan);
            item.plan = Some(plan);
            if versions(&item.plan) != before || item.check.is_none() {
                item.check = None;
                let is_known = item.version.is_none() || item.typed_version(cx).is_some();
                if let (true, Some(Ok(plan))) = (is_known, &item.plan) {
                    out.push((n, plan.profile.clone()));
                }
            }
        }
        out
    }

    fn plans(&self) -> impl Iterator<Item = &MigratePlan> {
        self.items
            .iter()
            .filter_map(|i| i.plan.as_ref()?.as_ref().ok())
    }

    fn needed(&self) -> u64 {
        self.plans().map(|p| p.needed).sum()
    }

    fn free(&self) -> Option<u64> {
        self.plans().find_map(|p| p.free)
    }

    fn has_space(&self) -> bool {
        self.free()
            .is_none_or(|free| free >= self.needed() + RESERVE_BYTES)
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.items.iter().any(|i| i.hindrance(cx).is_some()) || !self.has_space() {
            return;
        }
        let items: Vec<(Instance, MigrateChoice)> = self
            .items
            .iter()
            .map(|i| {
                let mut choice = self.choice(i, cx);
                let typed = i.name.read(cx).value().trim().to_owned();
                // Its own name gets a number when it is taken.
                choice.name = (!typed.is_empty() && typed != i.instance.name).then_some(typed);
                (i.instance.clone(), choice)
            })
            .collect();
        let services = AppState::services(cx);
        let view = cx.entity().downgrade();
        let spec = JobSpec {
            kind: JobKind::Import,
            title: s::MOVE_JOB.to_owned(),
            profile: None,
            stop: None,
        };
        let job = AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |r: &Reporter<migrate::Event>| {
                    migrate::run(&services.launcher(), &items, &r.cancel, &|e| r.emit(e))
                },
                |job, e| migrate::apply(&mut job.progress, &e),
                move |job, outcomes: Vec<Outcome>, cx| {
                    let profiles = AppState::get(cx).profiles.clone();
                    profiles.update(cx, |m, cx| m.reload(cx));
                    let mut state = JobState::Succeeded;
                    for o in &outcomes {
                        match &o.result {
                            Ok(d) => {
                                job.notes.push(s::imported_as(&d.migrated.profile.name));
                            }
                            Err(e) if migrate::is_cancelled(e) => state = JobState::Cancelled,
                            Err(e) => {
                                let mut problem = Problem::from_error(e);
                                problem.causes.insert(0, problem.title);
                                problem.title = s::not_copied(&o.name);
                                state = JobState::Failed(problem);
                            }
                        }
                    }
                    view.update(cx, |v, cx| {
                        v.outcomes = outcomes;
                        cx.notify();
                    })
                    .ok();
                    state
                },
                cx,
            )
        });
        cx.observe(&job, |_, _, cx| cx.notify()).detach();
        self.step = Step::Copy(job);
        cx.notify();
    }

    fn render_offer(
        &self,
        at: (usize, usize),
        offer: &Offer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let mut notes: Vec<(String, bool)> = Vec::new();
        if let Some(profile) = &offer.already {
            notes.push((s::copied_before(profile), false));
        }
        match &offer.obstacle {
            Some(Obstacle::Loader { name, is_quilt }) => {
                notes.push((s::loader_not_supported(name, *is_quilt), true));
            }
            Some(Obstacle::NoVersion) => notes.push((s::NEEDS_VERSION.to_owned(), true)),
            None => {}
        }
        if offer.shared_with > 0 {
            notes.push((s::shares_folder(offer.shared_with), false));
        }
        let group = offer.instance.group.clone();
        let mut facts = migrate::versions_text(&offer.instance);
        let played = migrate::played_text(&offer.instance);
        if let Some(time) = &played {
            facts.push_str(&format!("  ·  {}", s::time_played(time)));
        }
        let missing = played.filter(|_| offer.lacks_time);
        h_flex()
            .items_start()
            .gap_2()
            .py_1()
            .pl_6()
            .child(
                div().pt_0p5().child(
                    Checkbox::new(SharedString::from(format!("offer-{}-{}", at.0, at.1)))
                        .checked(self.chosen.contains(&at))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            match on {
                                true => this.chosen.insert(at),
                                false => this.chosen.remove(&at),
                            };
                            cx.notify();
                        })),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .child(offer.instance.name.clone()),
                            )
                            .when_some(group, |d, g| {
                                d.child(div().text_xs().text_color(theme.muted_foreground).child(g))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(facts),
                    )
                    .children(notes.into_iter().map(|(text, is_warning)| {
                        div()
                            .text_xs()
                            .text_color(match is_warning {
                                true => theme.warning,
                                false => theme.muted_foreground,
                            })
                            .child(text)
                    }))
                    .when_some(missing, |d, time| {
                        d.child(
                            h_flex().pt_1().child(
                                Button::new(SharedString::from(format!("time-{}-{}", at.0, at.1)))
                                    .outline()
                                    .xsmall()
                                    .label(s::add_play_time(&time))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.add_play_time(at, window, cx)
                                    })),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_choose(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = v_flex().gap_4();
        for (n, source) in self.sources.iter().enumerate() {
            let mut rows = v_flex();
            for (i, offer) in source.offers.iter().enumerate() {
                rows = rows.child(self.render_offer((n, i), offer, cx));
            }
            for (name, why) in &source.unreadable {
                rows = rows.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(s::cannot_be_read(name, why)),
                );
            }
            if source.offers.is_empty() && source.unreadable.is_empty() {
                rows = rows.child(help(s::NOTHING_IN_LAUNCHER, cx));
            }
            list = list.child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                self.all_box(Some(n), cx)
                                    .flex_none()
                                    .font_semibold()
                                    .label(launcher_name(source.kind))
                                    .accessibility_label(s::choose_all_of(launcher_name(
                                        source.kind,
                                    ))),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(short_path(&source.root)),
                            ),
                    )
                    .child(rows),
            );
        }
        let is_empty = self.sources.is_empty();
        let count = self.chosen.len();
        let places = self.places(None);
        let with_offers = self.sources.iter().filter(|s| !s.offers.is_empty());
        let has_several = with_offers.count() > 1;
        let has_others = places.iter().any(|p| !self.is_plain(*p));
        v_flex()
            .gap_3()
            .child(help(s::MOVE_HELP, cx))
            .when(is_empty && !self.looking && self.problem.is_none(), |d| {
                d.child(div().text_sm().child(s::NO_LAUNCHERS))
                    .child(help(s::NO_LAUNCHERS_HELP, cx))
            })
            .when(has_several, |d| {
                d.child(
                    h_flex()
                        .justify_between()
                        .child(self.all_box(None, cx).label(s::CHOOSE_ALL))
                        .child(help(s::chosen_of(count, places.len()), cx)),
                )
            })
            .when(has_others, |d| d.child(help(s::NOT_IN_ALL, cx)))
            .when(!is_empty, |d| {
                d.child(
                    div()
                        .id("offers")
                        .max_h(room(window, px(320.), px(400.)))
                        .overflow_y_scroll()
                        .child(list),
                )
            })
            .when(self.looking, |d| {
                d.child(help(s::LOOKING_FOR_LAUNCHERS, cx))
            })
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("other-folder")
                            .outline()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(s::CHOOSE_FOLDER_MENU)
                            .disabled(self.looking)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_folder(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("review")
                            .primary()
                            .label(s::continue_with(count))
                            .disabled(count == 0 || self.looking)
                            .on_click(cx.listener(|this, _, window, cx| this.review(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_item(&self, n: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = |what: &str| SharedString::from(format!("{what}-{n}"));
        let label = |text: &'static str| div().w(px(130.)).flex_none().text_sm().child(text);
        let mut card = v_flex()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_3()
                    .child(label(s::MOVE_NAME))
                    .child(div().flex_1().child(Input::new(&item.name).small())),
            );
        if let Some(version) = &item.version {
            card = card.child(
                h_flex()
                    .gap_3()
                    .child(label(s::MOVE_VERSION))
                    .child(div().flex_1().child(Input::new(version).small())),
            );
        }
        if let Some(Obstacle::Loader { name, is_quilt }) = &item.obstacle {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(s::loader_not_supported(name, *is_quilt)),
            );
            if *is_quilt {
                card = card
                    .child(
                        ButtonGroup::new(id("mods"))
                            .small()
                            .child(
                                Button::new(id("with-fabric"))
                                    .label(s::WITH_FABRIC)
                                    .selected(item.mods == ModsChoice::WithFabric),
                            )
                            .child(
                                Button::new(id("without-mods"))
                                    .label(s::WITHOUT_MODS)
                                    .selected(item.mods == ModsChoice::Without),
                            )
                            .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                                if let Some(&i) = sel.first() {
                                    this.items[n].mods =
                                        [ModsChoice::WithFabric, ModsChoice::Without][i];
                                    this.plan(cx);
                                }
                            })),
                    )
                    .when(item.mods == ModsChoice::WithFabric, |d| {
                        d.child(help(s::WITH_FABRIC_HELP, cx))
                    });
            }
        }
        let plan = match &item.plan {
            None => return card.child(help(s::READING_PROFILES, cx)).into_any_element(),
            Some(Err(problem)) => {
                return card
                    .child(problem_panel(id("plan-problem"), problem, None, cx))
                    .into_any_element();
            }
            Some(Ok(plan)) => plan,
        };
        let mut facts = Vec::new();
        if item.version.is_none() {
            facts.push(format!("Minecraft {}", plan.profile.version));
            facts.push(plan.profile.loader_label());
        }
        facts.push(size_text(plan.needed));
        if let Some(mb) = plan.profile.max_memory_mb {
            facts.push(s::memory_of(mb));
        }
        if let Some(time) = migrate::played_text(&plan.instance) {
            facts.push(s::time_played(&time));
        }
        card = card.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(facts.join("  ·  ")),
        );
        if let Some(packs) = migrate::modpacks_text(plan) {
            card = card.child(help(packs, cx));
        }
        for warning in migrate::warnings(plan) {
            card = card.child(div().text_xs().text_color(theme.warning).child(warning));
        }
        if let Some(check) = item.check.as_ref().filter(|c| !c.is_ok()) {
            card = card.child(check_panel(check, cx));
        }
        let settings = plan.instance.not_taken.iter().map(migrate::not_taken_text);
        let left: Vec<String> = migrate::not_copied_text(plan)
            .into_iter()
            .chain(settings)
            .collect();
        if !left.is_empty() {
            let is_open = item.details;
            card = card
                .child(
                    h_flex().child(
                        Button::new(id("details"))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(match is_open {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            }))
                            .label(s::SHOW_NOT_TAKEN)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.items[n].details = !is_open;
                                cx.notify();
                            })),
                    ),
                )
                .when(is_open, |d| {
                    d.children(left.into_iter().map(|l| {
                        div()
                            .pl_4()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(l)
                    }))
                });
        }
        card.into_any_element()
    }

    fn render_parts(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut bytes = std::collections::BTreeMap::<Part, u64>::new();
        for plan in self.plans() {
            for (part, amount) in plan.survey.amounts() {
                // Without a loader there are none to choose.
                if part != Part::Mods || plan.profile.loader.is_some() {
                    *bytes.entry(part).or_default() += amount.bytes;
                }
            }
        }
        let has_links = self.follow_links || self.plans().any(|p| p.survey.has_links());
        let mut boxes = h_flex().flex_wrap().gap_x_4().gap_y_2();
        for (part, bytes) in bytes {
            boxes = boxes.child(
                Checkbox::new(SharedString::from(format!("part-{}", part.key())))
                    .label(s::part_with_size(part, &size_text(bytes)))
                    .checked(self.parts.contains(&part))
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        match on {
                            true => this.parts.insert(part),
                            false => this.parts.remove(&part),
                        };
                        this.plan(cx);
                    })),
            );
        }
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::WHAT_TO_COPY))
            .child(boxes)
            .when(has_links, |d| {
                d.child(
                    Checkbox::new("follow-links")
                        .label(s::COPY_LINKED)
                        .checked(self.follow_links)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.follow_links = *on;
                            this.plan(cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn render_review(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut cards = v_flex().gap_2();
        for (n, item) in self.items.iter().enumerate() {
            cards = cards.child(self.render_item(n, item, cx));
        }
        let hindrance = self.items.iter().find_map(|i| i.hindrance(cx));
        let has_space = self.has_space();
        let is_ready = hindrance.is_none() && has_space && !self.planning;
        let fits = self
            .items
            .iter()
            .all(|i| i.check.as_ref().is_none_or(VersionCheck::is_ok));
        let free = self.free().map(size_text);
        let needed = s::space_needed(&size_text(self.needed()), free.as_deref());
        let why = match hindrance {
            Some(why) => why,
            None if !has_space => s::NOT_ENOUGH_SPACE.to_owned(),
            None => String::new(),
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .id("items")
                    .max_h(room(window, px(320.), px(340.)))
                    .overflow_y_scroll()
                    .child(cards),
            )
            .child(self.render_parts(cx))
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(match has_space {
                                        true => theme.muted_foreground,
                                        false => theme.danger,
                                    })
                                    .child(needed),
                            )
                            .when(!why.is_empty(), |d| {
                                d.child(div().text_color(theme.warning).child(why))
                            }),
                    )
                    .child(
                        Button::new("move-back")
                            .ghost()
                            .icon(Icon::new(IconName::ChevronLeft))
                            .label(s::BACK)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = Step::Choose;
                                // Answers to come are not for a new choice.
                                this.asked += 1;
                                this.planning = false;
                                this.items.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("move-copy")
                            .map(|b| if fits { b.primary() } else { b.outline() })
                            .icon(Icon::new(IconName::FolderInput))
                            .label(match fits {
                                true => s::COPY_PROFILES,
                                false => s::COPY_ANYWAY,
                            })
                            .loading(self.planning)
                            .disabled(!is_ready)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_job(&self, job: &Entity<Job>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let j = job.read(cx);
        if j.state == JobState::Running {
            let p = j.progress.clone();
            let cancel = j.cancel.clone();
            return v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .text_sm()
                        .child(match p.stage.is_empty() {
                            true => s::MOVE_JOB.to_owned(),
                            false => p.stage.clone(),
                        })
                        .when_some(p.fraction(), |d, f| {
                            d.child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{:.0}%", f * 100.0)),
                            )
                        }),
                )
                .child(
                    Progress::new("move-progress")
                        .value(p.fraction().map_or(0.0, |f| f * 100.0))
                        .loading(p.fraction().is_none()),
                )
                .child(
                    h_flex().justify_end().child(
                        Button::new("cancel-move")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(move |_, _, _| cancel.cancel()),
                    ),
                )
                .into_any_element();
        }

        let mut list = v_flex().gap_3();
        let mut made = Vec::new();
        for (n, o) in self.outcomes.iter().enumerate() {
            let done = match &o.result {
                Ok(d) => d,
                Err(e) if migrate::is_cancelled(e) => {
                    list = list.child(help(s::MOVE_CANCELLED, cx));
                    continue;
                }
                Err(e) => {
                    let mut problem = Problem::from_error(e);
                    problem.causes.insert(0, problem.title);
                    problem.title = s::not_copied(&o.name);
                    let id = format!("move-{n}");
                    list = list.child(problem_panel(id, &problem, None, cx));
                    continue;
                }
            };
            let m = &done.migrated;
            made.push(m.profile.id.clone());
            let mut lines = Vec::new();
            if let Some((path, _)) = m.unreadable.first() {
                let path = path.display().to_string();
                lines.push(s::unreadable_files(m.unreadable.len(), &path));
            }
            if let Some(why) = &m.play_time_lost {
                lines.push(s::play_time_lost(why));
            }
            if let Some(r) = &done.recognised {
                if !r.unknown.is_empty() {
                    lines.push(s::unknown_mods(&r.unknown));
                }
                lines.extend(r.notes.iter().cloned());
            }
            list = list.child(
                v_flex()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(Icon::new(IconName::CircleCheck).text_color(theme.success))
                            .child(s::copied_as(&m.profile.name, m.files, &size_text(m.bytes))),
                    )
                    .children(lines.into_iter().map(|l| div().pl_6().child(help(l, cx)))),
            );
        }
        let done = self.outcomes.iter().filter_map(|o| o.result.as_ref().ok());
        let is_known = done
            .filter_map(|d| d.recognised.as_ref())
            .any(|r| r.known > 0);
        let only = (made.len() == 1).then(|| made[0].clone());
        v_flex()
            .gap_3()
            .child(
                div()
                    .id("outcomes")
                    .max_h(px(400.))
                    .overflow_y_scroll()
                    .child(list),
            )
            .when(is_known, |d| d.child(help(s::UPDATES_BY_FERRITE, cx)))
            .child(
                h_flex().justify_end().child(
                    Button::new("move-done")
                        .primary()
                        .label(match only {
                            Some(_) => s::OPEN_PROFILE,
                            None => s::DONE,
                        })
                        .on_click(move |_, window, cx| {
                            if let Some(id) = &only {
                                AppState::navigate(Route::Profile(id.clone()), cx);
                            }
                            window.close_dialog(cx);
                        }),
                ),
            )
            .into_any_element()
    }
}

fn launcher_name(kind: LauncherKind) -> &'static str {
    kind.name()
}

/// `path` with `~` for the home folder, in which most of them are.
fn short_path(path: &Path) -> String {
    let home = std::env::home_dir();
    match home.and_then(|h| path.strip_prefix(h).ok().map(Path::to_owned)) {
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// The height of a list that would take `most`, in a window where the rest of
/// the dialog needs `rest`: the buttons below it stay on show.
fn room(window: &Window, rest: Pixels, most: Pixels) -> Pixels {
    (window.viewport_size().height - rest).clamp(px(160.), most)
}

impl Render for MigrateView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = match &self.step {
            Step::Choose => self.render_choose(window, cx),
            Step::Review => self.render_review(window, cx),
            Step::Copy(job) => {
                let job = job.clone();
                self.render_job(&job, cx)
            }
        };
        v_flex()
            .gap_3()
            .child(step)
            .when_some(self.problem.clone(), |d, problem| {
                d.child(problem_panel("move-problem", &problem, None, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{wait_for, window_with};

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[gpui::test]
    fn from_a_folder_to_profiles(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("launcher");
        write(
            &root,
            "launcher_profiles.json",
            r#"{"profiles": {
                "a": {"name": "Mine", "type": "custom", "lastVersionId": "1.21.1", "lastUsed": "2025-01-01T00:00:00Z"},
                "b": {"name": "Unknown", "type": "custom", "lastVersionId": "x", "gameDir": "b"}}}"#,
        );
        write(&root, "options.txt", "x");
        write(&root, "saves/w/level.dat", "world");
        write(&root, "b/options.txt", "x");
        let (_dir, view, mut cx) = window_with(&[], cx, |_, cx| MigrateView::new(cx));
        let cx = &mut cx;
        view.update(cx, |v, cx| v.look_in(root, cx));
        wait_for(cx, |cx| !view.read(cx).looking);
        view.read_with(cx, |v, _| {
            assert!(v.problem.is_none());
            // Nobody chose anything yet.
            assert!(v.chosen.is_empty());
        });

        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.chosen.extend([(0, 0), (0, 1)]);
                v.parts.remove(&Part::Worlds);
                v.review(window, cx);
            })
        });
        wait_for(cx, |cx| !view.read(cx).planning);
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                // Only the one that does not say its version is held up.
                assert!(v.items[0].hindrance(cx).is_none());
                let why = v.items[1].hindrance(cx);
                assert_eq!(why.as_deref(), Some(s::VERSION_MISSING));
                v.copy(cx);
                assert!(matches!(v.step, Step::Review));
                let version = v.items[1].version.clone().unwrap();
                version.update(cx, |i, cx| i.set_value("1.20.1", window, cx));
                let name = v.items[1].name.clone();
                name.update(cx, |i, cx| i.set_value("Other", window, cx));
                v.plan(cx);
            })
        });
        wait_for(cx, |cx| !view.read(cx).planning);
        view.update(cx, |v, cx| {
            assert!(v.items[1].hindrance(cx).is_none());
            v.copy(cx);
        });
        wait_for(cx, |cx| !view.read(cx).outcomes.is_empty());
        cx.update(|_, cx| {
            for o in &view.read(cx).outcomes {
                assert!(o.result.is_ok(), "{:?}", o.result);
            }
            let layout =
                ferrite_launcher::Launcher::layout(&AppState::services(cx).launcher()).clone();
            let game = layout.instance_dir("mine");
            assert!(game.join("options.txt").is_file());
            assert!(!game.join("saves").exists());
            assert!(layout.profile_file("other").is_file());
        });
    }

    #[gpui::test]
    fn ticking_all_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let prism = |name: &str, instances: &[(&str, &str)]| {
            let root = dir.path().join(name);
            write(&root, "prismlauncher.cfg", "[General]\n");
            for (name, loader) in instances {
                let one = root.join("instances").join(name);
                write(&one, "instance.cfg", &format!("name={name}\n"));
                let pack = format!(
                    r#"{{"components": [{{"uid": "net.minecraft", "version": "1.20.1"}}{loader}]}}"#
                );
                write(&one, "mmc-pack.json", &pack);
            }
            root
        };
        let forge = r#", {"uid": "net.minecraftforge", "version": "47.2.0"}"#;
        let roots = [
            prism("first", &[("a", ""), ("b", ""), ("c", forge)]),
            prism("second", &[("d", "")]),
            prism("third", &[("e", forge)]),
        ];
        let (_dir, view, mut cx) = window_with(&[], cx, |_, cx| MigrateView::new(cx));
        let cx = &mut cx;
        for root in roots {
            view.update(cx, |v, cx| v.look_in(root, cx));
            wait_for(cx, |cx| !view.read(cx).looking);
        }
        view.update(cx, |v, _| {
            assert!(v.chosen.is_empty());
            let ticked = |v: &MigrateView| [None, Some(0), Some(1), Some(2)].map(|s| v.ticked(s));
            use Ticked::{All, None as Not, OnlyByHand, Some as Part};
            assert_eq!(ticked(v), [Not, Not, Not, OnlyByHand]);
            v.tick_all(Some(0));
            assert_eq!(v.chosen, [(0, 0), (0, 1)].into());
            assert_eq!(ticked(v), [Part, All, Not, OnlyByHand]);
            // One that is ticked by hand stays, and goes with the rest.
            v.chosen.insert((2, 0));
            v.tick_all(None);
            assert_eq!(v.chosen, [(0, 0), (0, 1), (1, 0), (2, 0)].into());
            assert_eq!(ticked(v), [All, All, All, Part]);
            v.tick_all(Some(2));
            assert_eq!(ticked(v), [All, All, All, OnlyByHand]);
            v.chosen.remove(&(0, 1));
            assert_eq!(ticked(v), [Part, Part, All, OnlyByHand]);
            v.tick_all(Some(0));
            v.tick_all(None);
            assert!(v.chosen.is_empty());
        });
    }

    #[gpui::test]
    fn play_time_for_one_that_was_copied_before(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("prism");
        write(&root, "prismlauncher.cfg", "[General]\n");
        let one = "instances/One";
        write(&root, &format!("{one}/instance.cfg"), "name=Mine\n");
        write(
            &root,
            &format!("{one}/mmc-pack.json"),
            r#"{"components": [{"uid": "net.minecraft", "version": "1.21.1"}]}"#,
        );
        write(&root, &format!("{one}/minecraft/options.txt"), "x");
        let (_dir, view, mut cx) = window_with(&[], cx, |_, cx| MigrateView::new(cx));
        let cx = &mut cx;
        cx.update(|_, cx| {
            let launcher = AppState::services(cx).launcher();
            let source = migrate::look_in(&launcher, &root).unwrap();
            let instance = &source.offers[0].instance;
            let choice = MigrateChoice::for_instance(instance);
            launcher
                .migrate(instance, &choice, &CancelToken::new(), &|_| {})
                .unwrap();
        });
        write(
            &root,
            &format!("{one}/instance.cfg"),
            "name=Mine\ntotalTimePlayed=7200\n",
        );
        view.update(cx, |v, cx| v.look_in(root, cx));
        wait_for(cx, |cx| !view.read(cx).looking);
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                assert!(v.sources[0].offers[0].lacks_time);
                v.add_play_time((0, 0), window, cx);
            })
        });
        wait_for(cx, |cx| !view.read(cx).sources[0].offers[0].lacks_time);
        cx.update(|_, cx| {
            assert!(view.read(cx).problem.is_none());
            let launcher = AppState::services(cx).launcher();
            let profile = launcher.profiles().get("mine").unwrap();
            assert_eq!(profile.play_time.before, 7200);
        });
    }
}
