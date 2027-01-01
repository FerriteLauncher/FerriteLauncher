//! Adding files from the user's computer: choosing or dropping them, and the
//! dialog that says what is to be known about them first. Files that simply
//! fit are added without it.
//!
//! On a profile's page, whichever tab shows, each file goes where it belongs
//! by what is in it: mods, packs, worlds and modpacks. The server's own mods
//! and the Add mods dialog take jars only.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use ferrite_app::Problem;
use ferrite_launcher::{
    AddedFile, AddedFiles, CopyProgress, FileWay, InstallPlan, JarNews, JarWay, LauncherError,
    ModProblem, ModUpdate, OfferedFile, OfferedFiles, OfferedJar, OfferedJars, PackKind, PackRuns,
    PackSource, Profile, ProfileTab, is_cancelled,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, ExternalPaths,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::notification::{Notification, NotificationType};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::mod_change::{body_height, is_busy, is_sound, problem_lines, start};
use super::mods_tab::besides_lines;
use super::problem::problem_panel;
use super::profile::tab_label;
use super::{add_dialog, add_profile};
use crate::icons::{self, IconRequest};
use crate::mod_icons::{ModsOf, lines_panel};
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, picture_tile, project_icon};
use crate::{background, models};

/// Marks what is said about the files, of which only the last shows.
struct Said;

fn say(note: Notification, window: &mut Window, cx: &mut App) {
    window.push_notification(note.id::<Said>(), cx);
}

/// Which files are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// Jars, for the mods of the profile or of its server.
    Jars(PackRuns),
    /// All that has a place in a profile.
    All,
}

impl Takes {
    fn runs(self) -> PackRuns {
        match self {
            Takes::Jars(runs) => runs,
            Takes::All => PackRuns::Client,
        }
    }
}

/// An element onto which jars can be dropped, to add them to the own mods of
/// the server of `profile`. The page around it does not get them.
pub fn server_drop_area(
    id: impl Into<ElementId>,
    profile: &Profile,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let over = cx.theme().drop_target;
    let profile = profile.clone();
    v_flex()
        .id(id)
        .rounded(cx.theme().radius)
        .block_mouse_except_scroll()
        .drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(over))
        .on_drop(move |paths: &ExternalPaths, window, cx| {
            add_jars(
                &profile,
                PackRuns::Server,
                paths.paths().to_vec(),
                window,
                cx,
            );
        })
}

/// Let files be dropped onto `element`, which stands for `profile`.
pub fn takes_files<E>(element: E, profile: &Profile, cx: &App) -> E
where
    E: gpui::InteractiveElement,
{
    let over = cx.theme().drop_target;
    drops(element, profile).drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(over))
}

fn drops<E: gpui::InteractiveElement>(element: E, profile: &Profile) -> E {
    let id = profile.id.clone();
    element.on_drop(move |paths: &ExternalPaths, window, cx| {
        // It may have changed since it was drawn.
        let profile = AppState::get(cx).profiles.read(cx).get(&id).cloned();
        if let Some(profile) = profile {
            add(&profile, paths.paths().to_vec(), window, cx);
        }
    })
}

/// The page of `profile` with all that is on it, which takes files and says
/// so while some are dragged over it.
pub fn page(page: gpui::Div, profile: &Profile, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let hint = h_flex()
        .gap_2()
        .px_4()
        .py_2()
        .rounded(theme.radius)
        .bg(theme.primary)
        .text_color(theme.primary_foreground)
        .shadow_md()
        .text_sm()
        .font_medium()
        .child(Icon::new(IconName::FileArchive).small())
        .child(s::DROP_FILES);
    let hint = h_flex()
        .absolute()
        .inset_0()
        .pb_4()
        .items_end()
        .justify_center()
        .border_2()
        .border_color(theme.primary)
        .bg(theme.primary.opacity(0.06))
        .invisible()
        .group_drag_over::<ExternalPaths>(PAGE, |d| d.visible())
        // Without a style of its own, gpui passes over that of the group.
        .drag_over::<ExternalPaths>(|d, _, _, _| d)
        .child(hint);
    drops(page.group(PAGE).relative(), profile).child(hint)
}

const PAGE: &str = "profile-page";

/// Files were dropped where no profile is: only a modpack can go on, as a new
/// profile.
pub fn dropped_elsewhere(paths: &ExternalPaths, window: &mut Window, cx: &mut App) {
    let paths = paths.paths().to_vec();
    let is_empty = AppState::get(cx).profiles.read(cx).profiles.is_empty();
    let work = background::run(move || {
        let mut paths = paths.into_iter();
        paths.find(|p| ferrite_launcher::is_modpack_file(p))
    });
    window
        .spawn(cx, async move |cx| {
            let pack = work.await.ok().flatten();
            cx.update(|window, cx| match pack {
                Some(path) => add_profile::open_with_pack(PackSource::File(path), window, cx),
                None if is_empty => say(Notification::info(s::DROP_NEEDS_PROFILE), window, cx),
                None => say(Notification::info(s::DROP_ON_PROFILE), window, cx),
            })
            .ok();
        })
        .detach();
}

/// Let the user choose jars and add them. `in_dialog`: this was asked for in a
/// dialog, which closes once there are some.
pub fn choose(
    profile: &Profile,
    runs: PackRuns,
    in_dialog: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some(s::ADD_FROM_FILE.into()),
    });
    let profile = profile.clone();
    window
        .spawn(cx, async move |cx| {
            let picked = picked.await;
            cx.update(|window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if in_dialog {
                        window.close_dialog(cx);
                    }
                    add_jars(&profile, runs, paths, window, cx);
                }
                Ok(Err(e)) => {
                    let text = s::jar_picker_failed(&e.to_string());
                    say(Notification::error(text), window, cx);
                }
                Ok(Ok(None)) | Err(_) => {}
            })
            .ok();
        })
        .detach();
}

