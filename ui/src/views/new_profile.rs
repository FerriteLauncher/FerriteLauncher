//! A new profile, from nothing or from a template: the first way of the
//! New profile dialog.

use ferrite_app::Problem;
use ferrite_app::flows::profile::{self, SaveError};
use ferrite_app::flows::templates::{self as template_flow, CreateError, Fit, TemplatePlan};
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::{
    GameDir, LauncherError, ModsError, PacksError, PlannedMod, Profile, ProfileEdit, Template,
    VersionCheck,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::groups::group_names;
use super::problem::problem_panel;
use super::shell::Route;
use super::version_fields::{LATEST_RELEASE, VersionFields, label_row};
use crate::background;
use crate::mod_icons::{ModIcon, ModNames};
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirChoice {
    Own,
    Shared,
    Folder,
}

/// How the template's mods and packs fit the chosen version.
enum TemplateFit {
    Planning,
    Ready(Box<TemplatePlan>),
    Failed(Problem),
}

pub struct NewProfileView {
    /// Templates to choose from (after "No template").
    templates: Vec<Template>,
    template_select: Entity<SelectState<Vec<SharedString>>>,
    template: Option<Template>,
    fit: Option<TemplateFit>,
    /// Bumped for each plan, so only the newest one is shown.
    plan_round: u64,
    plan_cancel: CancelToken,
    name: Entity<InputState>,
    /// Groups to choose from (after "No group").
    groups: Vec<String>,
    group_select: Entity<SelectState<Vec<SharedString>>>,
    fields: Entity<VersionFields>,
    dir: DirChoice,
    folder: Entity<InputState>,
    failed_check: Option<VersionCheck>,
    problem: Option<Problem>,
    saving: bool,
}

impl NewProfileView {
    /// `template` is the id of the one that is chosen at first.
    pub fn new(template: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let templates = AppState::get(cx).templates.read(cx).templates.clone();
        let mut names = vec![SharedString::from(s::NO_TEMPLATE)];
        names.extend(templates.iter().map(|t| SharedString::from(t.name.clone())));
        let chosen = template.and_then(|id| templates.iter().position(|t| t.id == id));
        let index = Some(IndexPath::new(chosen.map_or(0, |i| i + 1)));
        let template_select = cx.new(|cx| SelectState::new(names, index, window, cx));
        cx.subscribe_in(
            &template_select,
            window,
            |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                this.take_template(window, cx);
            },
        )
        .detach();
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::PROFILE_NAME_PLACEHOLDER));
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder("/path/to/folder"));
        for field in [&name, &folder] {
            crate::widgets::on_enter(field, window, cx, |this, window, cx| {
                if this.can_create() {
                    this.create(false, window, cx)
                }
            });
        }
        let groups = group_names(cx);
        let mut names = vec![SharedString::from(s::NO_GROUP)];
        names.extend(groups.iter().map(|g| SharedString::from(g.clone())));
        let first = Some(IndexPath::new(0));
        let group_select = cx.new(|cx| SelectState::new(names, first, window, cx));
        let fields = cx.new(|cx| VersionFields::new(LATEST_RELEASE.into(), None, None, window, cx));
        let mut last = fields.read(cx).values();
        cx.observe(&fields, move |this, fields, cx| {
            // A changed version makes an earlier check outdated.
            let now = fields.read(cx).values();
            if now != last {
                last = now;
                this.failed_check = None;
                this.replan(cx);
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            templates,
            template_select,
            template: None,
            fit: None,
            plan_round: 0,
            plan_cancel: CancelToken::default(),
            name,
            groups,
            group_select,
            fields,
            dir: DirChoice::Own,
            folder,
            failed_check: None,
            problem: None,
            saving: false,
        };
        this.take_template(window, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |n, cx| n.focus(window, cx));
    }

    #[cfg(test)]
    pub fn typed_name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// Use the template chosen in the list (or none).
    fn take_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = self
            .template_select
            .read(cx)
            .selected_index(cx)
            .map_or(0, |i| i.row);
        let template = row
            .checked_sub(1)
            .and_then(|i| self.templates.get(i))
            .cloned();
        if template.as_ref().map(|t| &t.id) == self.template.as_ref().map(|t| &t.id) {
            return;
        }
        let loader = template.as_ref().map(|t| t.loader);
        self.fields
            .update(cx, |f, cx| f.set_template_loader(loader, window, cx));
        self.template = template;
        self.failed_check = None;
        self.problem = None;
        self.replan(cx);
        cx.notify();
    }

    /// The group chosen in the list, if any.
    fn group(&self, cx: &App) -> Option<String> {
        let row = self.group_select.read(cx).selected_index(cx)?.row;
        self.groups.get(row.checked_sub(1)?).cloned()
    }

    fn game_dir(&self, cx: &App) -> Result<GameDir, Problem> {
        Ok(match self.dir {
            DirChoice::Own => GameDir::Instance,
            DirChoice::Shared => GameDir::Shared,
            DirChoice::Folder => {
                let path = std::path::PathBuf::from(self.folder.read(cx).value().trim());
                if !path.is_absolute() {
                    return Err(Problem::new(s::FOLDER_MUST_BE_ABSOLUTE));
                }
                GameDir::Custom { path }
            }
        })
    }

    /// Find out again which of the template's mods and packs fit.
    fn replan(&mut self, cx: &mut Context<Self>) {
        self.plan_cancel.cancel();
        self.plan_round += 1;
        let Some(template) = self.template.clone() else {
            self.fit = None;
            return;
        };
        let Ok(game_dir) = self.game_dir(cx) else {
            self.fit = None;
            return;
        };
        let round = self.plan_round;
        let cancel = CancelToken::default();
        self.plan_cancel = cancel.clone();
        let name = self.name.read(cx).value().trim().to_owned();
        let version = self.fields.read(cx).version.clone();
        let services = AppState::services(cx);
        let work = background::run(move || {
            template_flow::plan(
                &services.launcher(),
                &template,
                &name,
                &version,
                game_dir,
                false,
                &cancel,
            )
        });
        self.fit = Some(TemplateFit::Planning);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if this.plan_round != round {
                    return;
                }
                this.fit = Some(match result {
                    Ok(Ok(plan)) => TemplateFit::Ready(Box::new(plan)),
                    Ok(Err(LauncherError::Cancelled)) => return,
                    Ok(Err(e)) => TemplateFit::Failed(Problem::from_error(&e)),
                    Err(e) => TemplateFit::Failed(Problem::new(e)),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Make the profile from the template's plan, then install the plan
    /// as a job.
    fn create_from_template(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(template), Some(TemplateFit::Ready(plan))) = (&self.template, &self.fit) else {
            return;
        };
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.problem = Some(Problem::new(s::NAME_REQUIRED));
            cx.notify();
            return;
        }
        let mut plan = (**plan).clone();
        plan.profile.group = self.group(cx);
        if plan.profile.name != name {
            // Typed after the plan was made; the id follows the name.
            plan.profile.name = name;
            plan.profile.id = AppState::services(cx)
                .profiles()
                .free_id(&plan.profile.name);
        }
        let template = template.clone();
        let services = AppState::services(cx);
        let t = template.clone();
        let work = background::run(move || {
            template_flow::create(
                &services.launcher(),
                &t,
                plan,
                force,
                &CancelToken::default(),
            )
        });
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok((profile, plan))) => {
                        let id = profile.id.clone();
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(profile.clone(), cx));
                        AppState::navigate(Route::Profile(id), cx);
                        window.close_dialog(cx);
                        let left: Vec<&str> = plan.left_out().map(|f| f.title.as_str()).collect();
                        if !left.is_empty() {
                            let minecraft = plan.minecraft.as_deref().unwrap_or(&profile.version);
                            window.push_notification(
                                Notification::warning(s::template_left_out(minecraft, &left)),
                                cx,
                            );
                        }
                        if !plan.mods.is_empty() || !plan.packs.is_empty() {
                            start_template_install(&profile, template, plan, cx);
                        }
                    }
                    Ok(Err(CreateError::Save(SaveError::VersionCheckFailed(check)))) => {
                        this.failed_check = Some(check)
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

    fn render_fit(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let template = self.template.as_ref()?;
        let fit = self.fit.as_ref()?;
        let body = match fit {
            TemplateFit::Planning => help(s::CHECKING_TEMPLATE, cx).into_any_element(),
            TemplateFit::Failed(p) => problem_panel("template-fit", p, None, cx).into_any_element(),
            TemplateFit::Ready(plan) if plan.items_unchecked || !plan.check.is_ok() => {
                check_panel(&plan.check, cx).into_any_element()
            }
            TemplateFit::Ready(plan) => {
                let minecraft = plan
                    .minecraft
                    .clone()
                    .unwrap_or_else(|| plan.profile.version.clone());
                let fitting = plan.fits.iter().filter(|f| f.fits()).count();
                let mut rows = v_flex().gap_1();
                for f in &plan.fits {
                    let (icon, color, text) = match &f.fit {
                        Fit::Version(v) => (IconName::CircleCheck, theme.success, v.clone()),
                        Fit::NoVersion => (
                            IconName::CircleX,
                            theme.warning,
                            s::NO_FITTING_VERSION_SHORT.to_owned(),
                        ),
                        Fit::Manual { .. } => (
                            IconName::TriangleAlert,
                            theme.warning,
                            s::MANUAL_DOWNLOAD_ONLY.to_owned(),
                        ),
                        Fit::Failed(why) => {
                            (IconName::TriangleAlert, theme.danger, s::not_looked_up(why))
                        }
                    };
                    rows = rows.child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .child(Icon::new(icon).small().text_color(color))
                            .child(
                                ModIcon::from_url(&f.title, f.icon_url.as_deref())
                                    .with_title()
                                    .w(px(220.))
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .w(px(90.))
                                    .text_color(theme.muted_foreground)
                                    .child(s::item_kind(f.kind.singular())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .text_color(if f.fits() {
                                        theme.muted_foreground
                                    } else {
                                        color
                                    })
                                    .child(text),
                            ),
                    );
                }
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(s::template_fit_summary(
                        fitting,
                        plan.fits.len(),
                        &minecraft,
                    )))
                    .when(!plan.fits.is_empty(), |d| {
                        d.child(
                            div()
                                .id("template-fit")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .child(rows),
                        )
                    })
                    .when(plan.dependencies() > 0, |d| {
                        let added = plan.mods.mods.iter().filter(|m| !m.explicit);
                        let icon = |m: &PlannedMod| {
                            let p = &m.project;
                            let name = format!("{} {}", p.title, m.version.version_number);
                            ModIcon::from_url(name, p.icon_url.as_deref())
                        };
                        d.child(help(s::TEMPLATE_DEPENDENCIES, cx))
                            .child(ModNames::new(added.map(icon).collect()).text_xs())
                    })
                    .children(
                        plan.notes
                            .iter()
                            .chain(&plan.mods.notes)
                            .map(|n| help(n.clone(), cx)),
                    )
                    .children(plan.mods.missing.iter().map(|m| {
                        div()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(m.to_string())
                    }))
                    .into_any_element()
            }
        };
        Some(
            v_flex()
                .gap_2()
                .p_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(template.summary()),
                )
                .child(body)
                .into_any_element(),
        )
    }

    /// Whether Create can be used: "Create anyway" is for what failed the
    /// version check, and a template is planned first.
    fn can_create(&self) -> bool {
        let template_fits = match &self.fit {
            Some(TemplateFit::Ready(plan)) => plan.check.is_ok(),
            _ => self.template.is_none(),
        };
        !self.saving && self.failed_check.is_none() && template_fits
    }

    fn create(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.template.is_some() {
            self.create_from_template(force, window, cx);
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.problem = Some(Problem::new(s::NAME_REQUIRED));
            cx.notify();
            return;
        }
        let game_dir = match self.dir {
            DirChoice::Own => GameDir::Instance,
            DirChoice::Shared => GameDir::Shared,
            DirChoice::Folder => {
                let path = std::path::PathBuf::from(self.folder.read(cx).value().trim());
                if !path.is_absolute() {
                    self.problem = Some(Problem::new(s::FOLDER_MUST_BE_ABSOLUTE));
                    cx.notify();
                    return;
                }
                GameDir::Custom { path }
            }
        };
        let f = self.fields.read(cx);
        let version = f.version.clone();
        let edit = ProfileEdit {
            loader: Some(f.loader),
            loader_version: f.loader_version.clone().map(Some),
            game_dir: Some(game_dir),
            group: Some(self.group(cx)),
            ..Default::default()
        };
        let services = AppState::services(cx);
        let work = background::run(move || {
            profile::create(&services.launcher(), &name, &version, &edit, force)
        });
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(saved)) => {
                        let id = saved.profile.id.clone();
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(saved.profile, cx));
                        AppState::navigate(Route::Profile(id), cx);
                        window.close_dialog(cx);
                        for w in saved.check.iter().flat_map(|c| &c.warnings) {
                            window.push_notification(Notification::warning(w.clone()), cx);
                        }
                    }
                    Ok(Err(SaveError::VersionCheckFailed(check))) => {
                        this.failed_check = Some(check)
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
}

