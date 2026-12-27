//! Putting other versions of installed mods in place: the dialog to choose a
//! version from, the two boxes that say which versions there are to choose
//! from, and what is told before more changes than was asked for.

use std::future::Future;
use std::ops::Range;
use std::rc::Rc;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::mods_of;
use ferrite_launcher::{
    Along, InstallPlan, InstalledMod, LauncherError, ModLoader, ModProblem, ModSource, ModUpdate,
    ModVersion, PackRuns, Profile, ShownVersions, Target, Update,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::mod_fix::problem_line;
use super::mods_tab::{plan_panel, start_apply};
use super::problem::problem_panel;
use super::server_tab::{server_key, start_server_apply};
use crate::background;
use crate::icons::IconRequest;
use crate::mod_icons::{ModIcon, ModsOf, dialog_title};
use crate::models::jobs::Job;
use crate::models::updates::{Entry, Item, Preparing};
use crate::rows::rows;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{badge, help};

/// How high a version is in the list, and how many show before they scroll.
/// The half one says that there are more.
const LINE: f32 = 32.;
const LINES: f32 = 8.5;

/// Two boxes for which versions show. What is ticked counts for all mods.
/// `explained` says so below them.
pub fn shown_boxes(explained: bool, cx: &App) -> impl IntoElement {
    let shown = AppState::shown_versions(cx);
    let change = |change: fn(&mut ShownVersions, bool)| {
        move |on: &bool, _: &mut Window, cx: &mut App| {
            let mut shown = AppState::shown_versions(cx);
            change(&mut shown, *on);
            AppState::show_versions(shown, cx);
        }
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_x_4()
                .gap_y_1()
                .flex_wrap()
                .child(
                    Checkbox::new("show-unstable")
                        .label(s::SHOW_UNSTABLE)
                        .checked(shown.unstable())
                        .on_click(change(ShownVersions::set_unstable)),
                )
                .child(
                    Checkbox::new("show-unfit")
                        .label(s::SHOW_UNFIT)
                        .tooltip(s::SHOW_UNFIT_HELP)
                        .checked(shown.unfit)
                        .on_click(change(|shown, on| shown.unfit = on)),
                ),
        )
        .when(explained, |d| d.child(help(s::SHOWN_FOR_ALL, cx)))
}

/// What a version was made for, as `Fabric 1.21.4`.
pub fn made_for(version: &ModVersion) -> String {
    let games = &version.game_versions;
    let mut last: Vec<&str> = games.iter().rev().take(2).map(String::as_str).collect();
    last.reverse();
    let loaders: Vec<String> = version.loaders.iter().map(|l| loader_name(l)).collect();
    let mut text = [loaders.join("/"), last.join(", ")].join(" ");
    if games.len() > 2 {
        text = format!("{text} {}", s::more_games(games.len() - 2));
    }
    text.trim().to_owned()
}

/// Sites give the loaders in small letters.
fn loader_name(loader: &str) -> String {
    match loader.parse::<ModLoader>() {
        Ok(known) => known.name().to_owned(),
        Err(_) => {
            let mut rest = loader.chars();
            let first = rest.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(rest).collect()
        }
    }
}

/// Whether other work keeps the mods of a folder from being changed.
pub fn is_busy(profile: &Profile, runs: PackRuns, cx: &App) -> bool {
    let key = match runs {
        PackRuns::Client => profile.id.clone(),
        PackRuns::Server => server_key(&profile.id),
    };
    AppState::get(cx).jobs.read(cx).profile_busy(&key, cx)
}

/// Carry `plan` out, and show it in the rows of the mods it is about.
pub fn start(profile: &Profile, runs: PackRuns, plan: InstallPlan, cx: &mut App) -> Entity<Job> {
    let to = plan.mods.iter().map(|m| {
        let item = Item::Mod(m.project.source, m.project.id.clone());
        (item, m.version.version_number.clone())
    });
    let to = to.collect();
    let job = match runs {
        PackRuns::Client => start_apply(profile, plan, cx),
        PackRuns::Server => start_server_apply(profile, plan, cx),
    };
    AppState::updates(cx).update(cx, |m, cx| m.work(&profile.id, runs, to, &job, cx));
    job
}

/// Make the update of `item` that was found, after those that are being made.
/// When more changes than that, or something would not fit any more, a dialog
/// says so first.
pub fn update(profile: &Profile, runs: PackRuns, item: Item, window: &mut Window, cx: &mut App) {
    let updates = AppState::updates(cx);
    let entry = updates.read(cx).get(&profile.id, runs);
    if !entry.is_some_and(Entry::has_to_wait) {
        let these = Preparing::Mods(vec![item]);
        return prepare(profile, runs, these, window.window_handle(), cx);
    }
    if entry.is_some_and(|e| e.on_its_way(&item, cx).is_none()) {
        updates.update(cx, |m, cx| {
            m.with(&profile.id, runs, |e| e.waiting.push(item), cx);
        });
    }
}

/// Make all updates that were found.
pub fn update_all(profile: &Profile, runs: PackRuns, window: &mut Window, cx: &mut App) {
    prepare(
        profile,
        runs,
        Preparing::AllMods,
        window.window_handle(),
        cx,
    );
}

/// Make the updates that waited, now that the list was read again.
pub fn go_on(profile: &Profile, runs: PackRuns, window: AnyWindowHandle, cx: &mut App) {
    let updates = AppState::updates(cx);
    let entry = updates.read(cx).get(&profile.id, runs);
    let Some(entry) = entry.filter(|e| !e.waiting.is_empty() && !e.has_to_wait()) else {
        return;
    };
    let these = Preparing::Mods(entry.waiting.clone());
    prepare(profile, runs, these, window, cx);
}

fn prepare(
    profile: &Profile,
    runs: PackRuns,
    what: Preparing,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    let updates = AppState::updates(cx);
    let entry = updates.read(cx).get(&profile.id, runs);
    let Some(entry) = entry.filter(|e| e.preparing.is_none()) else {
        return;
    };
    if is_busy(profile, runs, cx) {
        return;
    }
    let found = entry.found.mods.clone();
    let is_meant = |u: &&Update| match &what {
        Preparing::Mods(some) => some.contains(&Item::of(&u.installed)),
        Preparing::AllMods => ferrite_app::flows::mods::is_downloadable(u),
    };
    let chosen: Vec<Update> = found.iter().filter(is_meant).cloned().collect();
    let title = match chosen.as_slice() {
        [] => String::new(),
        [one] => one.installed.title.clone(),
        more => s::n_mods(more.len()),
    };
    let id = profile.id.clone();
    let nothing = chosen.is_empty();
    updates.update(cx, |m, cx| {
        let prepare = |e: &mut Entry| {
            e.waiting.clear();
            if !nothing {
                e.preparing = Some(what);
                e.fetched = 0.;
                e.problem = None;
            }
        };
        m.with(&id, runs, prepare, cx);
    });
    if nothing {
        return;
    }
    let (tell, told) = async_channel::unbounded();
    let asked = Asked {
        profile: profile.clone(),
        runs,
        title,
        chosen,
        others: found,
        keep: Vec::new(),
    };
    let work = asked.plan(Some(tell), cx);
    let profile = profile.clone();
    cx.spawn({
        let (updates, id) = (updates.clone(), profile.id.clone());
        async move |cx| {
            while let Ok(mut part) = told.recv().await {
                while let Ok(newer) = told.try_recv() {
                    part = newer;
                }
                updates.update(cx, |m, cx| m.with(&id, runs, |e| e.fetched = part, cx));
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let problem = result.as_ref().err().cloned();
            let plain = result.as_ref().is_ok_and(ModUpdate::is_plain);
            updates.update(cx, |m, cx| {
                let done = |e: &mut Entry| {
                    e.preparing = None;
                    e.problem = problem;
                    if !plain {
                        // The user has something to read first.
                        e.waiting.clear();
                    }
                };
                m.with(&profile.id, runs, done, cx);
            });
            let Ok(update) = result else { return };
            if is_busy(&profile, runs, cx) {
                // Other work began meanwhile.
                return;
            }
            if update.is_plain() {
                start(&profile, runs, update.plan, cx);
                return;
            }
            let open =
                |_, window: &mut Window, cx: &mut App| open_review(asked, update, window, cx);
            window.update(cx, open).ok();
        });
    })
    .detach();
}

/// Other versions of some mods, as the user asked for them.
#[derive(Clone)]
pub(super) struct Asked {
    pub profile: Profile,
    pub runs: PackRuns,
    /// What to call the mods.
    pub title: String,
    pub chosen: Vec<Update>,
    /// What is there for the other mods, which may have to be updated along.
    pub others: Vec<Update>,
    /// Those that are to keep the version they have all the same.
    pub keep: Vec<InstalledMod>,
}

impl Asked {
    /// Plan putting the chosen versions in place, off the UI thread.
    /// `fetched` is told how much of them was downloaded.
    fn plan(
        &self,
        fetched: Option<async_channel::Sender<f32>>,
        cx: &App,
    ) -> impl Future<Output = Result<ModUpdate, Problem>> + use<> {
        let (services, asked) = (AppState::services(cx), self.clone());
        let work = background::run(move || -> Result<ModUpdate, LauncherError> {
            let Asked {
                profile,
                runs,
                chosen,
                ..
            } = &asked;
            let launcher = services.launcher_for(profile);
            if let Some(fetched) = &fetched {
                launcher.fetch_mod_changes(*runs, profile, chosen, &|p| {
                    let part = p.downloaded_bytes as f32 / p.total_bytes.max(1) as f32;
                    let _ = fetched.try_send(part.min(1.));
                })?;
            }
            launcher.plan_mod_change(*runs, profile, chosen, &asked.others, &asked.keep)
        });
        async move {
            match work.await {
                Ok(result) => result.map_err(|e| Problem::from_error(&e)),
                Err(e) => Err(Problem::new(e)),
            }
        }
    }
}

/// What a plan does besides what was asked for, and what it breaks. The
/// updates of other mods can be left out, and it follows.
pub(super) struct Review {
    asked: Asked,
    /// The Minecraft version and loader the mods run in.
    here: String,
    update: ModUpdate,
    /// The plan is being made again.
    planning: Option<Task<()>>,
    /// A switch was changed since that began.
    again: bool,
    problem: Option<Problem>,
}

impl Review {
    pub fn new(asked: Asked, here: String, update: ModUpdate) -> Self {
        Self {
            asked,
            here,
            update,
            planning: None,
            again: false,
            problem: None,
        }
    }

    /// The plan, once it is what the switches say.
    pub fn ready(&self) -> Option<&ModUpdate> {
        self.planning.is_none().then_some(&self.update)
    }

    /// Update `other` along, or let it keep the version it has.
    fn take_along(&mut self, other: &InstalledMod, take: bool, cx: &mut Context<Self>) {
        self.asked.keep.retain(|m| m != other);
        if !take {
            self.asked.keep.push(other.clone());
        }
        self.problem = None;
        self.again = self.planning.is_some();
        if !self.again {
            self.plan_again(cx);
        }
        cx.notify();
    }

    /// Two plans at once would get in each other's way in the folder that
    /// they read new files from, so the next one waits for the last.
    fn plan_again(&mut self, cx: &mut Context<Self>) {
        let work = self.asked.plan(None, cx);
        self.planning = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.planning = None;
                if std::mem::take(&mut this.again) {
                    return this.plan_again(cx);
                }
                match result {
                    Ok(update) => this.update = update,
                    Err(problem) => {
                        this.problem = Some(problem);
                        // The switches go back to what the plan does.
                        let left_out = this.update.along.iter().filter(|a| a.left_out);
                        this.asked.keep = left_out.map(|a| a.update.installed.clone()).collect();
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The updates of other mods, each with a switch.
    fn render_along(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let along = &self.update.along;
        if along.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let line = |(i, a): (usize, &Along)| {
            let Update { installed, latest } = &a.update;
            let (title, from) = (&installed.title, &installed.version_number);
            let take = !self.asked.keep.contains(installed);
            let mut text = match take {
                true => s::plan_update(title, from, &latest.version_number),
                false => s::keeps_version(title, from),
            };
            if let Some(by) = a.by.as_ref().filter(|_| take) {
                text = format!("{text} ({})", s::required_by(by));
            }
            let other = installed.clone();
            h_flex()
                .gap_2()
                .items_start()
                .text_sm()
                .child(
                    div().flex_none().mt_0p5().child(
                        Switch::new(("along", i))
                            .small()
                            .checked(take)
                            .tooltip(match take {
                                true => s::KEEP_VERSION,
                                false => s::TAKE_ALONG,
                            })
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.take_along(&other, *on, cx)
                            })),
                    ),
                )
                .child(ModIcon::installed(installed))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!take, |d| d.text_color(muted))
                        .child(text),
                )
        };
        let lines: Vec<_> = along.iter().enumerate().map(line).collect();
        Some(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .child(s::does_not_work_with(&self.asked.title, along.len())),
                )
                .children(lines)
                .child(help(s::ALONG_HELP, cx))
                .into_any_element(),
        )
    }
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rest = self.update.plan.clone();
        let unfit = rest.mods.iter().filter(|m| m.unfit);
        let unfit: Vec<String> = unfit
            .map(|m| format!("{} {}", m.project.title, m.version.version_number))
            .collect();
        // Those with a switch have their own lines.
        rest.mods.retain(|m| {
            let mut along = self.update.along.iter();
            !along.any(|a| m.replaces.as_ref() == Some(&a.update.installed))
        });
        let problems: Vec<&ModProblem> = self.update.problems.iter().collect();
        let of = ModsOf::new(&self.asked.profile, self.asked.runs);
        let along = self.render_along(cx);
        let problem = self.problem.as_ref();
        let problem = problem.map(|p| problem_panel("review", p, Some(&self.asked.profile), cx));
        v_flex()
            .id("review")
            .gap_3()
            .max_h(body_height(window))
            .overflow_y_scroll()
            .when(!unfit.is_empty(), |d| {
                d.child(warning(s::unfit_versions(&unfit, &self.here), cx))
            })
            .child(plan_panel(&rest, &of, cx))
            .children(along)
            .children(problem)
            .children(problem_lines(&problems, &of, cx))
    }
}