/// Look at the files `paths` and add them to the mods. Only when there is
/// something to be known first, a dialog says so.
pub fn add_jars(
    profile: &Profile,
    runs: PackRuns,
    paths: Vec<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    look(profile, Takes::Jars(runs), paths, window, cx);
}

/// The same with files of any kind.
pub fn add(profile: &Profile, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    look(profile, Takes::All, paths, window, cx);
}

/// What was found out about files: about each, and what adding the mods does.
type Looked = (OfferedFiles, Option<ModUpdate>);

fn is_plain(offer: &OfferedFiles) -> bool {
    jars(offer).iter().all(OfferedJar::is_plain) && offer.files.iter().all(OfferedFile::is_plain)
}

fn jars(offer: &OfferedFiles) -> &[OfferedJar] {
    offer.jars.as_ref().map_or(&[], |o| &o.jars)
}

/// What is said when files cannot be added now.
fn locked(takes: Takes) -> &'static str {
    match takes {
        Takes::Jars(_) => s::MODS_LOCKED,
        Takes::All => s::FILES_LOCKED,
    }
}

fn look(profile: &Profile, takes: Takes, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if paths.is_empty() {
        return;
    }
    if profile.folder.problem.is_some() {
        let text = s::files_need_folder(&profile.name);
        return say(Notification::warning(text), window, cx);
    }
    let runs = takes.runs();
    if is_busy(profile, runs, cx) {
        return say(Notification::warning(locked(takes)), window, cx);
    }
    let looking = s::looking_at_files(&paths);
    say(Notification::info(looking).autohide(false), window, cx);
    let (services, p) = (AppState::services(cx), profile.clone());
    let work = background::run(move || -> Result<Looked, LauncherError> {
        let launcher = services.launcher_for(&p);
        let offer = match takes {
            Takes::All => launcher.offer_files(&p, &paths)?,
            Takes::Jars(_) => OfferedFiles {
                jars: Some(launcher.offer_jars(runs, &p, &paths)?),
                files: Vec::new(),
            },
        };
        let Some(jars) = offer.jars.as_ref().filter(|_| is_plain(&offer)) else {
            return Ok((offer, None));
        };
        let chosen: Vec<_> = jars.jars.iter().cloned().zip(jars.suggested()).collect();
        let update = launcher.plan_jars(runs, &p, &chosen, true)?;
        Ok((offer, Some(update)))
    });
    let profile = profile.clone();
    window
        .spawn(cx, async move |cx| {
            let result = work.await;
            cx.update(|window, cx| {
                window.remove_notification::<Said>(cx);
                match result {
                    Ok(Ok((offer, update))) => go_on(&profile, takes, offer, update, window, cx),
                    Ok(Err(e)) => {
                        let text = Problem::from_error(&e).full_text();
                        say(Notification::error(text), window, cx);
                    }
                    Err(e) => say(Notification::error(e), window, cx),
                }
            })
            .ok();
        })
        .detach();
}

fn go_on(
    profile: &Profile,
    takes: Takes,
    offer: OfferedFiles,
    update: Option<ModUpdate>,
    window: &mut Window,
    cx: &mut App,
) {
    let all_there = jars(&offer).iter().all(OfferedJar::is_there)
        && offer.files.iter().all(OfferedFile::is_there);
    if all_there {
        let titles = jars(&offer).iter().map(|j| j.file.title());
        let titles: Vec<String> = titles
            .chain(offer.files.iter().map(|f| f.title.clone()))
            .collect();
        let text = match offer.files.is_empty() {
            true => s::files_installed_already(&titles),
            false => s::files_there_already(&titles),
        };
        return say(Notification::info(text), window, cx);
    }
    let fits = match &update {
        Some(update) => update.is_plain(),
        None => offer.jars.is_none(),
    };
    // Other work may have begun meanwhile. The dialog waits for it.
    if is_plain(&offer) && fits && !is_busy(profile, takes.runs(), cx) {
        if let Some(text) = not_asked(&offer) {
            say(Notification::warning(text), window, cx);
        }
        let files = offer.files.into_iter().map(|f| {
            let way = f.ways[0];
            (f, way)
        });
        let plan = update.map(|u| u.plan);
        return begin(profile, takes, plan, files.collect(), window, cx);
    }
    let title: SharedString = match takes {
        _ if !offer.files.is_empty() => s::add_files_to(&profile.name).into(),
        Takes::Jars(PackRuns::Server) => s::ADD_SERVER_MODS_TITLE.into(),
        _ => s::ADD_MODS.into(),
    };
    let view = cx.new(|cx| FilesView::new(profile.clone(), takes, offer, update, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(title.clone())
            .w(px(620.))
            .child(view.clone())
    });
}

/// What to say when a source that may know the jars could not be asked.
fn not_asked(offer: &OfferedFiles) -> Option<String> {
    let jars = offer.jars.as_ref()?;
    if !jars.maybe_known() {
        return None;
    }
    let sources: Vec<&str> = jars.not_asked.iter().map(|(s, _)| s.name()).collect();
    Some(s::files_not_looked_up(&sources))
}

