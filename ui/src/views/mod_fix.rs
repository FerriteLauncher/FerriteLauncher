//! What the mods check found, with buttons beside each finding that settle
//! it: another version of either mod, the newest that fits or one that the
//! user chooses, a mod that is missing, one that is off, and so on.

use std::rc::Rc;

use ferrite_app::Problem;
use ferrite_app::flows::fixes::{self, Switched};
use ferrite_app::jobs::JobId;
use ferrite_launcher::{
    CheckFix, FixPlan, InstallPlan, Launcher, LauncherError, ModCheckReport, ModIssue, ModProblem,
    ModVersion, NoFix, PackRuns, Profile, ProfileTab, Severity, Update,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, ClickEvent, Context, Entity, FontWeight,
    HighlightStyle, Hsla, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::installed_mods::{About, Act, Look, Say, affected, ask, switch_title, these};
use super::mod_change::{self, Asked, Review, Subject, Then, is_busy, is_sound, target_text};
use super::play::start_install;
use super::server_tab::install_server;
use crate::background;
use crate::icons::IconRequest;
use crate::mod_icons::{IN_TEXT, ModIcon, ModsOf, button_with, dialog_title};
use crate::models::checks::{Entry, Fixing, ModsChanged};
use crate::models::jobs::{Job, JobState};
use crate::state::AppState;
use crate::strings as s;

/// Findings that show with their buttons. More would make the list slow, and
/// one fix often settles many.
const MOST: usize = 40;

/// Where a report is from.
#[derive(Clone)]
pub struct Place {
    pub profile: Profile,
    pub runs: PackRuns,
    /// The job whose check found it.
    pub job: Option<JobId>,
}

impl Place {
    pub fn new(profile: &Profile, runs: PackRuns, job: Option<JobId>) -> Self {
        Self {
            profile: profile.clone(),
            runs,
            job,
        }
    }

    /// The report of a job, or what is left of it by now.
    pub fn now<'a>(&self, report: &'a ModCheckReport, cx: &'a App) -> &'a ModCheckReport {
        let checks = AppState::get(cx).checks.read(cx);
        let now = self
            .job
            .and_then(|job| checks.of_job(&self.profile.id, self.runs, job));
        now.unwrap_or(report)
    }

    fn entry<'a>(&self, cx: &'a App) -> Option<&'a Entry> {
        let checks = AppState::get(cx).checks.read(cx);
        checks.get(&self.profile.id, self.runs)
    }

    fn with(&self, change: impl FnOnce(&mut Entry), cx: &mut App) {
        let (id, runs) = (&self.profile.id, self.runs);
        AppState::checks(cx).update(cx, |m, cx| m.with(id, runs, change, cx));
    }

    /// The server has most mods from the profile.
    fn is_busy(&self, cx: &App) -> bool {
        is_busy(&self.profile, PackRuns::Client, cx) || is_busy(&self.profile, self.runs, cx)
    }

    fn mods(&self) -> ModsOf {
        ModsOf::new(&self.profile, self.runs)
    }

    /// What the mod in the jar `file` is called.
    fn title_of(&self, report: &ModCheckReport, file: &str, cx: &App) -> String {
        let updates = AppState::get(cx).updates.read(cx);
        let recorded = [self.runs, PackRuns::Client].into_iter().find_map(|runs| {
            let entry = updates.get(&self.profile.id, runs)?;
            Some(entry.of_file(file)?.title.clone())
        });
        recorded.unwrap_or_else(|| {
            let jar = report.jars.iter().find(|j| j.file == file);
            let own = jar.and_then(|j| j.mods.iter().find(|m| !m.bundled));
            own.map_or_else(
                || file.to_owned(),
                |m| m.name.clone().unwrap_or_else(|| m.id.clone()),
            )
        })
    }
}

/// What the mods check found, errors and warnings, in a list of its own that
/// scrolls: a pack can have hundreds, and what stands below it has to stay
/// in reach. In a column too low for all, it gives way down to a few lines.
pub fn report_list(
    id: &'static str,
    report: &ModCheckReport,
    place: &Place,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let problems: Vec<&ModProblem> = report.at_least(Severity::Warning).collect();
    let more = problems.len().saturating_sub(MOST);
    v_flex()
        .gap_3()
        .max_h(px(320.))
        .min_h_0()
        .overflow_y_scrollbar()
        .id(id)
        .children(problems.into_iter().take(MOST).enumerate().map(|(i, p)| {
            let color = match p.severity {
                Severity::Error => theme.danger,
                _ => theme.warning,
            };
            // Below the text, not below the picture.
            let below = v_flex()
                .pl(IN_TEXT + px(6.))
                .gap_1p5()
                .child(buttons((id, i), report, p, place, cx))
                .children(told(p, place, cx));
            v_flex()
                .gap_1p5()
                // Room for the scrollbar, which lies on top.
                .pr_3()
                .child(finding(p, report, place, color, cx))
                .child(below)
        }))
        .when(more > 0, |d| {
            let text = s::more_findings(more);
            let muted = theme.muted_foreground;
            d.child(div().text_xs().text_color(muted).child(text))
        })
}