fn warning(text: String, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_2()
        .items_start()
        .text_sm()
        .font_medium()
        .child(
            Icon::new(IconName::TriangleAlert)
                .small()
                .mt_0p5()
                .text_color(cx.theme().warning),
        )
        .child(div().flex_1().min_w_0().child(text))
}

/// Why the game may not start once a plan is carried out, if there is
/// anything.
pub fn problem_lines(
    problems: &[&ModProblem],
    of: &ModsOf,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let color = cx.theme().foreground;
    let lines: Vec<_> = problems
        .iter()
        .map(|p| problem_line(p, of, color, cx))
        .collect();
    let heading = (!problems.is_empty()).then(|| warning(s::MAY_NOT_START.into(), cx))?;
    let panel = v_flex().gap_1().text_sm().child(heading);
    Some(panel.children(lines))
}

/// Whether the game can be expected to run with it.
pub fn is_sound(update: &ModUpdate) -> bool {
    let plan = &update.plan;
    update.problems.is_empty() && plan.missing.is_empty() && !plan.mods.iter().any(|m| m.unfit)
}

/// How high what scrolls in a dialog may be, for its buttons to stay in view.
pub fn body_height(window: &Window) -> gpui::Pixels {
    (window.viewport_size().height - px(300.)).clamp(px(140.), px(420.))
}