/// Add what was chosen: the mods as `plan` has it, and `files` by their ways.
fn begin(
    profile: &Profile,
    takes: Takes,
    plan: Option<InstallPlan>,
    files: Vec<(OfferedFile, FileWay)>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Takes::Jars(runs) = takes {
        if let Some(plan) = plan {
            start(profile, runs, plan, cx);
        }
        return;
    }
    let is_copied = |way: &FileWay| matches!(way, FileWay::Pack(_) | FileWay::World);
    let (copied, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|(_, w)| is_copied(w));
    let outcome = Rc::new(RefCell::new(Outcome::default()));
    let mut jobs = Vec::new();
    if let Some(plan) = plan {
        // What they need comes along, and is told before it does.
        let known = plan.mods.iter().filter(|m| m.required_by.is_none());
        let known = known.map(|m| m.project.title.clone());
        let on = plan.switch_on.iter().map(|m| m.title.clone());
        let new = known.chain(plan.jars.iter().map(|j| j.title.clone()));
        let new = new.chain(on).collect();
        outcome.borrow_mut().added.insert(Place::Mods, new);
        jobs.push(start(profile, PackRuns::Client, plan, cx));
    }
    if !copied.is_empty() {
        jobs.push(start_copying(profile, copied, outcome.clone(), cx));
    }
    outcome.borrow_mut().waits_for = jobs.len();
    for job in jobs {
        let (outcome, profile) = (outcome.clone(), profile.clone());
        let mut is_done = false;
        let handle = window.window_handle();
        cx.observe(&job, move |job, cx| {
            let state = job.read(cx).state.clone();
            if is_done || state.is_running() {
                return;
            }
            is_done = true;
            let is_mods = job.read(cx).kind == JobKind::Mods;
            let mut o = outcome.borrow_mut();
            o.waits_for -= 1;
            if state != JobState::Succeeded && is_mods {
                o.added.remove(&Place::Mods);
            }
            if let JobState::Failed(problem) = state {
                o.problems.push(problem.full_text());
            }
            if o.waits_for == 0 {
                let told = std::mem::take(&mut *o);
                drop(o);
                let profile = profile.clone();
                handle
                    .update(cx, |_, window, cx| tell(&profile, told, window, cx))
                    .ok();
            }
        })
        .detach();
    }
    if let Some((pack, way)) = others.into_iter().find(|(_, w)| *w != FileWay::Leave) {
        match way {
            FileWay::NewProfile => {
                add_profile::open_with_pack(PackSource::File(pack.path), window, cx)
            }
            _ => add_dialog::open_with_pack(profile, pack.path, window, cx),
        }
    }
}

/// Where in a profile something went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Mods,
    ResourcePacks,
    Shaders,
    Worlds,
}

impl Place {
    fn tab(self) -> ProfileTab {
        match self {
            Place::Mods => ProfileTab::Mods,
            Place::ResourcePacks => ProfileTab::ResourcePacks,
            Place::Shaders => ProfileTab::Shaders,
            Place::Worlds => ProfileTab::Worlds,
        }
    }
}

/// What came of the files that were added together.
#[derive(Debug, Default)]
struct Outcome {
    /// How many jobs are still at it.
    waits_for: usize,
    /// What went where.
    added: BTreeMap<Place, Vec<String>>,
    /// Shader packs are there that no mod loads.
    needs_shader_mod: bool,
    problems: Vec<String>,
}

/// Copy packs and worlds into `profile`, as a job.
fn start_copying(
    profile: &Profile,
    files: Vec<(OfferedFile, FileWay)>,
    outcome: Rc<RefCell<Outcome>>,
    cx: &mut App,
) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let spec = JobSpec {
        kind: JobKind::Files,
        title: s::job_files(&profile.name),
        profile: Some(profile.id.clone()),
        stop: None,
    };
    let work = move |r: &Reporter<CopyProgress>| -> (AddedFiles, bool) {
        let launcher = services.launcher_for(&profile);
        let done = launcher.add_files(&profile, &files, &|p| {
            r.emit(p);
            !r.cancel.is_cancelled()
        });
        let is_shader = |a: &AddedFile| matches!(a, AddedFile::Pack(PackKind::Shader, _));
        let needs_mod = done.added.iter().any(is_shader)
            && launcher
                .shader_support(&profile)
                .is_ok_and(|support| support.shader_mod.is_none());
        (done, needs_mod)
    };
    let done = move |job: &mut Job, (done, needs_mod): (AddedFiles, bool), _: &mut Context<Job>| {
        let mut outcome = outcome.borrow_mut();
        outcome.needs_shader_mod = needs_mod;
        for added in done.added {
            let (place, name) = match added {
                AddedFile::Pack(PackKind::ResourcePack, name) => (Place::ResourcePacks, name),
                AddedFile::Pack(PackKind::Shader, name) => (Place::Shaders, name),
                AddedFile::World(world) => (Place::Worlds, world.name),
            };
            job.notes.push(s::added_to(tab_label(place.tab()), &name));
            outcome.added.entry(place).or_default().push(name);
        }
        if done.failed.iter().any(|(_, e)| is_cancelled(e)) {
            return JobState::Cancelled;
        }
        let mut failed = done.failed.into_iter().map(|(title, e)| {
            let problem = Problem::from_error(&e);
            (title, problem)
        });
        let Some((_, first)) = failed.next() else {
            return JobState::Succeeded;
        };
        // The first is told as the job's own.
        let others = failed.map(|(_, p)| p.full_text());
        outcome.problems.extend(others);
        JobState::Failed(first)
    };
    AppState::jobs(cx).update(cx, |jobs: &mut models::jobs::JobsModel, cx| {
        let copying = |job: &mut Job, p: CopyProgress| job.progress.copying(s::COPYING_FILES, &p);
        jobs.start(spec, work, copying, done, cx)
    })
}

