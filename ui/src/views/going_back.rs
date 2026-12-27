//! The commits of a history in the History and Server tabs, and the
//! dialog that says what going back to one changes, lets the player choose
//! what goes back, and does it.

use std::collections::HashMap;

use ferrite_app::Problem;
use ferrite_app::flows::history::{
    GoingBack, HistoryCommit, HistoryKind, HistoryPart, LOG_PAGE, PartChange, default_parts,
    worlds_at_risk,
};
use ferrite_launcher::{LauncherError, Profile, WentBack};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::history_tab::busy_key;
use super::menu;
use super::problem::problem_panel;
use crate::background;
use crate::mod_icons::ModIcon;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

/// The most lines shown for one part of a commit.
const MOST_IN_COMMIT: usize = 20;
/// The same in the dialog, where all parts show at once.
const MOST_IN_DIALOG: usize = 6;

/// A list of commits, a page at a time.
pub struct CommitList {
    id: String,
    kind: HistoryKind,
    commits: Vec<HistoryCommit>,
    /// There may be older ones.
    more: bool,
    loading: bool,
    problem: Option<Problem>,
    /// The hash of the commit that shows what it changed.
    open: Option<String>,
    /// What the commits changed by name, as far as somebody looked.
    changes: HashMap<String, Vec<PartChange>>,
}

impl CommitList {
    pub fn new(id: String, kind: HistoryKind, cx: &mut Context<Self>) -> Self {
        // A running game or job takes the buttons away.
        let jobs = AppState::jobs(cx);
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        Self {
            id,
            kind,
            commits: Vec::new(),
            more: false,
            loading: false,
            problem: None,
            open: None,
            changes: HashMap::new(),
        }
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    /// Read as many commits as show now, from the newest one.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.read(self.commits.len().max(LOG_PAGE), cx);
    }

    fn read(&mut self, count: usize, cx: &mut Context<Self>) {
        let Some(p) = self.profile(cx) else { return };
        let (services, kind) = (AppState::services(cx), self.kind);
        let work =
            background::run(move || services.launcher_for(&p).history_log(&p, kind, 0, count));
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                this.problem = None;
                match result {
                    Ok(Ok(commits)) => {
                        this.more = commits.len() == count;
                        this.commits = commits;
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

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(commit) = self.commits.get(index).cloned() else {
            return;
        };
        let hash = commit.commit.hash.clone();
        cx.notify();
        if self.open.as_ref() == Some(&hash) {
            self.open = None;
            return;
        }
        self.open = Some(hash.clone());
        let Some(p) = self
            .profile(cx)
            .filter(|_| !self.changes.contains_key(&hash))
        else {
            return;
        };
        let (services, kind) = (AppState::services(cx), self.kind);
        let work = background::run(move || {
            let launcher = services.launcher_for(&p);
            launcher.commit_changes(&p, kind, &commit)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(changes)) => {
                        this.changes.insert(hash, changes);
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

    fn row(
        &self,
        index: usize,
        profile: &Profile,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let c = &self.commits[index];
        let open = self.open.as_ref() == Some(&c.commit.hash);
        let now = ferrite_accounts::auth::now_unix();
        let (p, kind, hash) = (profile.clone(), self.kind, c.commit.hash.clone());
        let for_menu = (cx.entity().downgrade(), p.clone(), hash.clone());
        let head = h_flex()
            .id(("commit", index))
            .debug_selector(|| format!("commit-{index}"))
            .gap_2()
            .px_2()
            .py_1p5()
            .cursor_pointer()
            .hover(|d| d.bg(theme.muted.opacity(0.5)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .small()
                .text_color(theme.muted_foreground),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(c.commit.subject.clone()))
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(s::commit_line(
                                &s::ago(c.commit.time, now),
                                c.commit.short_hash(),
                                &c.parts,
                            )),
                    ),
            )
            .child(
                Button::new(("go-back", index))
                    .xsmall()
                    .outline()
                    .icon(Icon::new(IconName::Undo2))
                    .label(s::GO_BACK_TO)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        open_dialog(&p, kind, &hash, window, cx);
                    }),
            )
            .context_menu(move |menu, _, _| {
                let (list, p, hash) = for_menu.clone();
                let copy = menu::copy_text(s::COPY_COMMIT, hash.clone());
                let back = menu::entry(IconName::Undo2, s::GO_BACK_TO, move |window, cx| {
                    open_dialog(&p, kind, &hash, window, cx);
                });
                let (icon, label) = match open {
                    true => (IconName::ChevronDown, s::HIDE_CHANGES),
                    false => (IconName::ChevronRight, s::SHOW_CHANGES),
                };
                let show = menu::entry(icon, label, move |_, cx| {
                    list.update(cx, |this, cx| this.toggle(index, cx)).ok();
                });
                menu.item(back.disabled(busy))
                    .item(show)
                    .separator()
                    .item(copy)
            });
        v_flex()
            .child(head)
            .when(open, |d| {
                let changes = self.changes.get(&c.commit.hash);
                d.child(
                    v_flex()
                        .pl_8()
                        .pr_2()
                        .pb_2()
                        .gap_1p5()
                        .child(help(c.commit.date.clone(), cx))
                        .when(changes.is_none(), |d| d.child(help(s::LOADING, cx)))
                        .children(changes.into_iter().flatten().map(|part| {
                            v_flex()
                                .gap_0p5()
                                .child(div().text_xs().font_medium().child(s::part_title(part)))
                                .children(told(s::part_lines(part, MOST_IN_COMMIT), part, cx))
                        })),
                )
            })
            .into_any_element()
    }
}

impl Render for CommitList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx).filter(|_| !self.commits.is_empty()) else {
            let problem = self.problem.as_ref();
            return v_flex()
                .children(problem.map(|p| problem_panel("commits", p, None, cx)))
                .into_any_element();
        };
        let key = busy_key(&self.id, self.kind);
        let busy = AppState::get(cx).jobs.read(cx).profile_busy(&key, cx);
        let rows: Vec<AnyElement> = (0..self.commits.len())
            .map(|i| self.row(i, &profile, busy, cx))
            .collect();
        let shown = self.commits.len();
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .children(rows.into_iter().enumerate().map(|(i, row)| {
                        div()
                            .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                            .child(row)
                    })),
            )
            .when(self.more, |d| {
                d.child(
                    h_flex().child(
                        Button::new("older-commits")
                            .small()
                            .ghost()
                            .label(s::OLDER_COMMITS)
                            .loading(self.loading)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.read(shown + LOG_PAGE, cx);
                            })),
                    ),
                )
            })
            .children(
                self.problem
                    .as_ref()
                    .map(|p| problem_panel("commits", p, Some(&profile), cx)),
            )
            .into_any_element()
    }
}