impl Render for NewProfileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dirs = [
            (DirChoice::Own, s::DIR_OWN),
            (DirChoice::Shared, s::DIR_SHARED),
            (DirChoice::Folder, s::DIR_FOLDER),
        ];
        let template_failed = matches!(
            &self.fit,
            Some(TemplateFit::Ready(p)) if !p.check.is_ok()
        );
        let fit = self.render_fit(cx);
        v_flex()
            .gap_3()
            .child(label_row(
                s::TEMPLATE,
                div()
                    .w(px(320.))
                    .child(Select::new(&self.template_select).small()),
            ))
            .child(label_row(
                s::PROFILE_NAME,
                div().w(px(320.)).child(Input::new(&self.name).small()),
            ))
            .when(!self.groups.is_empty(), |d| {
                d.child(label_row(
                    s::GROUP,
                    div()
                        .w(px(320.))
                        .child(Select::new(&self.group_select).small()),
                ))
            })
            .child(self.fields.clone())
            .child(label_row(
                s::GAME_FOLDER,
                ButtonGroup::new("game-dir")
                    .outline()
                    .small()
                    .children(dirs.iter().enumerate().map(|(i, (d, label))| {
                        Button::new(("dir", i))
                            .label(*label)
                            .selected(*d == self.dir)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.dir = [DirChoice::Own, DirChoice::Shared, DirChoice::Folder][*i];
                            this.replan(cx);
                            cx.notify();
                        }
                    })),
            ))
            .when(self.dir == DirChoice::Folder, |d| {
                d.child(label_row(
                    "",
                    div().w(px(320.)).child(Input::new(&self.folder).small()),
                ))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match self.dir {
                        DirChoice::Own => s::DIR_OWN_HELP,
                        DirChoice::Shared => s::DIR_SHARED_HELP,
                        DirChoice::Folder => s::DIR_FOLDER_HELP,
                    }),
            )
            .children(fit)
            .when_some(self.failed_check.clone(), |d, check| {
                d.child(check_panel(&check, cx))
            })
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("new-profile", &p, None, cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .when(self.failed_check.is_some() || template_failed, |d| {
                        d.child(
                            Button::new("create-anyway")
                                .outline()
                                .label(s::CREATE_ANYWAY)
                                .disabled(self.saving)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.create(true, window, cx)
                                    }),
                                ),
                        )
                    })
                    .child(
                        Button::new("create")
                            .primary()
                            .label(s::CREATE)
                            .loading(self.saving)
                            .disabled(!self.can_create())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create(false, window, cx)),
                            ),
                    ),
            )
    }
}