/// Say what went where, unless the user sees it.
fn tell(profile: &Profile, outcome: Outcome, window: &mut Window, cx: &mut App) {
    for problem in outcome.problems {
        window.push_notification(Notification::error(problem), cx);
    }
    let shows = |place: &Place| AppState::shows_tab(&profile.id, place.tab(), cx);
    let mut added = outcome.added;
    added.retain(|_, names| !names.is_empty());
    // The list there shows new mods as they come.
    if added.is_empty() || (added.len() == 1 && added.keys().all(|p| *p == Place::Mods && shows(p)))
    {
        return;
    }
    let lines: Vec<_> = added
        .into_iter()
        .map(|(place, names)| {
            let text = s::added_to(tab_label(place.tab()), &s::some_names(&names));
            let needs = place == Place::Shaders && outcome.needs_shader_mod;
            (place, text, needs, shows(&place))
        })
        .collect();
    let id = profile.id.clone();
    let note =
        Notification::new()
            .with_type(NotificationType::Success)
            .title(s::files_added(&profile.name))
            // One with buttons is not to go while the pointer is on its way.
            .autohide(lines.iter().all(|(_, _, _, shown)| *shown))
            .content(move |_, _, cx| {
                let lines =
                    lines.iter().map(|(place, text, needs, shown)| {
                        let (id, tab) = (id.clone(), place.tab());
                        let show = cx.listener(move |note: &mut Notification, _, window, cx| {
                            AppState::show_tab(&id, tab, window, cx);
                            note.dismiss(window, cx);
                        });
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(v_flex().flex_1().min_w_0().child(text.clone()).when(
                                *needs,
                                |d| {
                                    d.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(s::PACK_NEEDS_SHADER_MOD),
                                    )
                                },
                            ))
                            .when(!shown, |d| {
                                let id = SharedString::from(format!("show-{}", tab_label(tab)));
                                d.child(
                                    Button::new(id)
                                        .xsmall()
                                        .outline()
                                        .label(s::SHOW)
                                        .on_click(show),
                                )
                            })
                    });
                v_flex()
                    .gap_2()
                    .text_sm()
                    .children(lines)
                    .into_any_element()
            });
    say(note, window, cx);
}

struct FilesView {
    profile: Profile,
    takes: Takes,
    offer: OfferedFiles,
    /// What is to be done with each jar.
    ways: Vec<JarWay>,
    /// What is to be done with each other file.
    file_ways: Vec<FileWay>,
    /// What the ways of the jars do. `None` while that is being found out.
    update: Option<Result<ModUpdate, Problem>>,
    /// Counts what was chosen, for an answer about an earlier choice to be
    /// passed over.
    choices: usize,
}

/// Whether the way leads to another dialog, where the modpack is shown.
fn is_modpack(way: FileWay) -> bool {
    matches!(way, FileWay::NewProfile | FileWay::Modpack)
}

impl FilesView {
    fn new(
        profile: Profile,
        takes: Takes,
        offer: OfferedFiles,
        update: Option<ModUpdate>,
        cx: &mut Context<Self>,
    ) -> Self {
        let jobs = AppState::get(cx).jobs.clone();
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        let ways = offer.jars.as_ref().map(OfferedJars::suggested);
        let mut has_modpack = false;
        let suggest = |f: &OfferedFile| match f.ways[0] {
            // There is one dialog for them.
            way if is_modpack(way) && has_modpack => FileWay::Leave,
            way => {
                has_modpack |= is_modpack(way);
                way
            }
        };
        let file_ways = offer.files.iter().map(suggest).collect();
        let mut this = Self {
            profile,
            takes,
            ways: ways.unwrap_or_default(),
            file_ways,
            offer,
            update: update.map(Ok),
            choices: 0,
        };
        if this.update.is_none() {
            this.plan(cx);
        }
        this
    }

    fn choose(&mut self, at: usize, way: JarWay, cx: &mut Context<Self>) {
        self.ways[at] = way;
        self.plan(cx);
    }

    fn choose_file(&mut self, at: usize, way: FileWay, cx: &mut Context<Self>) {
        if is_modpack(way) {
            let others = self.file_ways.iter_mut().filter(|w| is_modpack(**w));
            others.for_each(|w| *w = FileWay::Leave);
        }
        self.file_ways[at] = way;
        cx.notify();
    }

    fn adds_jars(&self) -> bool {
        self.ways.iter().any(|w| *w != JarWay::Leave)
    }

    /// How many go in here, without a modpack.
    fn chosen(&self) -> usize {
        let files = self.file_ways.iter();
        let files = files.filter(|w| **w != FileWay::Leave && !is_modpack(**w));
        self.ways.iter().filter(|w| **w != JarWay::Leave).count() + files.count()
    }