/// The mod that `problem` is about, and what is wrong with it.
fn finding(
    problem: &ModProblem,
    report: &ModCheckReport,
    place: &Place,
    color: Hsla,
    cx: &App,
) -> impl IntoElement + use<> {
    let named = |id: &str| {
        let mut mods = report.jars.iter().flat_map(|j| &j.mods);
        let named = mods.find(|m| m.id == id && m.name.is_some());
        named.and_then(|m| m.name.clone())
    };
    let own = |id: &str| {
        let jar = report.jars.iter().find(|j| j.file == problem.file);
        jar.is_some_and(|j| j.mods.iter().any(|m| m.id == id && !m.bundled))
    };
    let who = match problem.mod_id.as_deref() {
        // One inside of a jar has another name than the jar.
        Some(id) if !own(id) => named(id).unwrap_or_else(|| id.to_owned()),
        _ => place.title_of(report, &problem.file, cx),
    };
    let text = s::finding(problem, |id| named(id).unwrap_or_else(|| id.to_owned()));
    let icon = match problem.issue {
        // Not about a mod.
        ModIssue::GameVersionUnknown { .. } => None,
        _ => Some(place.mods().icon(problem.file.clone()).titled(who.clone())),
    };
    finding_line(who, text, icon, color)
}

/// What may keep the game from starting, for a dialog that has not read what
/// all mods are called.
pub fn problem_line(problem: &ModProblem, of: &ModsOf, color: Hsla, cx: &App) -> gpui::Div {
    let id = problem.mod_id.as_deref().unwrap_or(&problem.file);
    let icon = of.icon(problem.file.clone()).or_named(id.to_owned());
    let text = s::finding(problem, |id| of.title(id, cx));
    let who = of.title(id, cx);
    let icon = icon.titled(who.clone());
    finding_line(who, text, Some(icon), color)
}

/// A line that says `text` about the mod called `who`.
fn finding_line(who: String, text: String, icon: Option<ModIcon>, color: Hsla) -> gpui::Div {
    let bold = HighlightStyle {
        color: Some(color),
        font_weight: Some(FontWeight::MEDIUM),
        ..Default::default()
    };
    let name = 0..who.len();
    let text = StyledText::new(format!("{who} {text}")).with_highlights([(name, bold)]);
    let icon = match icon {
        Some(icon) => icon.into_any_element(),
        None => Icon::new(IconName::TriangleAlert)
            .size(IN_TEXT)
            .text_color(color)
            .into_any_element(),
    };
    h_flex()
        .items_start()
        .gap_1p5()
        .text_sm()
        .child(div().flex_none().mt(px(1.)).child(icon))
        .child(div().min_w_0().child(text))
}

/// Why `problem` could not be settled.
fn told(problem: &ModProblem, place: &Place, cx: &App) -> Option<impl IntoElement> {
    let (_, text) = place
        .entry(cx)?
        .said
        .as_ref()
        .filter(|(p, _)| p == problem)?;
    let icon = Icon::new(IconName::Info).xsmall().mt_0p5();
    Some(
        h_flex()
            .items_start()
            .gap_1p5()
            .text_xs()
            .child(icon.flex_none().text_color(cx.theme().muted_foreground))
            .child(div().flex_1().min_w_0().child(text.clone())),
    )
}

fn buttons(
    (list, i): (&'static str, usize),
    report: &ModCheckReport,
    problem: &ModProblem,
    place: &Place,
    cx: &App,
) -> impl IntoElement {
    let offered = ferrite_launcher::fixes(problem, report.environment.loader);
    let fixing = place.entry(cx).and_then(|e| e.fixing.as_ref());
    let wait = fixing.is_some() || place.is_busy(cx);
    let main = offered.main.into_iter().enumerate().map(|(k, fix)| {
        let id = SharedString::from(format!("{list}-{i}-{k}"));
        let now = fixing.is_some_and(|f| f.problem == *problem && f.fix == fix);
        let label = label(&fix, report, place, cx);
        let ways = Rc::new(Ways {
            place: place.clone(),
            problem: problem.clone(),
            title: title(&fix, report, place, cx),
            fix,
        });
        let act = ways.clone();
        let button = Button::new(id.clone()).xsmall().outline();
        let button = match ways.icon().filter(|_| !now) {
            Some(icon) => button_with(button, icon, label),
            None => button.label(label),
        };
        let button = button
            .max_w(px(280.))
            .loading(now)
            .when_some(tip(&ways.fix), |b, tip| b.tooltip(tip))
            .on_click(move |_: &ClickEvent, window, cx| act.settle(window, cx));
        let Some(by_hand) = ways.by_hand() else {
            return button.disabled(wait).into_any_element();
        };
        DropdownButton::new(SharedString::from(format!("{id}-ways")))
            .xsmall()
            .outline()
            .button(button)
            .disabled(wait)
            .menu_accessibility_label(by_hand)
            .dropdown_menu(move |menu, _, _| {
                let ways = ways.clone();
                let choose = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    ways.choose(window, cx)
                };
                menu.item(PopupMenuItem::new(by_hand).on_click(choose))
            })
            .into_any_element()
    });
    let main: Vec<AnyElement> = main.collect();
    let more: Vec<(String, Rc<Ways>)> = offered
        .more
        .into_iter()
        .map(|fix| {
            let label = label(&fix, report, place, cx);
            let ways = Ways {
                place: place.clone(),
                problem: problem.clone(),
                title: title(&fix, report, place, cx),
                fix,
            };
            (label, Rc::new(ways))
        })
        .collect();
    h_flex()
        .flex_wrap()
        .gap_1p5()
        .children(main)
        .when(!more.is_empty(), |d| {
            d.child(
                Button::new(SharedString::from(format!("{list}-{i}-more")))
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Ellipsis))
                    .tooltip(s::MORE_FIXES)
                    .disabled(wait)
                    .dropdown_menu(move |menu, _, _| more_menu(menu, &more)),
            )
        })
}