/// The errors and warnings of a version check that failed.
pub fn check_panel(check: &VersionCheck, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap_1()
        .p_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.danger.opacity(0.5))
        .bg(theme.danger.opacity(0.08))
        .child(
            div()
                .text_sm()
                .text_color(theme.danger)
                .child(s::VERSIONS_CANNOT_WORK),
        )
        .children(
            check
                .errors
                .iter()
                .map(|e| div().text_xs().child(e.clone())),
        )
        .children(
            check
                .warnings
                .iter()
                .map(|w| div().text_xs().text_color(theme.warning).child(w.clone())),
        )
}

/// Download a template's planned mods and packs into the profile made
/// from it, as a job.
fn start_template_install(
    profile: &Profile,
    template: Template,
    plan: TemplatePlan,
    cx: &mut App,
) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let spec = JobSpec {
        kind: JobKind::Mods,
        title: s::job_template(&profile.name),
        profile: Some(profile.id.clone()),
        stop: None,
    };
    AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<ferrite_net::download::Progress>| {
                let launcher = services.launcher_for(&profile);
                template_flow::install(&launcher, &template, &profile, &plan, &r.cancel, &|p| {
                    r.emit(p.clone())
                })
            },
            |job, p| job.progress.download(s::DOWNLOADING_TEMPLATE, &p),
            |job, result, _| match result {
                Ok(done) => {
                    job.notes.push(s::template_installed(done.mods, done.packs));
                    JobState::Succeeded
                }
                Err(
                    LauncherError::Mods(ModsError::Download(
                        ferrite_net::download::DownloadError::Cancelled,
                    ))
                    | LauncherError::Packs(PacksError::Download(
                        ferrite_net::download::DownloadError::Cancelled,
                    )),
                ) => JobState::Cancelled,
                Err(e) => JobState::Failed(Problem::from_error(&e)),
            },
            cx,
        )
    })
}