    fn plan(&mut self, cx: &mut Context<Self>) {
        self.choices += 1;
        self.update = None;
        cx.notify();
        if !self.adds_jars() {
            return;
        }
        let choice = self.choices;
        let jars = jars(&self.offer).iter().cloned();
        let chosen: Vec<_> = jars.zip(self.ways.iter().cloned()).collect();
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let runs = self.takes.runs();
        let work = background::run(move || {
            let launcher = services.launcher_for(&profile);
            launcher.plan_jars(runs, &profile, &chosen, true)
        });
        cx.spawn(async move |this, cx| {
            let result = match work.await {
                Ok(result) => result.map_err(|e| Problem::from_error(&e)),
                Err(e) => Err(Problem::new(e)),
            };
            this.update(cx, |this, cx| {
                if this.choices == choice {
                    this.update = Some(result);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether what adding the jars does is known, if any are added.
    fn is_ready(&self) -> bool {
        !self.adds_jars() || matches!(self.update, Some(Ok(_)))
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let adds_modpack = self.file_ways.iter().any(|w| is_modpack(*w));
        if !self.is_ready() || (self.chosen() == 0 && !adds_modpack) {
            return;
        }
        if is_busy(&self.profile, self.takes.runs(), cx) {
            return;
        }
        let plan = match &self.update {
            Some(Ok(update)) if self.adds_jars() => Some(update.plan.clone()),
            _ => None,
        };
        let files = self.offer.files.iter().cloned();
        let files = files.zip(self.file_ways.iter().copied()).collect();
        window.close_dialog(cx);
        begin(&self.profile, self.takes, plan, files, window, cx);
    }

    /// A file with its `chooser` and what is `about` it and new.
    fn render_row(
        &self,
        icon: AnyElement,
        (title, version): (String, Option<String>),
        about: Vec<String>,
        news: Vec<(bool, String)>,
        chooser: AnyElement,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let news = news.into_iter().map(|(is_quiet, text)| {
            let color = match is_quiet {
                true => theme.muted_foreground,
                false => theme.warning,
            };
            div().text_sm().text_color(color).child(text)
        });
        let heading = h_flex()
            .gap_2()
            .text_sm()
            // The name is what the user knows it by, so the version gives way.
            .child(
                div()
                    .flex_shrink_0()
                    .max_w_full()
                    .truncate()
                    .font_medium()
                    .child(title),
            )
            .children(version.map(|v| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(v)
            }));
        h_flex()
            .gap_3()
            .items_start()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(div().flex_1().min_w_0().child(heading))
                            .child(div().flex_none().child(chooser)),
                    )
                    .when(!about.is_empty(), |d| d.child(help(about.join(" · "), cx)))
                    .children(news),
            )
            .into_any_element()
    }

    fn render_jar(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let offer = self.offer.jars.as_ref()?;
        let (jar, way) = (&offer.jars[i], &self.ways[i]);
        let (title, name) = (jar.file.title(), jar.file.name());
        let url = jar.file.published.as_ref();
        let url = url.and_then(|p| p.0.icon_url.as_deref());
        let icon = IconRequest::new(url, Some(jar.file.path.clone()));
        let icon = project_icon(icon.as_ref(), &title, px(32.), cx);
        let source = match &jar.file.published {
            Some(published) => published.0.source.name(),
            None => s::HAND_ADDED_SOURCE,
        };
        let about = [
            (title != name).then_some(name),
            matches!(way, JarWay::Add).then(|| source.to_owned()),
        ];
        let news = jar.news_for(way).map(|news| {
            let is_quiet = matches!(news, JarNews::Installed(_) | JarNews::Double(_));
            (is_quiet, news.message(&offer.target))
        });
        let chooser = match jar.ways.len() {
            1 => only_way(jar.is_there(), cx),
            _ => chooser(
                ("jar-way", i),
                (&jar.ways, way),
                |w| *w == JarWay::Leave,
                way_label,
                move |this, way, cx| this.choose(i, way, cx),
                cx,
            ),
        };
        let version = jar.file.version().map(str::to_owned);
        let (about, news) = (about.into_iter().flatten().collect(), news.collect());
        Some(self.render_row(
            icon.into_any_element(),
            (title, version),
            about,
            news,
            chooser,
            cx,
        ))
    }

    fn render_file(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let (file, way) = (&self.offer.files[i], self.file_ways[i]);
        let cache = ferrite_paths::Layout::new(AppState::get(cx).root.clone()).icon_cache_dir();
        let icon = file.icon.as_deref();
        let icon = icon.and_then(|bytes| icons::from_bytes(bytes, &cache));
        let icon = picture_tile(icon, &file.title, px(32.), cx);
        let name = file.name();
        let what = match way {
            FileWay::Pack(PackKind::ResourcePack) => Some(s::RESOURCE_PACK),
            FileWay::Pack(PackKind::Shader) => Some(s::SHADER_PACK),
            FileWay::World => Some(s::WORLD),
            FileWay::NewProfile | FileWay::Modpack => Some(s::MODPACK),
            FileWay::Leave => None,
        };
        let about = [
            (file.title != name).then_some(name),
            what.map(str::to_owned),
        ];
        let news = file.news_for(way).map(|news| {
            use ferrite_launcher::FileNews as News;
            let is_quiet = matches!(
                news,
                News::OneOf(..)
                    | News::PackThere(_)
                    | News::PackRenamed(_)
                    | News::WorldHere
                    | News::WorldBeside
            );
            (is_quiet, news.message())
        });
        let chooser = match file.ways.len() {
            1 => only_way(file.is_there(), cx),
            _ => chooser(
                ("file-way", i),
                (&file.ways, &way),
                |w| *w == FileWay::Leave,
                |w| file_way_label(*w).to_owned(),
                move |this, way, cx| this.choose_file(i, way, cx),
                cx,
            ),
        };
        self.render_row(
            icon.into_any_element(),
            (file.title.clone(), file.version.clone()),
            about.into_iter().flatten().collect(),
            news.collect(),
            chooser,
            cx,
        )
    }

    /// What adding them does besides, and what would not work then.
    fn render_plan(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.adds_jars() {
            return None;
        }
        let update = match self.update.as_ref() {
            None => return Some(help(s::LOOKING_WHAT_THEY_NEED, cx).into_any_element()),
            Some(Err(p)) => {
                return Some(problem_panel("jars", p, Some(&self.profile), cx).into_any_element());
            }
            Some(Ok(update)) => update,
        };
        // What is said about a file itself is not said again.
        let is_told = |p: &ModProblem| {
            let mut news = jars(&self.offer).iter().flat_map(|j| &j.news);
            news.any(|n| matches!(n, JarNews::OtherGame(q) if q.issue == p.issue))
        };
        let problems: Vec<&ModProblem> = update.problems.iter().filter(|p| !is_told(p)).collect();
        let of = ModsOf::new(&self.profile, PackRuns::Client);
        let lines = besides_lines(&update.plan, &of);
        let panel = v_flex()
            .gap_3()
            .when(!lines.is_empty(), |d| d.child(lines_panel(lines, cx)))
            .children(problem_lines(&problems, &of, cx));
        Some(panel.into_any_element())
    }
}

/// In place of a chooser where there is nothing to choose.
fn only_way(is_there: bool, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(match is_there {
            true => s::INSTALLED,
            false => s::NOT_ADDED,
        })
        .into_any_element()
}

/// A button with a menu of `ways`, of which `now` is chosen. The one that
/// leaves the file out is the last.
fn chooser<W: Clone + PartialEq + 'static>(
    id: (&'static str, usize),
    (ways, now): (&[W], &W),
    leaves: fn(&W) -> bool,
    label: fn(&W) -> String,
    choose: impl Fn(&mut FilesView, W, &mut Context<FilesView>) + Clone + 'static,
    cx: &mut Context<FilesView>,
) -> AnyElement {
    let me = cx.entity().downgrade();
    let (mut ways, now) = (ways.to_vec(), now.clone());
    ways.sort_by_key(leaves);
    Button::new(id)
        .small()
        .outline()
        .label(label(&now))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for way in &ways {
                let (me, to, choose) = (me.clone(), way.clone(), choose.clone());
                let item = PopupMenuItem::new(label(way))
                    .checked(*way == now)
                    .on_click(move |_, _, cx| {
                        let to = to.clone();
                        me.update(cx, |this, cx| choose(this, to, cx)).ok();
                    });
                menu = menu.item(item);
            }
            menu
        })
        .into_any_element()
}

fn file_way_label(way: FileWay) -> &'static str {
    match way {
        FileWay::Pack(PackKind::ResourcePack) => s::ADD_AS_RESOURCE_PACK,
        FileWay::Pack(PackKind::Shader) => s::ADD_AS_SHADER_PACK,
        FileWay::World => s::ADD_AS_WORLD,
        FileWay::NewProfile => s::MAKE_NEW_PROFILE,
        FileWay::Modpack => s::ADD_TO_THIS_PROFILE,
        FileWay::Leave => s::LEAVE_OUT,
    }
}