/// The lines about `part`, those about a mod or a pack with its picture.
fn told(lines: Vec<s::Told>, part: &PartChange, cx: &App) -> Vec<AnyElement> {
    let pictures = matches!(part.part, HistoryPart::Mods | HistoryPart::Packs);
    let line = |l: s::Told| {
        let about = l.about.filter(|_| pictures);
        let text = help(l.text, cx);
        match about {
            Some(i) => {
                let icon = ModIcon::from_url(&i.name, i.icon_url.as_deref());
                icon.size(px(16.)).beside(text).into_any_element()
            }
            None => text.into_any_element(),
        }
    };
    lines.into_iter().map(line).collect()
}

/// Say what going back to the commit `hash` changes, and do it when the
/// player says so.
fn open_dialog(
    profile: &Profile,
    kind: HistoryKind,
    hash: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<GoBackView> {
    let services = AppState::services(cx);
    let (p, commit) = (profile.clone(), hash.to_owned());
    let work =
        background::run(move || services.launcher_for(&p).plan_going_back(&p, kind, &commit));
    let view = cx.new(|cx: &mut Context<GoBackView>| {
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(plan)) => {
                        this.chosen = default_parts(&plan);
                        this.plan = Some(plan);
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        GoBackView {
            profile: profile.clone(),
            kind,
            loading: true,
            plan: None,
            chosen: Vec::new(),
            problem: None,
            job: None,
        }
    });
    let shown = view.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::GO_BACK).w(px(600.)).child(shown.clone())
    });
    view
}

struct GoBackView {
    profile: Profile,
    kind: HistoryKind,
    loading: bool,
    plan: Option<GoingBack>,
    chosen: Vec<HistoryPart>,
    problem: Option<Problem>,
    /// Doing it.
    job: Option<Entity<Job>>,
}