/// Ask before mods are updated, with what else that does.
fn open_review(asked: Asked, update: ModUpdate, window: &mut Window, cx: &mut App) {
    let name = s::update_mod(&asked.title);
    let icon = match asked.chosen.as_slice() {
        [one] => Some(ModIcon::installed(&one.installed)),
        _ => None,
    };
    let here = target_text(&asked.profile, asked.runs, cx);
    let view = cx.new(|cx| {
        let review = cx.new(|_| Review::new(asked, here, update));
        cx.observe(&review, |_, _, cx| cx.notify()).detach();
        ReviewDialog { review }
    });
    window.open_dialog(cx, move |d, _, _| {
        let d = crate::widgets::enter_for_focused(d);
        match &icon {
            Some(icon) => d.title(dialog_title(icon.clone(), name.clone())),
            None => d.title(name.clone()),
        }
        .w(px(520.))
        .child(view.clone())
    });
}

struct ReviewDialog {
    review: Entity<Review>,
}

impl ReviewDialog {
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let review = self.review.read(cx);
        let Some(update) = review.ready() else {
            return;
        };
        let (plan, asked) = (update.plan.clone(), review.asked.clone());
        window.close_dialog(cx);
        start(&asked.profile, asked.runs, plan, cx);
    }
}

impl Render for ReviewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let review = self.review.read(cx);
        let sound = is_sound(&review.update);
        let planning = review.ready().is_none();
        v_flex().gap_3().child(self.review.clone()).child(
            h_flex().justify_end().gap_2().child(cancel_button()).child(
                Button::new("update-mod")
                    .label(if sound { s::UPDATE } else { s::UPDATE_ANYWAY })
                    .map(|b| if sound { b.primary() } else { b.outline() })
                    .loading(planning)
                    .disabled(planning)
                    .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx))),
            ),
        )
    }
}

pub(super) fn cancel_button() -> Button {
    Button::new("change-cancel")
        .ghost()
        .label(s::CANCEL)
        .on_click(|_, window, cx| window.close_dialog(cx))
}

/// The Minecraft version and loader of a folder, as `Fabric 1.21.1`.
pub(super) fn target_text(profile: &Profile, runs: PackRuns, cx: &App) -> String {
    let updates = AppState::updates(cx);
    let target = updates.read(cx).target(&profile.id, runs);
    target.map(|t| t.to_string()).unwrap_or_default()
}

type Told = Rc<dyn Fn(ModVersion, &mut Window, &mut App)>;