fn way_label(way: &JarWay) -> String {
    match way {
        JarWay::Add => s::ADD_THIS_FILE.into(),
        JarWay::Instead(version) => s::get_instead(&version.version_number),
        JarWay::SwitchOn => s::SWITCH_IT_ON.into(),
        JarWay::Leave => s::LEAVE_OUT.into(),
    }
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = (0..self.ways.len())
            .filter_map(|i| self.render_jar(i, cx))
            .collect();
        rows.extend((0..self.file_ways.len()).map(|i| self.render_file(i, cx)));
        let hopeless = jars(&self.offer).iter().all(|j| j.ways == [JarWay::Leave])
            && self.offer.files.iter().all(|f| f.ways == [FileWay::Leave]);
        let sound = match &self.update {
            Some(Ok(update)) => is_sound(update),
            _ => true,
        };
        let busy = is_busy(&self.profile, self.takes.runs(), cx);
        let adds_modpack = self.file_ways.iter().any(|w| is_modpack(*w));
        // The list may be longer than what shows of it.
        let add = match self.chosen() {
            0 if adds_modpack => s::NEXT.to_owned(),
            0 | 1 => s::ADD.to_owned(),
            n if self.offer.files.is_empty() => s::add_n_mods(n),
            n => s::add_n_files(n),
        };
        let cancel = Button::new("jars-cancel")
            .ghost()
            .label(if hopeless { s::CLOSE } else { s::CANCEL })
            .on_click(|_, window, cx| window.close_dialog(cx));
        let add = Button::new("add-jars")
            .label(if sound { add } else { s::ADD_ANYWAY.into() })
            .map(|b| if sound { b.primary() } else { b.outline() })
            .loading(self.adds_jars() && self.update.is_none())
            .disabled(!self.is_ready() || busy || (self.chosen() == 0 && !adds_modpack))
            .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx)));
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .id("jars")
                    .max_h(body_height(window))
                    .overflow_y_scroll()
                    .gap_3()
                    .children(not_asked(&self.offer).map(|text| help(text, cx)))
                    .child(v_flex().gap_2().children(rows))
                    .children(self.render_plan(cx)),
            )
            .when(busy && !hopeless, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(IconName::Lock).xsmall())
                        .child(help(locked(self.takes), cx)),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .when(!hopeless, |d| d.child(add)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use ferrite_launcher::{LoaderSetting, ModLoader};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use gpui::{Entity, FileDropEvent, Pixels, Point, TestAppContext, VisualTestContext, point};
    use serde_json::{Value, json};

    use super::*;
    use crate::state::testing::{MODRINTH, TRIES, wait_for, window_with_net};
    use crate::views::mod_change::tests::{game, profile, serve, version};
    use crate::views::shell::{Route, Shell};

    fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file::<_, ()>(*name, Default::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn jar(id: &str, version: &str, depends: Value) -> Vec<u8> {
        let meta = json!({"schemaVersion": 1, "id": id, "version": version, "depends": depends});
        zip(&[("fabric.mod.json", &meta.to_string())])
    }

    fn pack() -> Vec<u8> {
        zip(&[("pack.mcmeta", "{}"), ("assets/a.txt", "a")])
    }

    fn modpack() -> Vec<u8> {
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "2", "name": "Pack",
            "files": [], "dependencies": {"minecraft": "1.20.1", "fabric-loader": "0.16.0"},
        });
        zip(&[("modrinth.index.json", &index.to_string())])
    }

    /// The whole window, with the page of the profile P, which has Fabric.
    /// There is a profile Q too.
    fn window(
        net: MemoryTransport,
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<Shell>, VisualTestContext) {
        net.route(&format!("{MODRINTH}/version_files"), 200, "{}");
        // The Versions tab asks for as long as nothing answers.
        let loaders = "https://meta.fabricmc.net/v2/versions/loader/1.21.1";
        net.route(loaders, 200, "[]");
        let client = Client::new(Arc::new(net));
        let (dir, shell, mut cx) = window_with_net(&["P", "Q"], client, cx, |window, cx| {
            let services = AppState::services(cx);
            let mut p = services.profiles().get("p").unwrap();
            p.loader = Some(LoaderSetting {
                kind: ModLoader::Fabric,
                version: None,
            });
            services.profiles().save(&p).unwrap();
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.put(p, cx));
            Shell::new(Route::Home, window, cx)
        });
        cx.update(|_, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::navigate(Route::Profile("p".into()), cx);
        });
        cx.run_until_parked();
        (dir, shell, cx)
    }

    const PAGE: Point<Pixels> = point(px(700.), px(600.));

    /// Drop files with these names and contents at `position`.
    fn drop_at(
        position: Point<Pixels>,
        files: &[(&str, Vec<u8>)],
        cx: &mut VisualTestContext,
    ) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let paths = files.iter().map(|(name, bytes)| {
            fs::write(dir.path().join(name), bytes).unwrap();
            dir.path().join(name)
        });
        let paths = ExternalPaths(paths.collect());
        cx.simulate_resize(gpui::size(px(1200.), px(800.)));
        cx.run_until_parked();
        cx.simulate_event(FileDropEvent::Entered { position, paths });
        cx.simulate_event(FileDropEvent::Submit { position });
        dir
    }

    fn names(folder: &Path) -> Vec<String> {
        let names = fs::read_dir(folder).into_iter().flatten();
        let mut names: Vec<String> = names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn is_quiet(cx: &App) -> bool {
        AppState::get(cx).jobs.read(cx).running(cx).next().is_none()
    }

    fn wait_for_dialog(cx: &mut VisualTestContext) {
        for _ in 0..TRIES {
            cx.run_until_parked();
            if cx.update(|w, cx| w.has_active_dialog(cx)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no dialog");
    }

    /// The dialog about `paths`.
    fn open_view(paths: Vec<PathBuf>, cx: &mut VisualTestContext) -> Entity<FilesView> {
        cx.update(|_, cx| {
            let p = profile(cx);
            let launcher = AppState::services(cx).launcher_for(&p);
            let offer = launcher.offer_files(&p, &paths).unwrap();
            cx.new(|cx| FilesView::new(p, Takes::All, offer, None, cx))
        })
    }

    #[gpui::test]
    fn files_that_fit_go_where_they_belong_from_any_tab(cx: &mut TestAppContext) {
        let (_dir, _shell, mut cx) = window(MemoryTransport::new(), cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        for (i, tab) in ProfileTab::ALL.iter().enumerate() {
            cx.update(|window, cx| AppState::show_tab("p", *tab, window, cx));
            wait_for(cx, is_quiet);
            let name = format!("{i}.zip");
            let pack = zip(&[("pack.mcmeta", "{}"), ("assets/a.txt", &name)]);
            let _downloads = drop_at(PAGE, &[(&name, pack)], cx);
            let there = game.join("resourcepacks").join(&name);
            wait_for(cx, |cx| there.exists() && is_quiet(cx));
            cx.run_until_parked();
            // The tab stays, and what happened is said.
            assert!(cx.update(|_, cx| AppState::shows_tab("p", *tab, cx)));
            assert!(!cx.update(|w, cx| w.has_active_dialog(cx)));
        }
    }

    #[gpui::test]
    fn several_kinds_in_one_drop(cx: &mut TestAppContext) {
        let (_dir, _shell, mut cx) = window(MemoryTransport::new(), cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        let files = [
            ("one.jar", jar("one", "1", json!({"two": "*"}))),
            ("two.jar", jar("two", "1", json!({"minecraft": "1.21.1"}))),
            ("look.zip", pack()),
            ("light.zip", zip(&[("light/shaders/a.fsh", "x")])),
            ("map.zip", zip(&[("Island/level.dat", "x")])),
        ];
        let _downloads = drop_at(PAGE, &files, cx);
        let saves = game.join("saves");
        wait_for(cx, |cx| {
            names(&game.join("mods")).len() == 2 && names(&saves) == ["Island"] && is_quiet(cx)
        });
        assert_eq!(names(&game.join("mods")), ["one.jar", "two.jar"]);
        assert_eq!(names(&game.join("resourcepacks")), ["look.zip"]);
        assert_eq!(names(&game.join("shaderpacks")), ["light.zip"]);
        assert!(!cx.update(|w, cx| w.has_active_dialog(cx)));
        cx.run_until_parked();
        let notes = cx.update(|w, cx| w.notifications(cx).len());
        assert_eq!(notes, 1, "one word about all of them");
    }

    #[gpui::test]
    fn what_does_not_fit_is_told_before_anything_is_copied(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        let lib = jar("lib", "1", json!({}));
        let mut published = version("lib", 1, &[]);
        published["files"][0]["size"] = lib.len().into();
        serve(&net, "lib", &[published]);
        net.route(&format!("{MODRINTH}/lib-1.jar"), 200, lib);
        let (_dir, _shell, mut cx) = window(net, cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        let files = [
            ("old.jar", jar("old", "1", json!({"minecraft": "1.20"}))),
            ("text.jar", b"text".to_vec()),
            ("app.jar", jar("app", "1", json!({"lib": "*"}))),
            ("look.zip", pack()),
            ("either.zip", zip(&[("pack.mcmeta", "{}")])),
        ];
        let downloads = drop_at(PAGE, &files, cx);
        wait_for_dialog(cx);
        assert!(names(&game.join("mods")).is_empty());
        assert!(names(&game.join("resourcepacks")).is_empty());

        let paths = files.iter().map(|(name, _)| downloads.path().join(name));
        let view = open_view(paths.collect(), cx);
        let planned = |v: &FilesView| matches!(v.update, Some(Ok(_)));
        wait_for(cx, |cx| planned(view.read(cx)));
        let resources = FileWay::Pack(PackKind::ResourcePack);
        view.read_with(cx, |v, _| {
            assert_eq!(v.ways, [JarWay::Leave, JarWay::Leave, JarWay::Add]);
            assert_eq!(v.file_ways, [resources, FileWay::Leave]);
            assert_eq!(v.chosen(), 2);
            let Some(Ok(update)) = &v.update else {
                unreachable!()
            };
            let of = ModsOf::new(&v.profile, PackRuns::Client);
            let besides = besides_lines(&update.plan, &of);
            assert_eq!(besides.len(), 1);
            assert_eq!(besides[0].text, "Add lib 1 (required by app)");
            assert!(!besides[0].warning && besides[0].icon.is_some());
        });
        // The one for another game goes in all the same.
        cx.update(|_, cx| view.update(cx, |v, cx| v.choose(0, JarWay::Add, cx)));
        assert!(!view.read_with(cx, |v, _| v.is_ready()));
        wait_for(cx, |cx| planned(view.read(cx)));
        cx.update(|_, cx| view.update(cx, |v, cx| v.choose_file(1, resources, cx)));
        cx.update(|window, cx| view.update(cx, |v, cx| v.accept(window, cx)));
        wait_for(cx, |cx| {
            names(&game.join("mods")).len() == 3
                && names(&game.join("resourcepacks")).len() == 2
                && is_quiet(cx)
        });
        let mods = names(&game.join("mods"));
        assert_eq!(mods, ["app.jar", "lib-1.jar", "old.jar"]);
    }

    #[gpui::test]
    fn a_modpack_is_asked_about_and_only_one(cx: &mut TestAppContext) {
        let (_dir, _shell, mut cx) = window(MemoryTransport::new(), cx);
        let cx = &mut cx;
        let files = [("a.mrpack", modpack()), ("b.mrpack", modpack())];
        let downloads = drop_at(PAGE, &files, cx);
        wait_for_dialog(cx);
        let paths = files.iter().map(|(name, _)| downloads.path().join(name));
        let view = open_view(paths.collect(), cx);
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                assert_eq!(v.file_ways, [FileWay::NewProfile, FileWay::Leave]);
                v.choose_file(1, FileWay::NewProfile, cx);
                assert_eq!(v.file_ways, [FileWay::Leave, FileWay::NewProfile]);
                assert_eq!(v.chosen(), 0);
            })
        });
    }

    #[gpui::test]
    fn a_profile_in_the_list_takes_files_and_other_pages_do_not(cx: &mut TestAppContext) {
        let (dir, _shell, mut cx) = window(MemoryTransport::new(), cx);
        let cx = &mut cx;
        let row = cx.debug_bounds("profile-q").unwrap().center();
        let _downloads = drop_at(row, &[("look.zip", pack())], cx);
        let packs = dir.path().join("instances/q/resourcepacks");
        wait_for(cx, |cx| names(&packs) == ["look.zip"] && is_quiet(cx));
        // The page of P still shows, and it got nothing.
        assert!(cx.update(|_, cx| AppState::shows_profile("p", cx)));
        assert!(names(&dir.path().join("instances/p/resourcepacks")).is_empty());

        cx.update(|_, cx| AppState::navigate(Route::Settings, cx));
        let _downloads = drop_at(PAGE, &[("more.zip", pack())], cx);
        cx.run_until_parked();
        assert!(!cx.update(|w, cx| w.has_active_dialog(cx)));
        // A modpack needs no profile.
        let _downloads = drop_at(PAGE, &[("a.mrpack", modpack())], cx);
        wait_for_dialog(cx);
        assert_eq!(names(&packs), ["look.zip"]);
    }

    #[test]
    fn a_long_list_of_names_is_cut() {
        let names = ["a", "b", "c", "d"].map(str::to_owned);
        assert_eq!(s::some_names(&names[..3]), "a, b, c");
        assert_eq!(s::some_names(&names), "a, b and 2 more");
    }
}