impl GoBackView {
    fn choose(&mut self, part: &HistoryPart, on: bool, cx: &mut Context<Self>) {
        self.chosen.retain(|p| p != part);
        if on {
            self.chosen.push(part.clone());
        }
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = &self.plan else { return };
        let (hash, chosen) = (plan.commit.hash.clone(), self.chosen.clone());
        let (profile, kind) = (self.profile.clone(), self.kind);
        let services = AppState::services(cx);
        let spec = JobSpec {
            kind: JobKind::History,
            title: s::job_go_back(&profile.name, kind),
            profile: Some(busy_key(&profile.id, kind)),
            stop: None,
        };
        let job = AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |_: &Reporter<()>| -> Result<WentBack, LauncherError> {
                    let launcher = services.launcher_for(&profile);
                    launcher.go_back(&profile, kind, &hash, &chosen)
                },
                |_, ()| {},
                |job, result, cx| {
                    // The version may be another one.
                    let profiles = AppState::get(cx).profiles.clone();
                    profiles.update(cx, |m, cx| m.reload(cx));
                    match result {
                        Ok(went) => {
                            job.notes.push(s::went_back(went.before.short_hash()));
                            for file in &went.left_out {
                                job.warnings.push(s::file_left_out(file));
                            }
                            if let Some(problem) = &went.not_committed {
                                job.warnings.push(s::went_back_not_committed(problem));
                            }
                            JobState::Succeeded
                        }
                        Err(e) => JobState::Failed(Problem::from_error(&e)),
                    }
                },
                cx,
            )
        });
        cx.observe_in(&job, window, |this, job, window, cx| {
            let job = job.read(cx);
            match &job.state {
                JobState::Succeeded => {
                    let text = job.notes.join(" ");
                    let warnings = job.warnings.clone();
                    window.push_notification(Notification::success(text), cx);
                    for warning in warnings {
                        window.push_notification(Notification::warning(warning), cx);
                    }
                    window.close_dialog(cx);
                }
                JobState::Failed(problem) => this.problem = Some(problem.clone()),
                _ => return,
            }
            this.job = None;
            cx.notify();
        })
        .detach();
        self.problem = None;
        self.job = Some(job);
        cx.notify();
    }

    fn part(&self, index: usize, part: &PartChange, cx: &mut Context<Self>) -> AnyElement {
        let plan = self.plan.as_ref();
        let version = plan
            .and_then(|p| p.version.as_ref())
            .filter(|_| part.part == HistoryPart::Mods);
        let (key, on) = (part.part.clone(), self.chosen.contains(&part.part));
        let game = version.map(|v| s::undo_changes("Minecraft", &v.from, &v.to));
        let now = ferrite_accounts::auth::now_unix();
        let lines = told(s::going_back_lines(part, MOST_IN_DIALOG, now), part, cx);
        v_flex()
            .child(
                Checkbox::new(("go-back-part", index))
                    .label(s::going_back_title(part, version.is_some()))
                    .checked(on)
                    .disabled(!part.can_go() || self.job.is_some())
                    .on_click(
                        cx.listener(move |this, on: &bool, _, cx| this.choose(&key, *on, cx)),
                    ),
            )
            .child(
                v_flex()
                    .pl_6()
                    .gap_0p5()
                    .children(game.map(|line| help(line, cx)))
                    .children(lines),
            )
            .into_any_element()
    }
}