fn more_menu(menu: PopupMenu, more: &[(String, Rc<Ways>)]) -> PopupMenu {
    more.iter().fold(menu, |menu, (label, ways)| {
        let ways = ways.clone();
        let act = move |_: &ClickEvent, window: &mut Window, cx: &mut App| ways.settle(window, cx);
        menu.item(PopupMenuItem::new(label.clone()).on_click(act))
    })
}

/// The mod that `fix` is about.
fn title(fix: &CheckFix, report: &ModCheckReport, place: &Place, cx: &App) -> String {
    match fix {
        CheckFix::Version { file }
        | CheckFix::DownloadAgain { file }
        | CheckFix::SwitchOn { file }
        | CheckFix::SwitchOff { file }
        | CheckFix::KeepOnly { file, .. } => place.title_of(report, file, cx),
        CheckFix::Add { id } => id.clone(),
        CheckFix::Loader => report.environment.loader.name().to_owned(),
        CheckFix::Java { .. } | CheckFix::InstallGame | CheckFix::Ignore(_) => String::new(),
    }
}

fn label(fix: &CheckFix, report: &ModCheckReport, place: &Place, cx: &App) -> String {
    let title = title(fix, report, place, cx);
    match fix {
        CheckFix::Version { .. } => s::fix_version(&title),
        CheckFix::Add { .. } => s::fix_add(&title),
        CheckFix::DownloadAgain { .. } => s::fix_download_again(&title),
        CheckFix::SwitchOn { .. } => switch_title(&title, true),
        CheckFix::SwitchOff { .. } => switch_title(&title, false),
        // Both copies have the same title.
        CheckFix::KeepOnly { file, .. } => s::fix_keep_only(file),
        CheckFix::Loader => s::fix_loader(&title),
        CheckFix::Java { major } => s::fix_java(*major),
        CheckFix::InstallGame => match place.runs {
            PackRuns::Client => s::FIX_INSTALL_GAME.into(),
            PackRuns::Server => s::FIX_INSTALL_SERVER.into(),
        },
        CheckFix::Ignore(_) => s::FIX_IGNORE.into(),
    }
}

fn tip(fix: &CheckFix) -> Option<&'static str> {
    match fix {
        CheckFix::Version { .. } => Some(s::FIX_VERSION_TIP),
        CheckFix::Add { .. } => Some(s::FIX_ADD_TIP),
        CheckFix::Loader => Some(s::FIX_LOADER_TIP),
        CheckFix::KeepOnly { .. } => Some(s::FIX_KEEP_ONLY_TIP),
        _ => None,
    }
}

/// A fix for a finding, and what its buttons do.
#[derive(Clone)]
struct Ways {
    place: Place,
    problem: ModProblem,
    fix: CheckFix,
    /// The mod that it is about.
    title: String,
}

impl Ways {
    /// The picture of the mod that it is about, if it is about one.
    fn icon(&self) -> Option<ModIcon> {
        let named = match &self.fix {
            CheckFix::Version { file }
            | CheckFix::DownloadAgain { file }
            | CheckFix::SwitchOn { file }
            | CheckFix::SwitchOff { file }
            | CheckFix::KeepOnly { file, .. } => file,
            CheckFix::Add { id } => id,
            _ => return None,
        };
        let icon = self.place.mods().icon(named.clone());
        Some(icon.titled(self.title.clone()))
    }

