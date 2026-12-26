//! Adding mods from jar files: choosing or dropping them, and the dialog that
//! says what is to be known about them first. Files that simply fit are added
//! without it.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_launcher::{
    JarNews, JarWay, LauncherError, ModProblem, ModUpdate, OfferedJar, OfferedJars, PackRuns,
    Profile,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, ExternalPaths, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::mod_change::{body_height, is_busy, is_sound, problem_lines, start};
use super::mods_tab::{besides_lines, lines_panel};
use super::problem::problem_panel;
use crate::background;
use crate::icons::IconRequest;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, project_icon};

/// Marks what is said about the files, of which only the last shows.
struct Said;

fn say(note: Notification, window: &mut Window, cx: &mut App) {
    window.push_notification(note.id::<Said>(), cx);
}

/// An element onto which jars can be dropped, to add them to the mods of
/// `profile` or of its server.
pub fn drop_area(
    id: impl Into<ElementId>,
    profile: &Profile,
    runs: PackRuns,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let over = cx.theme().drop_target;
    let profile = profile.clone();
    v_flex()
        .id(id)
        .rounded(cx.theme().radius)
        .drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(over))
        .on_drop(move |paths: &ExternalPaths, window, cx| {
            add(&profile, runs, paths.paths().to_vec(), window, cx);
        })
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
                    add(&profile, runs, paths, window, cx);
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

/// What was found out about files: about each, and what adding them does.
type Looked = (OfferedJars, Option<ModUpdate>);