/// What is done with the version that is chosen.
pub enum Then {
    /// It takes the place of the installed one.
    Change,
    /// This is told.
    Tell(Told),
}

/// The mod whose version is chosen.
#[derive(Clone)]
pub struct Subject {
    pub source: ModSource,
    pub project_id: String,
    pub title: String,
    /// The id of the version to begin with. The newest one otherwise.
    pub chosen: Option<String>,
    pub installed: Option<InstalledMod>,
    pub icon: Option<IconRequest>,
}

impl Subject {
    pub fn installed(m: &InstalledMod) -> Self {
        Self {
            source: m.source,
            project_id: m.project_id.clone(),
            title: m.title.clone(),
            chosen: None,
            installed: Some(m.clone()),
            icon: IconRequest::from_url(m.icon_url.as_deref()),
        }
    }
}

/// The dialog to choose a version of a mod.
pub fn open_versions(
    profile: &Profile,
    runs: PackRuns,
    subject: Subject,
    then: Then,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match then {
        Then::Change => s::change_version_of(&subject.title),
        Then::Tell(_) => s::choose_version_of(&subject.title),
    };
    let icon = match &subject.installed {
        Some(m) => ModIcon::installed(m),
        None => ModIcon::new(&subject.title, subject.icon.clone()),
    };
    let icon = icon.or_of(&ModsOf::new(profile, runs));
    let view = cx.new(|cx| VersionsView::new(profile.clone(), runs, subject, then, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(dialog_title(icon.clone(), title.clone()))
            .w(px(600.))
            .child(view.clone())
    });
}

struct VersionsView {
    profile: Profile,
    runs: PackRuns,
    subject: Subject,
    then: Then,
    target: Option<Target>,
    /// Newest first.
    versions: Vec<ModVersion>,
    /// Whether those for other games are among them; `None` before any are
    /// there.
    has_all: Option<bool>,
    loading: Option<bool>,
    /// The id of the version that was clicked.
    selected: Option<String>,
    planning: bool,
    review: Option<Entity<Review>>,
    problem: Option<Problem>,
}

impl VersionsView {
    fn new(
        profile: Profile,
        runs: PackRuns,
        subject: Subject,
        then: Then,
        cx: &mut Context<Self>,
    ) -> Self {
        // The boxes count for every mod, and may be ticked elsewhere.
        cx.observe_global::<AppState>(|this, cx| this.load(cx))
            .detach();
        let mut this = Self {
            profile,
            runs,
            selected: subject.chosen.clone(),
            subject,
            then,
            target: None,
            versions: Vec::new(),
            has_all: None,
            loading: None,
            planning: false,
            review: None,
            problem: None,
        };
        this.load(cx);
        this
    }