impl Render for GoBackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let key = busy_key(&self.profile.id, self.kind);
        let busy = AppState::get(cx).jobs.read(cx).profile_busy(&key, cx);
        let mut body = v_flex().gap_3();
        if self.loading {
            body = body.child(help(s::LOADING, cx));
        }
        if let Some(plan) = self.plan.clone() {
            let c = &plan.commit;
            body = body.child(
                v_flex()
                    .child(div().text_sm().font_medium().child(c.subject.clone()))
                    .child(help(format!("{} · {}", c.date, c.short_hash()), cx)),
            );
            let same = plan.parts.is_empty();
            body = body.child(div().text_sm().child(match same {
                true => s::NOTHING_TO_GO_BACK,
                false => s::GO_BACK_HELP,
            }));
            let parts: Vec<AnyElement> = plan
                .parts
                .iter()
                .enumerate()
                .map(|(i, part)| self.part(i, part, cx))
                .collect();
            let risk = worlds_at_risk(&plan, &self.chosen);
            // The rest of the dialog has to fit into the window too.
            let mut rest = px(340.);
            if !plan.worlds_since.is_empty() {
                rest += px(30.);
            }
            if !risk.is_empty() {
                rest += px(90.);
            }
            let room = (window.viewport_size().height - rest).max(px(120.));
            body = body
                .child(
                    v_flex()
                        .id("go-back-parts")
                        .gap_2()
                        .max_h(room)
                        .overflow_y_scroll()
                        .children(parts),
                )
                .when(self.kind == HistoryKind::Server && !same, |d| {
                    d.child(help(s::SERVER_MODS_STAY, cx))
                })
                .when(!plan.worlds_since.is_empty(), |d| {
                    d.child(help(s::worlds_made_since(&plan.worlds_since), cx))
                })
                .when(!risk.is_empty(), |d| {
                    d.child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .text_sm()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .small()
                                    .mt_0p5()
                                    .text_color(theme.warning),
                            )
                            .child(div().flex_1().min_w_0().child(s::worlds_at_risk(&risk))),
                    )
                });
        }
        body.children(
            self.problem
                .as_ref()
                .map(|p| problem_panel("go-back", p, Some(&self.profile), cx)),
        )
        .child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("go-back-cancel")
                        .ghost()
                        .label(s::CANCEL)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("go-back-confirm")
                        .primary()
                        .icon(Icon::new(IconName::Undo2))
                        .label(s::GO_BACK)
                        .loading(self.job.is_some())
                        .disabled(busy || self.plan.is_none() || self.chosen.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use ferrite_app::flows::history::HistoryPart::{Settings, World};
    use ferrite_launcher::GitSetting;
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{in_menu_of, wait_for, window_with};
    use crate::views::history_tab::HistoryTab;

    #[gpui::test]
    fn a_commit_is_listed_and_gone_back_to(cx: &mut TestAppContext) {
        if ferrite_launcher::Git::default().version().is_err() {
            eprintln!("git is not installed; skipping");
            return;
        }
        let (dir, tab, mut cx) = window_with(&["P"], cx, |window, cx| {
            let services = AppState::services(cx);
            let l = services.launcher();
            let p = services.profiles().get("p").unwrap();
            let game = p.game_dir_path(l.layout());
            let world = game.join("saves/w");
            std::fs::create_dir_all(&world).unwrap();
            for text in ["1", "2"] {
                std::fs::write(game.join("options.txt"), text).unwrap();
                std::fs::write(world.join("level.dat"), text).unwrap();
                l.enable_history("p", GitSetting::default(), None).unwrap();
            }
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.reload(cx));
            HistoryTab::new(&p, HistoryKind::Game, window, cx)
        });
        let cx = &mut cx;
        let list = cx.read(|cx| tab.read(cx).commits().clone());
        wait_for(cx, |cx| list.read(cx).commits.len() == 2);
        let first = cx.read(|cx| {
            let list = list.read(cx);
            assert!(!list.more);
            list.commits[1].commit.hash.clone()
        });

        let view = cx.update(|window, cx| {
            let p = AppState::get(cx).profiles.read(cx).get("p").cloned();
            open_dialog(&p.unwrap(), HistoryKind::Game, &first, window, cx)
        });
        wait_for(cx, |cx| view.read(cx).plan.is_some());
        cx.read(|cx| {
            let view = view.read(cx);
            assert_eq!(view.chosen, [Settings], "worlds only when ticked");
            assert_eq!(view.plan.as_ref().unwrap().parts.len(), 2);
        });
        view.update_in(cx, |view, window, cx| {
            view.choose(&World("w".into()), true, cx);
            view.choose(&Settings, false, cx);
            view.start(window, cx);
        });
        wait_for(cx, |cx| view.read(cx).job.is_none());
        assert_eq!(cx.read(|cx| view.read(cx).problem.clone()), None);
        assert!(!cx.update(gpui_component::WindowExt::has_active_dialog));
        let game = dir.path().join("instances/p");
        let read = |file: &str| std::fs::read_to_string(game.join(file)).unwrap();
        assert_eq!(read("saves/w/level.dat"), "1");
        assert_eq!(read("options.txt"), "2");
        // The tab shows it by itself.
        wait_for(cx, |cx| list.read(cx).commits.len() == 3);

        in_menu_of("commit-1", "down enter", cx);
        assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
        cx.update(|window, cx| window.close_all_dialogs(cx));
        in_menu_of("commit-1", "down down enter", cx);
        assert!(cx.read(|cx| list.read(cx).open.is_some()));
    }
}