    /// The name of the way to choose the version by hand, if there is a
    /// version to choose.
    fn by_hand(&self) -> Option<&'static str> {
        match (&self.fix, self.place.runs) {
            (CheckFix::Version { .. } | CheckFix::Add { .. }, _) => Some(s::CHOOSE_VERSION),
            (CheckFix::Loader, _) | (CheckFix::Java { .. }, PackRuns::Client) => {
                Some(s::CHOOSE_IN_VERSIONS)
            }
            _ => None,
        }
    }

    /// Say that this is being done.
    fn begin(&self, cx: &mut App) {
        let place = &self.place;
        // One from the log has not been kept.
        let known = match place.job {
            Some(job) => {
                let checks = AppState::get(cx).checks.read(cx);
                checks.of_job(&place.profile.id, place.runs, job).is_some()
            }
            None => true,
        };
        if !known {
            let found = find_report(place, cx);
            if let Some(report) = found {
                let (id, runs, job) = (&place.profile.id, place.runs, place.job);
                AppState::checks(cx).update(cx, |m, cx| m.found(id, runs, job, report, cx));
            }
        }
        let fixing = Fixing {
            problem: self.problem.clone(),
            fix: self.fix.clone(),
            done: false,
        };
        place.with(
            |e| {
                (e.said, e.problem) = (None, None);
                e.fixing = Some(fixing);
            },
            cx,
        );
    }

    /// Nothing is being done any more, for this reason if there is one.
    fn stop(&self, why: Option<String>, cx: &mut App) {
        let said = why.map(|why| (self.problem.clone(), why));
        self.place.with(
            |e| {
                e.fixing = None;
                e.said = said;
            },
            cx,
        );
    }

    /// It is carried out. The next check tells whether that was enough.
    fn done(&self, cx: &mut App) {
        let finish = |e: &mut Entry| {
            if let Some(f) = &mut e.fixing {
                f.done = true;
            }
        };
        self.place.with(finish, cx);
        let id = &self.place.profile.id;
        AppState::checks(cx).update(cx, |m, cx| m.changed(id, cx));
    }

    /// Do `work` off the UI thread, and `then` with what it found.
    fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Launcher, &Profile) -> Result<T, LauncherError> + Send + 'static,
        then: impl FnOnce(&Self, T, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let entry = self.place.entry(cx);
        if entry.is_some_and(|e| e.fixing.is_some()) || self.place.is_busy(cx) {
            return;
        }
        self.begin(cx);
        let (services, id) = (AppState::services(cx), self.place.profile.id.clone());
        // It may have changed since the check.
        let profiles = AppState::get(cx).profiles.read(cx);
        let profile = profiles.get(&id).unwrap_or(&self.place.profile).clone();
        let work = background::run(move || work(&services.launcher_for(&profile), &profile));
        let (me, window): (_, AnyWindowHandle) = (self.clone(), window.window_handle());
        cx.spawn(async move |cx| {
            let result = work.await;
            let finish = |_, window: &mut Window, cx: &mut App| match result {
                Ok(Ok(found)) => then(&me, found, window, cx),
                Ok(Err(e)) => me.stop(Some(Problem::from_error(&e).full_text()), cx),
                Err(e) => me.stop(Some(e), cx),
            };
            window.update(cx, finish).ok();
        })
        .detach();
    }

    /// Settle the finding with this fix.
    fn settle(&self, window: &mut Window, cx: &mut App) {
        let (runs, problem) = (self.place.runs, self.problem.clone());
        match self.fix.clone() {
            CheckFix::Version { file } => {
                let others = self.updates(cx);
                self.work(
                    move |l, p| {
                        let others = |runs| match runs {
                            PackRuns::Client => others[0].clone(),
                            PackRuns::Server => others[1].clone(),
                        };
                        l.plan_fitting_version(runs, p, &problem, &file, &others)
                    },
                    Self::go_on,
                    window,
                    cx,
                );
            }
            CheckFix::Add { id } => self.work(
                move |l, p| l.plan_missing_mod(runs, p, &problem, &id),
                Self::go_on,
                window,
                cx,
            ),
            CheckFix::DownloadAgain { file } => self.work(
                move |l, p| l.plan_download_again(runs, p, &file),
                Self::go_on,
                window,
                cx,
            ),
            CheckFix::SwitchOn { file } => self.switch(vec![file], true, false, window, cx),
            CheckFix::SwitchOff { file } => self.switch(vec![file], false, false, window, cx),
            CheckFix::KeepOnly { others, .. } => self.switch(others, false, true, window, cx),
            CheckFix::Loader => self.change_loader(window, cx),
            CheckFix::Java { major } => self.work(
                move |l, p| fixes::set_java(l, &p.id, runs, major),
                Self::take_profile,
                window,
                cx,
            ),
            CheckFix::InstallGame => {
                if !self.place.is_busy(cx) {
                    self.begin(cx);
                    self.install(cx);
                }
            }
            CheckFix::Ignore(overrides) => {
                let me = self.clone();
                let mods: Vec<String> = overrides.iter().map(|o| o.mod_id.clone()).collect();
                let about = overrides.first().map(|o| o.dependency.clone());
                let text = s::ignore_question(&mods, &about.unwrap_or_default());
                let act: Act = Box::new(move |window, cx| {
                    me.work(
                        move |l, p| fixes::ignore(l, &p.id, overrides),
                        Self::take_profile,
                        window,
                        cx,
                    )
                });
                let choices = vec![(s::IGNORE.into(), Look::Main, act)];
                let text = vec![Say::Text(text), Say::Text(s::IGNORE_UNDO.into())];
                ask(About::text(s::IGNORE_TITLE), text, choices, window, cx);
            }
        }
    }

    /// The updates that were found for the mods of the profile, and for those
    /// of its server.
    fn updates(&self, cx: &App) -> [Vec<Update>; 2] {
        let updates = AppState::get(cx).updates.read(cx);
        [PackRuns::Client, PackRuns::Server].map(|runs| {
            let entry = updates.get(&self.place.profile.id, runs);
            entry.map(|e| e.found.mods.clone()).unwrap_or_default()
        })
    }

    fn go_on(&self, found: Result<FixPlan, NoFix>, window: &mut Window, cx: &mut App) {
        let plan = match found {
            Ok(plan) => plan,
            Err(no) => {
                let mut text = no.message();
                let versions = matches!(no, NoFix::NoVersion { .. } | NoFix::Intact { .. });
                if versions && self.by_hand().is_some() {
                    text = format!("{text} {}", s::CHOOSE_ONE_YOURSELF);
                }
                return self.stop(Some(text), cx);
            }
        };
        if plan.update.is_plain() && !plan.unstable {
            return self.carry_out(plan.runs, plan.update.plan, cx);
        }
        self.stop(None, cx);
        self.review(plan, window, cx);
    }

    /// Tell what else a plan does, and what may go wrong with it, first.
    fn review(&self, plan: FixPlan, window: &mut Window, cx: &mut App) {
        let heading = match self.fix {
            CheckFix::Add { .. } => s::fix_add(&self.title),
            CheckFix::DownloadAgain { .. } => s::fix_download_again(&self.title),
            _ => s::change_version_of(&self.title),
        };
        let first = plan.update.plan.mods.first();
        let unstable = first.filter(|_| plan.unstable).map(|m| m.version.clone());
        let [client, server] = self.updates(cx);
        let asked = Asked {
            profile: self.place.profile.clone(),
            runs: plan.runs,
            title: self.title.clone(),
            chosen: plan.chosen.into_iter().collect(),
            others: match plan.runs {
                PackRuns::Client => client,
                PackRuns::Server => server,
            },
            keep: Vec::new(),
        };
        let here = target_text(&asked.profile, asked.runs, cx);
        let view = cx.new(|cx| {
            let review = cx.new(|_| Review::new(asked, here, plan.update));
            cx.observe(&review, |_, _, cx| cx.notify()).detach();
            FixDialog {
                ways: self.clone(),
                runs: plan.runs,
                review,
                unstable,
            }
        });
        let icon = self
            .icon()
            .unwrap_or_else(|| ModIcon::new(&self.title, None));
        window.open_dialog(cx, move |d, _, _| {
            crate::widgets::enter_for_focused(d)
                .title(dialog_title(icon.clone(), heading.clone()))
                .w(px(540.))
                .child(view.clone())
        });
    }

    fn carry_out(&self, runs: PackRuns, plan: InstallPlan, cx: &mut App) {
        let job = mod_change::start(&self.place.profile, runs, plan, cx);
        self.follow(&job, cx);
    }

    /// Wait for `job`, which carries this out.
    fn follow(&self, job: &Entity<Job>, cx: &mut App) {
        let (me, mut over) = (self.clone(), false);
        let look = move |job: Entity<Job>, cx: &mut App| {
            let state = job.read(cx).state.clone();
            if std::mem::replace(&mut over, !state.is_running()) {
                return;
            }
            match state {
                JobState::Running => {}
                JobState::Succeeded => me.done(cx),
                JobState::Cancelled => me.stop(None, cx),
                JobState::Failed(problem) => me.stop(Some(problem.full_text()), cx),
            }
        };
        cx.observe(job, look).detach();
    }

    fn switch(
        &self,
        files: Vec<String>,
        on: bool,
        anyway: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let runs = self.place.runs;
        self.work(
            move |l, p| fixes::switch(l, p, runs, &files, on, anyway),
            move |me, switched, window, cx| match switched {
                Switched::Done(profile) => {
                    if let Some(p) = profile {
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(*p, cx));
                    }
                    let profile = me.place.profile.id.clone();
                    let changed = ModsChanged { profile };
                    AppState::checks(cx).update(cx, |_, cx| cx.emit(changed));
                    me.done(cx);
                }
                Switched::Ask(plan) => {
                    me.stop(None, cx);
                    let mut text = Vec::new();
                    if !plan.also.is_empty() {
                        let others = affected(&me.place.mods(), &plan.also);
                        let words = if on { s::NEEDS_OFF } else { s::NEEDED_BY };
                        text.push(Say::Mods(words, others));
                    }
                    let missing = plan.missing.iter();
                    let missing = missing.map(|(id, title)| s::mod_missing_for(title, id));
                    text.extend(missing.map(Say::Text));
                    let choice = |files: Vec<String>| -> Act {
                        let me = me.clone();
                        Box::new(move |window, cx| me.switch(files, on, true, window, cx))
                    };
                    let mut choices = vec![(
                        s::ONLY_THIS_ONE.into(),
                        Look::Plain,
                        choice(plan.files.clone()),
                    )];
                    if !plan.also.is_empty() {
                        let all = choice(plan.all_files());
                        choices.push((these(plan.also.len(), on), Look::Main, all));
                    }
                    let title = switch_title(&me.title, on);
                    let about = match me.icon() {
                        Some(icon) => About::new(icon, title),
                        None => About::text(title),
                    };
                    ask(about, text, choices, window, cx);
                }
            },
            window,
            cx,
        );
    }

    fn change_loader(&self, window: &mut Window, cx: &mut App) {
        let Some(report) = find_report(&self.place, cx) else {
            return;
        };
        let problem = self.problem.clone();
        type Found = Result<Option<Profile>, Problem>;
        self.work(
            move |l, p| -> Result<Found, LauncherError> {
                Ok(match fixes::fitting_loader(l, p, &report, &problem) {
                    Ok(Some(version)) => Ok(Some(fixes::set_loader(l, &p.id, &version)?)),
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                })
            },
            |me, found, _, cx| match found {
                Ok(Some(p)) => {
                    let profiles = AppState::get(cx).profiles.clone();
                    profiles.update(cx, |m, cx| m.put(p, cx));
                    // For what the loader brings along to be known.
                    me.install(cx);
                }
                Ok(None) => me.stop(Some(s::no_loader_fits(&me.title)), cx),
                Err(problem) => me.stop(Some(problem.full_text()), cx),
            },
            window,
            cx,
        );
    }

    fn install(&self, cx: &mut App) {
        let profiles = AppState::get(cx).profiles.read(cx);
        let profile = profiles.get(&self.place.profile.id);
        let profile = profile.unwrap_or(&self.place.profile).clone();
        let job = match self.place.runs {
            PackRuns::Client => start_install(&profile, cx),
            PackRuns::Server => install_server(&profile, cx),
        };
        self.follow(&job, cx);
    }

    fn take_profile(&self, profile: Profile, _: &mut Window, cx: &mut App) {
        let profiles = AppState::get(cx).profiles.clone();
        profiles.update(cx, |m, cx| m.put(profile, cx));
        self.done(cx);
    }

    /// Have the user choose the version.
    fn choose(&self, window: &mut Window, cx: &mut App) {
        let (runs, problem) = (self.place.runs, self.problem.clone());
        match self.fix.clone() {
            CheckFix::Version { file } => self.work(
                move |l, p| l.mod_of_jar(runs, p, &file),
                |me, found, window, cx| match found {
                    Ok((runs, m)) => {
                        me.stop(None, cx);
                        let (p, subject) = (&me.place.profile, Subject::installed(&m));
                        mod_change::open_versions(p, runs, subject, Then::Change, window, cx);
                    }
                    Err(no) => me.stop(Some(no.message()), cx),
                },
                window,
                cx,
            ),
            CheckFix::Add { id } => self.work(
                move |l, p| l.missing_mod(runs, p, &problem, &id),
                move |me, found, window, cx| match found {
                    Ok(project) => {
                        me.stop(None, cx);
                        let subject = Subject {
                            source: project.source,
                            icon: IconRequest::from_url(project.icon_url.as_deref()),
                            project_id: project.id,
                            title: project.title,
                            chosen: None,
                            installed: None,
                        };
                        let (p, adding) = (me.place.profile.clone(), me.clone());
                        let tell = move |version: ModVersion, window: &mut Window, cx: &mut App| {
                            adding.add(version, window, cx)
                        };
                        let then = Then::Tell(Rc::new(tell));
                        mod_change::open_versions(&p, runs, subject, then, window, cx);
                    }
                    Err(no) => me.stop(Some(no.message()), cx),
                },
                window,
                cx,
            ),
            _ => AppState::show_tab(&self.place.profile.id, ProfileTab::Versions, window, cx),
        }
    }

    /// Add the mod in the version that the user chose.
    fn add(&self, version: ModVersion, window: &mut Window, cx: &mut App) {
        let runs = self.place.runs;
        self.work(
            move |l, p| {
                let update = l.plan_mod_added(runs, p, &version)?;
                Ok(Ok(FixPlan {
                    runs,
                    update,
                    chosen: None,
                    unstable: false,
                }))
            },
            Self::go_on,
            window,
            cx,
        );
    }
}