    /// Get the versions, unless they are there or on their way.
    fn load(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let all = AppState::shown_versions(cx).unfit;
        let enough = |have: Option<bool>| have.is_some_and(|have| have || !all);
        if enough(self.has_all) || enough(self.loading) {
            return;
        }
        self.loading = Some(all);
        self.problem = None;
        let (services, profile, runs) = (AppState::services(cx), self.profile.clone(), self.runs);
        let (source, id) = (self.subject.source, self.subject.project_id.clone());
        type Loaded = (Target, Vec<ModVersion>);
        let work = background::run(move || -> Result<Loaded, LauncherError> {
            let mods = mods_of(&services.launcher_for(&profile), &profile, runs)?;
            let versions = mods.versions_of(source, &id, all)?;
            Ok((mods.target().clone(), versions))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if this.loading != Some(all) {
                    // More are on their way.
                    return;
                }
                this.loading = None;
                match result {
                    Ok(Ok((target, versions))) => {
                        this.target = Some(target);
                        this.versions = versions;
                        this.has_all = Some(all);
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

    fn is_installed(&self, v: &ModVersion) -> bool {
        let installed = self.subject.installed.as_ref();
        installed.is_some_and(|m| m.version_id == v.id)
    }

    /// Those to choose from, with the installed one in any case.
    fn shown(&self, cx: &App) -> Vec<&ModVersion> {
        let Some(target) = &self.target else {
            return Vec::new();
        };
        let shown = AppState::shown_versions(cx);
        let shows = |v: &&ModVersion| shown.shows(v, target) || self.is_installed(v);
        self.versions.iter().filter(shows).collect()
    }

    fn newest(&self, cx: &App) -> Option<&ModVersion> {
        let shown = AppState::shown_versions(cx);
        shown.newest(&self.versions, self.target.as_ref()?)
    }

    /// The one that is clicked, as long as it shows, or the newest.
    fn current(&self, cx: &App) -> Option<&ModVersion> {
        let clicked = self.selected.as_ref()?;
        let shown = self.shown(cx);
        shown.into_iter().find(|v| v.id == *clicked)
    }

    fn selection(&self, cx: &App) -> Option<ModVersion> {
        self.current(cx).or_else(|| self.newest(cx)).cloned()
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self.selection(cx) else {
            return;
        };
        let installed = match (&self.then, &self.subject.installed) {
            (Then::Tell(tell), _) => {
                let tell = tell.clone();
                window.close_dialog(cx);
                return tell(version, window, cx);
            }
            (Then::Change, Some(m)) => m.clone(),
            (Then::Change, None) => return,
        };
        let updates = AppState::updates(cx);
        let others = updates.read(cx).get(&self.profile.id, self.runs);
        let others = others.map(|e| e.found.mods.clone()).unwrap_or_default();
        let chosen = vec![Update {
            installed,
            latest: version,
        }];
        let asked = Asked {
            profile: self.profile.clone(),
            runs: self.runs,
            title: self.subject.title.clone(),
            chosen,
            others,
            keep: Vec::new(),
        };
        let work = asked.plan(None, cx);
        self.planning = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.planning = false;
                match result {
                    Ok(update) if update.is_plain() => this.go(update, window, cx),
                    Ok(update) => {
                        let here = this.target.as_ref().map(Target::to_string);
                        let here = here.unwrap_or_default();
                        let review = cx.new(|_| Review::new(asked, here, update));
                        cx.observe(&review, |_, _, cx| cx.notify()).detach();
                        this.review = Some(review);
                    }
                    Err(problem) => this.problem = Some(problem),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn go(&mut self, update: ModUpdate, window: &mut Window, cx: &mut Context<Self>) {
        if is_busy(&self.profile, self.runs, cx) {
            self.problem = Some(Problem::new(s::MODS_LOCKED));
            return;
        }
        window.close_dialog(cx);
        start(&self.profile, self.runs, update.plan, cx);
    }

    fn lines(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let current = self.selection(cx).map(|v| v.id);
        let newest = self.newest(cx).map(|v| v.id.clone());
        let shown = self.shown(cx);
        let line = |(i, v): (usize, &&ModVersion)| {
            let is_current = current.as_ref() == Some(&v.id);
            let fits = self.target.as_ref().is_none_or(|t| v.supports(t));
            let id = v.id.clone();
            let date = v.published.get(..10).unwrap_or(&v.published).to_owned();
            let manual = v.file.url.is_none();
            let mut badges = Vec::new();
            if self.is_installed(v) {
                badges.push(badge(s::VERSION_INSTALLED, theme.primary));
            }
            if newest.as_ref() == Some(&v.id) {
                badges.push(badge(s::VERSION_NEWEST, theme.success));
            }
            if !v.channel.is_release() {
                badges.push(badge(v.channel.key(), theme.warning));
            }
            if !fits {
                let text = s::made_for(&made_for(v));
                badges.push(badge(text, theme.danger).max_w(px(210.)).truncate());
            }
            if manual {
                badges.push(badge(s::MANUAL_DOWNLOAD_ONLY, theme.muted_foreground));
            }
            h_flex()
                .id(("version", i))
                .h(px(LINE))
                .w_full()
                .gap_2()
                .pl_2()
                // Room for the scrollbar, which lies on top.
                .pr_4()
                .text_sm()
                .cursor_pointer()
                .rounded(theme.radius)
                .map(|d| match is_current {
                    true => d.bg(theme.accent),
                    false => d.hover(|d| d.bg(theme.secondary)),
                })
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .when(is_current, |d| d.child(Icon::new(IconName::Check).small())),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(is_current, |d| d.font_medium())
                        .child(v.version_number.clone()),
                )
                .children(badges)
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(date),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(id.clone());
                    this.problem = None;
                    cx.notify();
                }))
                .into_any_element()
        };
        let in_view = shown.iter().enumerate().skip(range.start).take(range.len());
        in_view.map(line).collect()
    }

    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let n = self.shown(cx).len();
        let height = body_height(window).min(px(LINE * LINES));
        if n == 0 {
            let text = match (self.loading, &self.problem) {
                (Some(_), _) => s::VERSIONS_LOADING,
                (None, Some(_)) => s::VERSIONS_NOT_LOADED,
                (None, None) => s::NO_VERSION_SHOWS,
            };
            return div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element();
        }
        let build = cx.processor(|this, range: Range<usize>, _, cx| this.lines(range, cx));
        v_flex()
            .h(px(LINE * n as f32).min(height))
            .overflow_y_scrollbar()
            .id("versions")
            .child(rows(n, px(LINE), build))
            .into_any_element()
    }
}

impl Render for VersionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = is_busy(&self.profile, self.runs, cx);
        let theme = cx.theme().clone();
        let problem = self.problem.clone();
        let problem = problem
            .map(|p| problem_panel("versions", &p, Some(&self.profile), cx).into_any_element());
        if let Some(view) = &self.review {
            let review = view.read(cx);
            let sound = is_sound(&review.update);
            let planning = review.ready().is_none();
            return v_flex()
                .gap_3()
                .child(view.clone())
                .children(problem)
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("back-to-versions")
                                .ghost()
                                .icon(Icon::new(IconName::ChevronLeft))
                                .label(s::BACK)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.review = None;
                                    this.problem = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("change-anyway")
                                .label(if sound { s::CHANGE } else { s::CHANGE_ANYWAY })
                                .map(|b| if sound { b.primary() } else { b.outline() })
                                .loading(planning)
                                .disabled(busy || planning)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let review = this.review.as_ref();
                                    let update = review.and_then(|r| r.read(cx).ready().cloned());
                                    if let Some(update) = update {
                                        this.go(update, window, cx);
                                    }
                                })),
                        ),
                );
        }
        let selection = self.selection(cx);
        let same = selection.as_ref().is_some_and(|v| self.is_installed(v));
        let manual = selection.as_ref().is_some_and(|v| v.file.url.is_none());
        let change = matches!(self.then, Then::Change);
        let label = match &selection {
            Some(v) if change && !same => s::change_to(&v.version_number),
            _ if change => s::CHANGE_VERSION.to_owned(),
            _ => s::USE_THIS_VERSION.to_owned(),
        };
        v_flex()
            .gap_3()
            .child(shown_boxes(true, cx))
            .child(
                div()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .p_1()
                    .child(self.render_list(window, cx)),
            )
            .children(problem)
            .when(busy && change, |d| {
                let locked = div().text_xs().text_color(theme.warning);
                d.child(locked.child(s::MODS_LOCKED))
            })
            .child(
                h_flex().justify_end().gap_2().child(cancel_button()).child(
                    Button::new("take-version")
                        .primary()
                        .label(label)
                        .loading(self.planning)
                        .disabled(
                            selection.is_none()
                                || self.planning
                                || (change && (same || busy || manual)),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use ferrite_launcher::{LoaderSetting, ModLoader};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use serde_json::{Value, json};

    use super::*;
    use crate::models::updates::Entry;
    use crate::state::testing::{MODRINTH, wait_for, window_with_net};
    use crate::views::mods_tab::ModsTab;

    /// Version `n` of the mod `id`, which requires the mods `needs`. The
    /// third is a beta, and the fourth for another Minecraft version.
    pub fn version(id: &str, n: usize, needs: &[&str]) -> Value {
        let need = |p: &&str| json!({"project_id": p, "dependency_type": "required"});
        json!({
            "id": format!("{id}{n}"), "project_id": id, "name": id, "version_number": n.to_string(),
            "version_type": if n == 3 { "beta" } else { "release" },
            "game_versions": [if n == 4 { "1.21.4" } else { "1.21.1" }], "loaders": ["fabric"],
            "date_published": format!("2024-01-0{n}T00:00:00Z"),
            "files": [{"url": format!("{MODRINTH}/{id}-{n}.jar"), "filename": format!("{id}-{n}.jar"),
                "primary": true, "size": 3, "hashes": {}}],
            "dependencies": needs.iter().map(need).collect::<Vec<_>>(),
        })
    }

    pub fn serve(net: &MemoryTransport, id: &str, versions: &[Value]) {
        let project = json!({"id": id, "slug": id, "title": id, "description": "",
            "downloads": 1, "project_type": "mod"});
        let project = project.to_string();
        net.route(&format!("{MODRINTH}/project/{id}"), 200, project);
        let fits = |v: &&Value| v["game_versions"][0] == "1.21.1";
        let fitting: Vec<&Value> = versions.iter().filter(fits).collect();
        let query = "loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D";
        let url = format!("{MODRINTH}/project/{id}/version?{query}");
        net.route(&url, 200, json!(fitting).to_string());
        let url = format!("{MODRINTH}/project/{id}/version");
        net.route(&url, 200, json!(versions).to_string());
        for n in 1..=versions.len() {
            net.route(&format!("{MODRINTH}/{id}-{n}.jar"), 200, "jar");
        }
    }

    pub fn jars(game: &Path) -> Vec<String> {
        let names = fs::read_dir(game.join("mods")).unwrap();
        let mut names: Vec<String> = names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The Mods tab of the profile `p`, which has version 1 of the mods
    /// `ids`.
    pub fn tab(
        net: MemoryTransport,
        ids: &[&str],
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<ModsTab>, VisualTestContext) {
        let client = Client::new(Arc::new(net));
        let (dir, tab, mut cx) = window_with_net(&["P"], client, cx, |window, cx| {
            let services = AppState::services(cx);
            let mut p = services.profiles().get("p").unwrap();
            p.loader = Some(LoaderSetting {
                kind: ModLoader::Fabric,
                version: None,
            });
            services.profiles().save(&p).unwrap();
            let mods = services.launcher_for(&p).mods(&p).unwrap();
            let entry = |id: &&str| {
                json!({"source": "modrinth", "project_id": id, "title": id,
                    "version_id": format!("{id}1"), "version_number": "1", "channel": "release",
                    "file_name": format!("{id}-1.jar"), "explicit": true,
                    "target": {"game_version": "1.21.1", "loader": "fabric"}})
            };
            let entries: Vec<Value> = ids.iter().map(entry).collect();
            let manifest = json!({"schema": 1, "mods": entries});
            mods.save_manifest(&serde_json::from_value(manifest).unwrap())
                .unwrap();
            fs::create_dir_all(mods.mods_dir()).unwrap();
            for id in ids {
                fs::write(mods.mods_dir().join(format!("{id}-1.jar")), "old").unwrap();
            }
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.put(p.clone(), cx));
            ModsTab::new(&p, window, cx)
        });
        // Without mods nothing is asked.
        wait_for(&mut cx, |cx| match ids {
            [] => !tab.read(cx).is_working(cx),
            _ => entry(cx, |e| e.is_some_and(Entry::has_answer)),
        });
        (dir, tab, cx)
    }

    fn entry<R>(cx: &App, look: impl FnOnce(Option<&Entry>) -> R) -> R {
        look(AppState::updates(cx).read(cx).get("p", PackRuns::Client))
    }

    /// What is on offer, as `a 2`.
    fn offered(cx: &App) -> Vec<String> {
        let name = |u: &Update| format!("{} {}", u.installed.title, u.latest.version_number);
        entry(cx, |e| e.unwrap().found.mods.iter().map(name).collect())
    }

    pub fn profile(cx: &App) -> Profile {
        let services = AppState::services(cx);
        services.profiles().get("p").unwrap()
    }

    fn installed(cx: &App, id: &str) -> InstalledMod {
        entry(cx, |e| {
            let there = e.unwrap().installed(ModSource::Modrinth, id);
            there.unwrap().clone()
        })
    }

    /// Nothing is going on, and the list was read since.
    fn settled(tab: &Entity<ModsTab>, cx: &App) -> bool {
        let quiet = |e: &Entry| !e.has_to_wait() && e.waiting.is_empty();
        entry(cx, |e| quiet(e.unwrap())) && !tab.read(cx).is_working(cx)
    }

    fn item(id: &str) -> Item {
        Item::Mod(ModSource::Modrinth, id.to_owned())
    }

    /// Click on the newer version of a mod.
    fn update_one(id: &str, cx: &mut VisualTestContext) {
        cx.update(|w, cx| update(&profile(cx), PackRuns::Client, item(id), w, cx));
    }

    /// How much of the new version of a mod is there.
    fn on_its_way(cx: &App, id: &str) -> Option<f32> {
        entry(cx, |e| e.unwrap().on_its_way(&item(id), cx)).map(|w| w.part)
    }

    pub fn game(cx: &App) -> std::path::PathBuf {
        let services = AppState::services(cx);
        services.launcher().layout().instance_dir("p")
    }

    #[gpui::test]
    fn one_mod_is_updated_and_the_others_stay_on_offer(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        for id in ["a", "b"] {
            serve(&net, id, &[version(id, 1, &[]), version(id, 2, &[])]);
        }
        serve(&net, "c", &[version("c", 1, &[]), version("c", 2, &["d"])]);
        serve(&net, "d", &[version("d", 1, &[])]);
        // What is newer is found without asking for it.
        let (_dir, tab, mut cx) = tab(net, &["a", "b", "c"], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        cx.update(|_, cx| {
            assert_eq!(offered(cx), ["a 2", "b 2", "c 2"]);
            entry(cx, |e| assert!(!e.unwrap().open));
        });

        // One click is enough for a mod that changes nothing else.
        update_one("a", cx);
        cx.update(|_, cx| assert_eq!(on_its_way(cx, "a"), Some(0.)));
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx).len() == 2);
        assert_eq!(jars(&game), ["a-2.jar", "b-1.jar", "c-1.jar"]);
        cx.update(|_, cx| {
            assert_eq!(offered(cx), ["b 2", "c 2"]);
            assert_eq!(on_its_way(cx, "a"), None);
            // The row shows that for a while.
            let was = |id| entry(cx, |e| e.unwrap().just_changed(&item(id)).cloned());
            assert_eq!(
                was("a").map(|c| (c.from, c.from_below)),
                Some(("1".into(), true))
            );
            assert!(was("b").is_none());
        });
        assert!(!cx.update(gpui_component::WindowExt::has_active_dialog));

        // This one brings another mod, so it asks first.
        update_one("c", cx);
        wait_for(cx, |cx| settled(&tab, cx));
        assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
        assert_eq!(jars(&game), ["a-2.jar", "b-1.jar", "c-1.jar"]);

        // A mod that is gone is no more on offer.
        cx.update(|_, cx| {
            let p = profile(cx);
            let services = AppState::services(cx);
            let mods = services.launcher_for(&p).mods(&p).unwrap();
            mods.remove("b", None, false, false).unwrap();
            tab.update(cx, |t, cx| t.reload(cx));
        });
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx).len() == 1);
        cx.update(|_, cx| assert_eq!(offered(cx), ["c 2"]));
    }

    #[gpui::test]
    fn clicks_in_a_row_are_done_one_after_the_other(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        for id in ["a", "b"] {
            serve(&net, id, &[version(id, 1, &[]), version(id, 2, &[])]);
        }
        let mut c = version("c", 2, &[]);
        c["files"][0]["hashes"] = json!({"sha1": "0".repeat(40)});
        serve(&net, "c", &[version("c", 1, &[]), c]);
        net.route(&format!("{MODRINTH}/c-2.jar"), 404, "");
        let (_dir, tab, mut cx) = tab(net, &["a", "b", "c"], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        update_one("a", cx);
        update_one("b", cx);
        update_one("b", cx);
        cx.update(|_, cx| {
            let ways = ["a", "b", "c"].map(|id| on_its_way(cx, id));
            assert_eq!(ways, [Some(0.), Some(0.), None]);
            entry(cx, |e| assert_eq!(e.unwrap().waiting, [item("b")]));
        });
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx) == ["c 2"]);
        assert_eq!(jars(&game), ["a-2.jar", "b-2.jar", "c-1.jar"]);

        // One that fails is on offer again, and the list says why.
        update_one("c", cx);
        wait_for(cx, |cx| settled(&tab, cx));
        cx.update(|_, cx| {
            assert_eq!(
                (offered(cx), on_its_way(cx, "c")),
                (vec!["c 2".into()], None)
            );
            entry(cx, |e| assert!(e.unwrap().problem.is_some()));
        });
        assert_eq!(jars(&game), ["a-2.jar", "b-2.jar", "c-1.jar"]);
    }

    #[gpui::test]
    fn what_is_on_offer_follows_the_boxes_and_the_choice(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        let all = |id: &str| [1, 2, 3, 4].map(|n| version(id, n, &[]));
        serve(&net, "a", &all("a"));
        serve(&net, "b", &all("b"));
        let (dir, tab, mut cx) = tab(net, &["a", "b"], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        cx.update(|_, cx| assert_eq!(offered(cx), ["a 2", "b 2"]));

        // Betas count too now, for every mod and after a restart.
        let mut shown = ShownVersions::default();
        shown.set_unstable(true);
        cx.update(|_, cx| AppState::show_versions(shown, cx));
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx)[0] == "a 3");
        cx.update(|_, cx| assert_eq!(offered(cx), ["a 3", "b 3"]));
        let saved = ferrite_app::AppSettings::load(dir.path()).unwrap();
        assert_eq!(saved.shown_versions, shown);

        // The user would rather have version 2 of one of them.
        cx.update(|window, cx| {
            let p = profile(cx);
            let launcher = AppState::services(cx).launcher_for(&p);
            let versions = mods_of(&launcher, &p, PackRuns::Client).unwrap();
            let versions = versions.versions_of(ModSource::Modrinth, "a", false);
            let two = versions
                .unwrap()
                .iter()
                .find(|v| v.id == "a2")
                .unwrap()
                .clone();
            let updates = AppState::updates(cx);
            let a = installed(cx, "a");
            updates.update(cx, |m, cx| m.choose("p", PackRuns::Client, &a, two, cx));
            assert_eq!(offered(cx), ["a 2", "b 3"]);
            update_all(&profile(cx), PackRuns::Client, window, cx);
        });
        wait_for(cx, |cx| {
            settled(&tab, cx) && installed(cx, "b").version_number == "3"
        });
        assert_eq!(jars(&game), ["a-2.jar", "b-3.jar"]);
        // The newest one is still there to have.
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx) == ["a 3"]);

        // A version for another game shows only with its box ticked, and is
        // not put in place without a word.
        shown.unfit = true;
        cx.update(|_, cx| AppState::show_versions(shown, cx));
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx) == ["a 4", "b 4"]);
        update_one("a", cx);
        wait_for(cx, |cx| settled(&tab, cx));
        assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
        assert_eq!(jars(&game), ["a-2.jar", "b-3.jar"]);
    }

    #[gpui::test]
    fn an_older_version_is_chosen_from_the_list(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        serve(&net, "a", &[1, 2, 3, 4].map(|n| version("a", n, &[])));
        let (_dir, tab, mut cx) = tab(net, &["a"], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        let open = |cx: &mut VisualTestContext| {
            let view = cx.update(|_, cx| {
                let subject = Subject::installed(&installed(cx, "a"));
                let (p, then) = (profile(cx), Then::Change);
                cx.new(|cx| VersionsView::new(p, PackRuns::Client, subject, then, cx))
            });
            wait_for(cx, |cx| view.read(cx).loading.is_none());
            view
        };
        let numbers = |view: &Entity<VersionsView>, cx: &App| -> Vec<String> {
            let shown = view.read(cx).shown(cx);
            shown.iter().map(|v| v.version_number.clone()).collect()
        };
        let view = open(cx);
        cx.update(|window, cx| {
            // The newest that shows is the one to begin with.
            assert_eq!(numbers(&view, cx), ["2", "1"]);
            let chosen = view.read(cx).selection(cx).unwrap();
            assert_eq!(chosen.version_number, "2");
            view.update(cx, |v, cx| v.accept(window, cx));
        });
        wait_for(cx, |cx| {
            settled(&tab, cx) && installed(cx, "a").version_number == "2"
        });
        assert_eq!(jars(&game), ["a-2.jar"]);

        // And back again.
        let view = open(cx);
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.selected = Some("a1".into());
                v.accept(window, cx);
            });
        });
        wait_for(cx, |cx| {
            settled(&tab, cx) && installed(cx, "a").version_number == "1"
        });
        assert_eq!(jars(&game), ["a-1.jar"]);

        // The boxes bring the others into the open list.
        let view = open(cx);
        let mut shown = ShownVersions::default();
        shown.set_unstable(true);
        cx.update(|_, cx| AppState::show_versions(shown, cx));
        cx.update(|_, cx| assert_eq!(numbers(&view, cx), ["3", "2", "1"]));
        shown.unfit = true;
        cx.update(|_, cx| AppState::show_versions(shown, cx));
        wait_for(cx, |cx| numbers(&view, cx) == ["4", "3", "2", "1"]);

        // One for another Minecraft version is told about first.
        cx.update(|window, cx| view.update(cx, |v, cx| v.accept(window, cx)));
        wait_for(cx, |cx| !view.read(cx).planning);
        view.read_with(cx, |v, cx| {
            assert!(v.problem.is_none(), "{:?}", v.problem);
            assert!(v.review.as_ref().unwrap().read(cx).update.plan.mods[0].unfit);
        });
        assert_eq!(jars(&game), ["a-1.jar"]);
    }

    /// Version `n` of the mod `id`, whose jar says `relations` itself.
    fn real_jar(id: &str, n: usize, relations: Value) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("fabric.mod.json", options).unwrap();
        let mut meta = json!({"schemaVersion": 1, "id": id, "version": n.to_string()});
        let all = meta.as_object_mut().unwrap();
        all.extend(relations.as_object().unwrap().clone());
        std::io::Write::write_all(&mut zip, meta.to_string().as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[gpui::test]
    fn the_update_of_another_mod_can_be_left_out(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        // `a` needs the new `b`, which does not go with `c`.
        let new = [
            ("a", json!({"depends": {"b": ">=2"}})),
            ("b", json!({"breaks": {"c": "*"}})),
        ];
        for (id, relations) in new {
            let jar = real_jar(id, 2, relations);
            let mut newer = version(id, 2, &[]);
            newer["files"][0]["size"] = json!(jar.len());
            serve(&net, id, &[version(id, 1, &[]), newer]);
            net.route(&format!("{MODRINTH}/{id}-2.jar"), 200, jar);
        }
        serve(&net, "c", &[version("c", 1, &[])]);
        let (_dir, tab, mut cx) = tab(net, &["a", "b", "c"], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        for id in ["a", "b", "c"] {
            let jar = real_jar(id, 1, json!({}));
            fs::write(game.join("mods").join(format!("{id}-1.jar")), jar).unwrap();
        }
        let (asked, update) = cx.update(|_, cx| {
            let others = entry(cx, |e| e.unwrap().found.mods.clone());
            let asked = Asked {
                profile: profile(cx),
                runs: PackRuns::Client,
                title: "a".into(),
                chosen: others[..1].to_vec(),
                others,
                keep: Vec::new(),
            };
            let launcher = AppState::services(cx).launcher_for(&asked.profile);
            let (chosen, others) = (&asked.chosen, &asked.others);
            let update = launcher.plan_mod_change(asked.runs, &asked.profile, chosen, others, &[]);
            (asked, update.unwrap())
        });
        let view = cx.update(|_, cx| {
            let review = cx.new(|_| Review::new(asked, String::new(), update));
            cx.new(|_| ReviewDialog { review })
        });
        let review = view.read_with(cx, |v, _| v.review.clone());
        // What is updated, and who has a problem then.
        let now = |cx: &mut VisualTestContext| {
            review.read_with(cx, |r, _| {
                let mods = r.update.plan.mods.iter();
                let mods: Vec<String> = mods.map(|m| m.project.title.clone()).collect();
                let whose = r.update.problems.iter().map(|p| p.file.clone());
                (mods.join(" "), whose.collect::<Vec<_>>().join(" "))
            })
        };
        let switch = |on: bool, cx: &mut VisualTestContext| {
            review.update(cx, |r, cx| {
                let other = r.update.along[0].update.installed.clone();
                r.take_along(&other, on, cx);
                assert!(r.ready().is_none(), "the plan is an old one");
            });
        };
        let ready = |cx: &App| review.read(cx).ready().is_some();
        assert_eq!(now(cx), ("a b".into(), "b-2.jar".into()));

        switch(false, cx);
        // Nothing can be started before the plan follows.
        cx.update(|window, cx| view.update(cx, |v, cx| v.accept(window, cx)));
        wait_for(cx, ready);
        assert_eq!(jars(&game), ["a-1.jar", "b-1.jar", "c-1.jar"]);
        assert_eq!(now(cx), ("a".into(), "a-2.jar".into()));
        review.read_with(cx, |r, _| {
            assert!(r.update.along[0].left_out, "it can be switched on again");
        });

        // Only the last of several clicks counts.
        switch(true, cx);
        switch(false, cx);
        switch(true, cx);
        wait_for(cx, ready);
        assert_eq!(now(cx), ("a b".into(), "b-2.jar".into()));

        switch(false, cx);
        wait_for(cx, ready);
        cx.update(|window, cx| view.update(cx, |v, cx| v.accept(window, cx)));
        wait_for(cx, |cx| settled(&tab, cx) && offered(cx) == ["b 2"]);
        assert_eq!(jars(&game), ["a-2.jar", "b-1.jar", "c-1.jar"], "b stays on");
    }
}