/// Look at the files `paths` and add them. Only when there is something to be
/// known first, a dialog says so.
pub fn add(
    profile: &Profile,
    runs: PackRuns,
    paths: Vec<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    if paths.is_empty() {
        return;
    }
    if is_busy(profile, runs, cx) {
        return say(Notification::warning(s::MODS_LOCKED), window, cx);
    }
    let looking = s::looking_at_files(&paths);
    say(Notification::info(looking).autohide(false), window, cx);
    let (services, p) = (AppState::services(cx), profile.clone());
    let work = background::run(move || -> Result<Looked, LauncherError> {
        let launcher = services.launcher_for(&p);
        let offer = launcher.offer_jars(runs, &p, &paths)?;
        if !offer.jars.iter().all(OfferedJar::is_plain) {
            return Ok((offer, None));
        }
        let chosen: Vec<_> = offer.jars.iter().cloned().zip(offer.suggested()).collect();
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
                    Ok(Ok((offer, update))) => go_on(&profile, runs, offer, update, window, cx),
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
    runs: PackRuns,
    offer: OfferedJars,
    update: Option<ModUpdate>,
    window: &mut Window,
    cx: &mut App,
) {
    if offer.jars.iter().all(OfferedJar::is_there) {
        let titles: Vec<String> = offer.jars.iter().map(|j| j.file.title()).collect();
        let text = s::files_installed_already(&titles);
        return say(Notification::info(text), window, cx);
    }
    let plain = update.as_ref().filter(|u| u.is_plain());
    // Other work may have begun meanwhile. The dialog waits for it.
    if let Some(update) = plain.filter(|_| !is_busy(profile, runs, cx)) {
        if offer.maybe_known() {
            say(Notification::warning(not_asked(&offer)), window, cx);
        }
        return start(profile, runs, update.plan.clone(), cx);
    }
    let title = match runs {
        PackRuns::Client => s::ADD_MODS,
        PackRuns::Server => s::ADD_SERVER_MODS_TITLE,
    };
    let view = cx.new(|cx| JarsView::new(profile.clone(), runs, offer, update, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(title)
            .w(px(620.))
            .child(view.clone())
    });
}

fn not_asked(offer: &OfferedJars) -> String {
    let sources: Vec<&str> = offer.not_asked.iter().map(|(s, _)| s.name()).collect();
    s::files_not_looked_up(&sources)
}

struct JarsView {
    profile: Profile,
    runs: PackRuns,
    offer: OfferedJars,
    /// What is to be done with each file.
    ways: Vec<JarWay>,
    /// What that does. `None` while that is being found out.
    update: Option<Result<ModUpdate, Problem>>,
    /// Counts what was chosen, for an answer about an earlier choice to be
    /// passed over.
    choices: usize,
}

impl JarsView {
    fn new(
        profile: Profile,
        runs: PackRuns,
        offer: OfferedJars,
        update: Option<ModUpdate>,
        cx: &mut Context<Self>,
    ) -> Self {
        let jobs = AppState::get(cx).jobs.clone();
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            profile,
            runs,
            ways: offer.suggested(),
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

    /// Whether anything is to be added.
    /// How many of them go in.
    fn chosen(&self) -> usize {
        self.ways.iter().filter(|w| **w != JarWay::Leave).count()
    }

    fn adds(&self) -> bool {
        self.chosen() > 0
    }

    fn plan(&mut self, cx: &mut Context<Self>) {
        self.choices += 1;
        self.update = None;
        cx.notify();
        if !self.adds() {
            return;
        }
        let choice = self.choices;
        let jars = self.offer.jars.iter().cloned();
        let chosen: Vec<_> = jars.zip(self.ways.iter().cloned()).collect();
        let (services, profile, runs) = (AppState::services(cx), self.profile.clone(), self.runs);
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

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(update)) = &self.update else {
            return;
        };
        if is_busy(&self.profile, self.runs, cx) {
            return;
        }
        let plan = update.plan.clone();
        window.close_dialog(cx);
        start(&self.profile, self.runs, plan, cx);
    }

    fn render_jar(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (jar, way) = (&self.offer.jars[i], &self.ways[i]);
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
        let about: Vec<String> = about.into_iter().flatten().collect();
        let news = jar.news_for(way).map(|news| {
            let quiet = matches!(news, JarNews::Installed(_) | JarNews::Double(_));
            let color = match quiet {
                true => theme.muted_foreground,
                false => theme.warning,
            };
            div()
                .text_sm()
                .text_color(color)
                .child(news.message(&self.offer.target))
        });
        let chooser: AnyElement = match jar.ways.len() {
            1 => div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(match jar.is_there() {
                    true => s::INSTALLED,
                    false => s::NOT_ADDED,
                })
                .into_any_element(),
            _ => {
                let me = cx.entity().downgrade();
                let (mut ways, now) = (jar.ways.clone(), way.clone());
                ways.sort_by_key(|w| *w == JarWay::Leave);
                Button::new(("jar-way", i))
                    .small()
                    .outline()
                    .label(way_label(way))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for way in &ways {
                            let (me, to) = (me.clone(), way.clone());
                            let item = PopupMenuItem::new(way_label(way))
                                .checked(*way == now)
                                .on_click(move |_, _, cx| {
                                    let to = to.clone();
                                    me.update(cx, |this, cx| this.choose(i, to, cx)).ok();
                                });
                            menu = menu.item(item);
                        }
                        menu
                    })
                    .into_any_element()
            }
        };
        let version = jar.file.version().map(str::to_owned);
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

    /// What adding them does besides, and what would not work then.
    fn render_plan(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.adds() {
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
            let mut news = self.offer.jars.iter().flat_map(|j| &j.news);
            news.any(|n| matches!(n, JarNews::OtherGame(q) if q.issue == p.issue))
        };
        let problems: Vec<&ModProblem> = update.problems.iter().filter(|p| !is_told(p)).collect();
        let lines = besides_lines(&update.plan);
        let panel = v_flex()
            .gap_3()
            .when(!lines.is_empty(), |d| d.child(lines_panel(lines, cx)))
            .children(problem_lines(&problems, cx));
        Some(panel.into_any_element())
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

impl Render for JarsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let jars: Vec<AnyElement> = (0..self.offer.jars.len())
            .map(|i| self.render_jar(i, cx))
            .collect();
        let hopeless = self.offer.jars.iter().all(|j| j.ways == [JarWay::Leave]);
        let ready = matches!(self.update, Some(Ok(_)));
        let sound = match &self.update {
            Some(Ok(update)) => is_sound(update),
            _ => true,
        };
        let busy = is_busy(&self.profile, self.runs, cx);
        // The list may be longer than what shows of it.
        let add = match self.chosen() {
            0 | 1 => s::ADD.to_owned(),
            n => s::add_n_mods(n),
        };
        let cancel = Button::new("jars-cancel")
            .ghost()
            .label(if hopeless { s::CLOSE } else { s::CANCEL })
            .on_click(|_, window, cx| window.close_dialog(cx));
        let add = Button::new("add-jars")
            .label(if sound { add } else { s::ADD_ANYWAY.into() })
            .map(|b| if sound { b.primary() } else { b.outline() })
            .loading(self.adds() && self.update.is_none())
            .disabled(!ready || busy)
            .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx)));
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .id("jars")
                    .max_h(body_height(window))
                    .overflow_y_scroll()
                    .gap_3()
                    .when(self.offer.maybe_known(), |d| {
                        d.child(help(not_asked(&self.offer), cx))
                    })
                    .child(v_flex().gap_2().children(jars))
                    .children(self.render_plan(cx)),
            )
            .when(busy && !hopeless, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(IconName::Lock).xsmall())
                        .child(help(s::MODS_LOCKED, cx)),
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

    use ferrite_net::memory::MemoryTransport;
    use gpui::{Entity, FileDropEvent, TestAppContext, VisualTestContext, point};
    use serde_json::{Value, json};

    use super::*;
    use crate::state::testing::{MODRINTH, wait_for};
    use crate::views::mod_change::tests::{game, jars, profile, serve, tab, version};
    use crate::views::mods_tab::ModsTab;

    fn jar(id: &str, version: &str, depends: Value) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file::<_, ()>("fabric.mod.json", Default::default())
            .unwrap();
        let meta = json!({"schemaVersion": 1, "id": id, "version": version, "depends": depends});
        zip.write_all(meta.to_string().as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    /// Drop files with these names and contents onto the Mods tab.
    fn drop_files(files: &[(&str, Vec<u8>)], cx: &mut VisualTestContext) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let paths = files.iter().map(|(name, bytes)| {
            fs::write(dir.path().join(name), bytes).unwrap();
            dir.path().join(name)
        });
        let paths = ExternalPaths(paths.collect());
        let position = point(px(200.), px(200.));
        cx.run_until_parked();
        cx.simulate_event(FileDropEvent::Entered { position, paths });
        cx.simulate_event(FileDropEvent::Submit { position });
        dir
    }

    fn is_quiet(tab: &Entity<ModsTab>, cx: &App) -> bool {
        !tab.read(cx).is_working(cx)
    }

    /// The dialog that is open.
    fn open_view(offer: OfferedJars, cx: &mut VisualTestContext) -> Entity<JarsView> {
        cx.update(|_, cx| {
            let p = profile(cx);
            cx.new(|cx| JarsView::new(p, PackRuns::Client, offer, None, cx))
        })
    }

    fn offer(paths: Vec<PathBuf>, cx: &mut VisualTestContext) -> OfferedJars {
        cx.update(|_, cx| {
            let p = profile(cx);
            let launcher = AppState::services(cx).launcher_for(&p);
            launcher.offer_jars(PackRuns::Client, &p, &paths).unwrap()
        })
    }

    #[gpui::test]
    fn files_that_fit_are_there_once_they_are_dropped(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        net.route(&format!("{MODRINTH}/version_files"), 200, "{}");
        let (_dir, tab, mut cx) = tab(net, &[], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        let files = [
            ("one.jar", jar("one", "1", json!({"two": "*"}))),
            ("two.jar", jar("two", "1", json!({"minecraft": "1.21.1"}))),
        ];
        let _downloads = drop_files(&files, cx);
        wait_for(cx, |cx| jars(&game).len() == 2 && is_quiet(&tab, cx));
        assert_eq!(jars(&game), ["one.jar", "two.jar"]);
        assert!(!cx.update(gpui_component::WindowExt::has_active_dialog));
    }

    #[gpui::test]
    fn what_does_not_fit_is_told_before_anything_is_copied(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        net.route(&format!("{MODRINTH}/version_files"), 200, "{}");
        let lib = jar("lib", "1", json!({}));
        let mut published = version("lib", 1, &[]);
        published["files"][0]["size"] = lib.len().into();
        serve(&net, "lib", &[published]);
        net.route(&format!("{MODRINTH}/lib-1.jar"), 200, lib);
        let (_dir, tab, mut cx) = tab(net, &[], cx);
        let cx = &mut cx;
        let game = cx.update(|_, cx| game(cx));
        let files = [
            ("old.jar", jar("old", "1", json!({"minecraft": "1.20"}))),
            ("text.jar", b"text".to_vec()),
            ("app.jar", jar("app", "1", json!({"lib": "*"}))),
        ];
        let downloads = drop_files(&files, cx);
        for _ in 0..1000 {
            cx.run_until_parked();
            if cx.update(gpui_component::WindowExt::has_active_dialog) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
        assert!(jars(&game).is_empty());

        let paths = files.iter().map(|(name, _)| downloads.path().join(name));
        let offer = offer(paths.collect(), cx);
        let view = open_view(offer, cx);
        let planned = |v: &JarsView| matches!(v.update, Some(Ok(_)));
        wait_for(cx, |cx| planned(view.read(cx)));
        view.read_with(cx, |v, _| {
            assert_eq!(v.ways, [JarWay::Leave, JarWay::Leave, JarWay::Add]);
            let Some(Ok(update)) = &v.update else {
                unreachable!()
            };
            let besides = besides_lines(&update.plan);
            assert_eq!(besides, [(false, "Add lib 1 (required by app)".into())]);
        });
        // The one for another game goes in all the same.
        cx.update(|_, cx| view.update(cx, |v, cx| v.choose(0, JarWay::Add, cx)));
        assert!(view.read_with(cx, |v, _| v.update.is_none()));
        wait_for(cx, |cx| planned(view.read(cx)));
        cx.update(|window, cx| view.update(cx, |v, cx| v.accept(window, cx)));
        wait_for(cx, |cx| jars(&game).len() == 3 && is_quiet(&tab, cx));
        assert_eq!(jars(&game), ["app.jar", "lib-1.jar", "old.jar"]);
        let _ = downloads;
    }
}