/// The report that a place shows: the one that is kept, or that of its job.
fn find_report(place: &Place, cx: &App) -> Option<ModCheckReport> {
    let jobs = &AppState::get(cx).jobs.read(cx).jobs;
    let of_job = place.job.and_then(|id| {
        let job = jobs.iter().find(|j| j.read(cx).id == id)?;
        let report = job.read(cx).mod_check.as_deref()?;
        Some(place.now(report, cx).clone())
    });
    of_job.or_else(|| place.entry(cx)?.report.clone())
}

/// What a fix does besides what was asked for, before it does that.
struct FixDialog {
    ways: Ways,
    runs: PackRuns,
    review: Entity<Review>,
    /// The version that is less stable than the user wants to see.
    unstable: Option<ModVersion>,
}

impl FixDialog {
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(update) = self.review.read(cx).ready() else {
            return;
        };
        let plan = update.plan.clone();
        window.close_dialog(cx);
        if !self.ways.place.is_busy(cx) {
            self.ways.begin(cx);
            self.ways.carry_out(self.runs, plan, cx);
        }
    }
}

impl Render for FixDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.review.read(cx).ready();
        let sound = ready.is_none_or(is_sound);
        let planning = ready.is_none();
        let label = match (&self.ways.fix, sound) {
            (CheckFix::Add { .. }, true) => s::ADD,
            (CheckFix::Add { .. }, false) => s::ADD_ANYWAY,
            (CheckFix::DownloadAgain { .. }, _) => s::DOWNLOAD,
            (_, true) => s::CHANGE,
            (_, false) => s::CHANGE_ANYWAY,
        };
        let unstable = self
            .unstable
            .as_ref()
            .map(|v| s::only_unstable(&self.ways.title, &v.version_number, v.channel.key()));
        let by_hand = self.ways.by_hand().map(|label| {
            Button::new("fix-by-hand")
                .outline()
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| {
                    window.close_dialog(cx);
                    this.ways.choose(window, cx);
                }))
        });
        v_flex()
            .gap_3()
            .children(unstable.map(|text| div().text_sm().child(text)))
            .child(self.review.clone())
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(mod_change::cancel_button())
                    .children(by_hand)
                    .child(
                        Button::new("fix-go")
                            .label(label)
                            .map(|b| if sound { b.primary() } else { b.outline() })
                            .loading(planning)
                            .disabled(planning)
                            .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;

    use ferrite_net::memory::MemoryTransport;
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::{Value, json};

    use super::*;
    use crate::state::testing::{MODRINTH, wait_for};
    use crate::views::mod_change::tests::{game, jars, profile, serve, tab, version};

    /// The jar of version `n` of the mod `id`, which says this besides.
    fn jar(id: &str, n: usize, says: Value) -> Vec<u8> {
        let mut meta = json!({"schemaVersion": 1, "id": id, "version": format!("{n}.0.0")});
        let says = says.as_object().unwrap().clone();
        meta.as_object_mut().unwrap().extend(says);
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("fabric.mod.json", options).unwrap();
        zip.write_all(meta.to_string().as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn wants(id: &str, range: &str) -> Value {
        json!({"depends": {id: range}})
    }

    /// Modrinth has the mod `id` in versions that say this, oldest first.
    fn publish(net: &MemoryTransport, id: &str, says: &[Value]) {
        let bodies: Vec<Vec<u8>> = (1..)
            .zip(says)
            .map(|(n, says)| jar(id, n, says.clone()))
            .collect();
        let versions = bodies.iter().enumerate().map(|(i, body)| {
            let mut v = version(id, i + 1, &[]);
            v["files"][0]["size"] = body.len().into();
            v
        });
        let versions: Vec<Value> = versions.collect();
        serve(net, id, &versions);
        for v in &versions {
            let url = format!("{MODRINTH}/version/{}", v["id"].as_str().unwrap());
            net.route(&url, 200, v.to_string());
        }
        for (i, body) in bodies.into_iter().enumerate() {
            net.route(&format!("{MODRINTH}/{id}-{}.jar", i + 1), 200, body);
        }
    }

    /// `extra` wants just one version of `lib`, and another is there.
    fn lib_and_extra() -> MemoryTransport {
        let net = MemoryTransport::new();
        publish(&net, "lib", &[json!({}), json!({})]);
        let extra = [wants("lib", "2.0.0"), wants("lib", "1.0.0")];
        publish(&net, "extra", &extra);
        net
    }

    /// The version 1 of `id` in the profile is one that says this.
    fn put(id: &str, says: Value, cx: &mut VisualTestContext) {
        let mods = cx.update(|_, cx| game(cx)).join("mods");
        fs::write(mods.join(format!("{id}-1.jar")), jar(id, 1, says)).unwrap();
    }

    fn check(cx: &mut VisualTestContext) {
        let check = |m: &mut crate::models::checks::ChecksModel, cx: &mut Context<_>| {
            m.check("p", runs(cx), cx)
        };
        cx.update(|_, cx| AppState::checks(cx).update(cx, check));
        quiet(cx);
    }

    /// Wait until no fix and no check is under way.
    fn quiet(cx: &mut VisualTestContext) {
        wait_for(cx, |cx| {
            let checks = AppState::checks(cx);
            !checks.read(cx).is_working("p", runs(cx))
        });
    }

    /// What is looked at: the server once there is one.
    fn runs(cx: &App) -> PackRuns {
        match profile(cx).server {
            Some(_) => PackRuns::Server,
            None => PackRuns::Client,
        }
    }

    fn place(cx: &App) -> Place {
        Place::new(&profile(cx), runs(cx), None)
    }

    /// What the check found, as it shows.
    fn found(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| {
            let place = place(cx);
            let report = place.entry(cx).unwrap().report.as_ref().unwrap();
            let shown = report.at_least(Severity::Warning);
            let line = |p| crate::views::play::problem_line(p);
            shown.map(line).collect()
        })
    }

    fn said(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|_, cx| Some(place(cx).entry(cx)?.said.as_ref()?.1.clone()))
    }

    /// Fixes with what they are called.
    type Named = Vec<(String, Ways)>;

    /// The buttons of the first finding, and what is in its menu.
    fn ways(cx: &mut VisualTestContext) -> (Named, Named) {
        cx.update(|_, cx| {
            let place = place(cx);
            let report = place.entry(cx).unwrap().report.clone().unwrap();
            let problem = report.at_least(Severity::Warning).next().unwrap();
            let all = |fixes: Vec<CheckFix>| {
                let each = fixes.into_iter().map(|fix| {
                    let label = label(&fix, &report, &place, cx);
                    let ways = Ways {
                        place: place.clone(),
                        problem: problem.clone(),
                        title: title(&fix, &report, &place, cx),
                        fix,
                    };
                    (label, ways)
                });
                each.collect()
            };
            let offered = ferrite_launcher::fixes(problem, report.environment.loader);
            (all(offered.main), all(offered.more))
        })
    }

    fn names(ways: &[(String, Ways)]) -> Vec<&str> {
        ways.iter().map(|(name, _)| name.as_str()).collect()
    }

    fn asks(cx: &mut VisualTestContext) -> bool {
        cx.update(gpui_component::WindowExt::has_active_dialog)
    }

    fn start(
        net: MemoryTransport,
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, VisualTestContext) {
        let (dir, _tab, mut cx) = tab(net, &["lib", "extra"], cx);
        put("lib", json!({}), &mut cx);
        put("extra", wants("lib", "2.0.0"), &mut cx);
        check(&mut cx);
        (dir, cx)
    }

    #[gpui::test]
    fn either_mod_is_changed_with_one_click_and_the_finding_goes(cx: &mut TestAppContext) {
        for (which, there) in [
            (0, ["extra-1.jar", "lib-2.jar"]),
            (1, ["extra-2.jar", "lib-1.jar"]),
        ] {
            let (_dir, mut cx) = start(lib_and_extra(), cx);
            let cx = &mut cx;
            let line = "extra: requires lib 2.0.0, but lib 1.0.0 (lib-1.jar) is installed";
            assert_eq!(found(cx), [line]);
            let (main, more) = ways(cx);
            assert_eq!(names(&main), ["Change lib", "Change extra"]);
            assert_eq!(names(&more), ["Switch off extra", "Ignore this"]);
            for (_, way) in &main {
                assert_eq!(way.by_hand(), Some(s::CHOOSE_VERSION));
            }

            cx.update(|w, cx| main[which].1.settle(w, cx));
            // Only one at a time.
            cx.update(|w, cx| main[1 - which].1.settle(w, cx));
            quiet(cx);
            assert!(!asks(cx));
            let game = cx.update(|_, cx| game(cx));
            assert_eq!(jars(&game), there);
            assert!(found(cx).is_empty(), "it was checked again");
            assert_eq!(said(cx), None);
        }
    }

    #[gpui::test]
    fn the_version_can_be_chosen_by_hand(cx: &mut TestAppContext) {
        let (_dir, mut cx) = start(lib_and_extra(), cx);
        let cx = &mut cx;
        for (_, way) in ways(cx).0 {
            cx.update(|w, cx| way.choose(w, cx));
            quiet(cx);
            assert!(asks(cx), "{}", way.title);
            cx.update(|w, cx| w.close_dialog(cx));
            cx.run_until_parked();
        }
        let game = cx.update(|_, cx| game(cx));
        assert_eq!(jars(&game), ["extra-1.jar", "lib-1.jar"]);
    }

    #[gpui::test]
    fn what_no_version_settles_is_told(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        publish(&net, "lib", &[json!({})]);
        publish(&net, "extra", &[wants("lib", "2.0.0")]);
        let (_dir, mut cx) = start(net, cx);
        let cx = &mut cx;
        let main = ways(cx).0;
        cx.update(|w, cx| main[0].1.settle(w, cx));
        quiet(cx);
        let text = format!(
            "None of the versions of lib settles this. {}",
            s::CHOOSE_ONE_YOURSELF
        );
        assert_eq!(said(cx), Some(text));
        assert_eq!(found(cx).len(), 1);

        // It is no longer said once it was settled another way.
        let more = ways(cx).1;
        cx.update(|w, cx| more[1].1.settle(w, cx));
        cx.run_until_parked();
        assert!(asks(cx), "about ignoring");
        cx.update(|w, cx| w.close_dialog(cx));
        cx.update(|w, cx| more[0].1.settle(w, cx));
        quiet(cx);
        assert_eq!((found(cx).len(), said(cx)), (0, None));
        let game = cx.update(|_, cx| game(cx));
        assert_eq!(jars(&game), ["extra-1.jar.disabled", "lib-1.jar"]);
    }

    #[gpui::test]
    fn one_that_breaks_another_mod_asks_first(cx: &mut TestAppContext) {
        let (_dir, mut cx) = start(lib_and_extra(), cx);
        let cx = &mut cx;
        // A jar of the user, which no version of lib suits but the first.
        let mods = cx.update(|_, cx| game(cx)).join("mods");
        fs::write(mods.join("own.jar"), jar("own", 1, wants("lib", "1.0.0"))).unwrap();
        check(cx);
        let main = ways(cx).0;
        cx.update(|w, cx| main[0].1.settle(w, cx));
        quiet(cx);
        assert!(asks(cx));
        let game = cx.update(|_, cx| game(cx));
        assert_eq!(jars(&game), ["extra-1.jar", "lib-1.jar", "own.jar"]);
    }

    #[gpui::test]
    fn a_missing_mod_is_added(cx: &mut TestAppContext) {
        let net = lib_and_extra();
        publish(&net, "base", &[json!({}), json!({})]);
        let (_dir, mut cx) = start(net, cx);
        let cx = &mut cx;
        put("extra", wants("base", "<2"), cx);
        check(cx);
        let main = ways(cx).0;
        assert_eq!(names(&main), ["Add base", "Change extra"]);
        cx.update(|w, cx| main[0].1.choose(w, cx));
        quiet(cx);
        assert!(asks(cx));
        cx.update(|w, cx| w.close_dialog(cx));
        cx.update(|w, cx| main[0].1.settle(w, cx));
        quiet(cx);
        assert_eq!((found(cx).len(), said(cx)), (0, None));
        let game = cx.update(|_, cx| game(cx));
        assert_eq!(jars(&game), ["base-1.jar", "extra-1.jar", "lib-1.jar"]);
    }

    #[gpui::test]
    fn what_a_server_misses_is_settled_where_it_has_the_mods_from(cx: &mut TestAppContext) {
        let (_dir, mut cx) = start(lib_and_extra(), cx);
        let cx = &mut cx;
        let (server, own) = cx.update(|_, cx| {
            let services = AppState::services(cx);
            let mut p = profile(cx);
            p.server = Some(ferrite_launcher::ServerSetting::default());
            services.profiles().save(&p).unwrap();
            AppState::get(cx).profiles.clone().update(cx, |m, cx| m.put(p.clone(), cx));
            let launcher = services.launcher_for(&p);
            let record = json!({"minecraft": "1.21.1", "java_major": 21, "launch": {"kind": "jar", "jar": "server.jar"},
                "loader": {"kind": "fabric", "version": "0.16.0"}});
            let server = launcher.server_dir(&p);
            server.save_record(&serde_json::from_value(record).unwrap()).unwrap();
            (server.mods_dir(), game(cx))
        });
        check(cx);
        assert_eq!(found(cx).len(), 1);
        let main = ways(cx).0;
        assert_eq!(names(&main), ["Change lib", "Change extra"]);
        cx.update(|w, cx| main[0].1.settle(w, cx));
        quiet(cx);
        assert_eq!((found(cx).len(), said(cx)), (0, None));
        assert_eq!(jars(&own), ["extra-1.jar", "lib-2.jar"], "the profile");
        let there = server.parent().unwrap();
        assert_eq!(jars(there), ["extra-1.jar", "lib-2.jar"], "and the server");

        // Only the server goes without one that is switched off for it.
        fs::write(
            own.join("mods/bad.jar"),
            jar("bad", 1, wants("lib", "9.0.0")),
        )
        .unwrap();
        check(cx);
        let more = ways(cx).1;
        assert_eq!(names(&more)[0], "Switch off bad");
        cx.update(|w, cx| more[0].1.settle(w, cx));
        quiet(cx);
        assert_eq!((found(cx).len(), said(cx)), (0, None));
        assert_eq!(jars(there), ["extra-1.jar", "lib-2.jar"]);
        assert_eq!(jars(&own), ["bad.jar", "extra-1.jar", "lib-2.jar"]);
    }

    #[gpui::test]
    fn java_is_changed_in_the_profile(cx: &mut TestAppContext) {
        let (_dir, mut cx) = start(lib_and_extra(), cx);
        let cx = &mut cx;
        put("extra", wants("java", ">=99"), cx);
        check(cx);
        let main = ways(cx).0;
        // Which Java runs it is known once the game is installed.
        assert_eq!(names(&main), [s::FIX_INSTALL_GAME]);
        let way = Ways {
            fix: CheckFix::Java { major: 99 },
            ..main[0].1.clone()
        };
        assert_eq!(way.by_hand(), Some(s::CHOOSE_IN_VERSIONS));
        cx.update(|w, cx| way.settle(w, cx));
        quiet(cx);
        let java = cx.update(|_, cx| profile(cx).java);
        assert_eq!(java, ferrite_launcher::JavaSetting::Version { major: 99 });
        assert_eq!(said(cx), None);
    }
}
