//! The Worlds tab: the singleplayer worlds in the profile's game folder,
//! each with a button that starts the game and goes straight into it. The
//! worlds are only read; the game makes and changes them.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_launcher::{LauncherError, Profile, World};
use gpui::{
    App, Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::Button;
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::carry::{self, Carried, CopyOf, Picture};
use super::menu;
use super::problem::problem_panel;
use crate::models::jobs::JobKind;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{Filter, has_words, nothing_matches, picture_tile};
use crate::{background, icons};

/// The player asked to start the game and go into this world.
pub struct OpenWorld(pub World);

/// A world with its picture on disk, ready to draw.
struct Row {
    world: World,
    picture: Option<PathBuf>,
}

struct Loaded {
    rows: Vec<Row>,
    /// The folder with the worlds.
    saves: PathBuf,
    /// The profile's Minecraft version is known to be too old.
    too_old: bool,
}

pub struct WorldsTab {
    id: String,
    /// `None` until the worlds were read, and when they cannot be read.
    loaded: Option<Loaded>,
    filter: Filter,
    loading: bool,
    problem: Option<Problem>,
    /// The game of this profile ran at the last look.
    playing: bool,
}

impl EventEmitter<OpenWorld> for WorldsTab {}

impl WorldsTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (profiles, jobs) = (state.profiles.clone(), state.jobs.clone());
        cx.observe(&profiles, |_, _, cx| cx.notify()).detach();
        cx.observe(&jobs, |this, jobs, cx| {
            let playing = jobs.read(cx).running(cx).any(|j| {
                let j = j.read(cx);
                matches!(j.kind, JobKind::Play | JobKind::Files | JobKind::History)
                    && j.profile.as_deref() == Some(this.id.as_str())
            });
            // The game may have made a world, or played one, one may have
            // gone back to an earlier time, and one may have been added.
            if this.playing && !playing {
                this.reload(cx);
            }
            this.playing = playing;
            cx.notify();
        })
        .detach();
        let mut this = Self {
            id: profile.id.clone(),
            loaded: None,
            filter: Filter::new(s::WORLDS_WORD, window, cx),
            loading: false,
            problem: None,
            playing: false,
        };
        this.reload(cx);
        this
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<Loaded, LauncherError> {
            let launcher = services.launcher_for(&profile);
            let cache = launcher.layout().icon_cache_dir();
            let rows = launcher
                .worlds()?
                .into_iter()
                .map(|world| Row {
                    picture: world
                        .icon
                        .as_deref()
                        .and_then(|bytes| icons::from_bytes(bytes, &cache)),
                    world,
                })
                .collect();
            Ok(Loaded {
                rows,
                saves: launcher.game_dir().join("saves"),
                too_old: launcher.opens_worlds(&profile.version) == Some(false),
            })
        });
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(loaded)) => this.loaded = Some(loaded),
                    Ok(Err(e)) => {
                        this.loaded = None;
                        this.problem = Some(Problem::from_error(&e));
                    }
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Look again because the tab was opened: there may be new worlds, and
    /// an old problem may be gone.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        self.reload(cx);
    }

    fn render_row(
        &self,
        index: usize,
        row: &Row,
        folder: PathBuf,
        can_open: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let world = &row.world;
        let mut about = Vec::new();
        if world.folder != world.name {
            about.push(s::world_folder(&world.folder));
        }
        about.extend(world.version.clone());
        about.extend(
            world
                .last_played
                .map(|t| s::world_played(&s::ago(t, ferrite_accounts::auth::now_unix()))),
        );
        let (to_open, for_menu) = (world.clone(), world.clone());
        // While it is played, a copy would have half of it.
        let copy = (!self.playing).then(|| CopyOf::File(folder.clone()));
        let (tab, id) = (cx.entity().downgrade(), self.id.clone());
        let carried = Carried::new(world.name.clone())
            .picture(Picture::File(row.picture.clone()))
            .copy(&self.id, copy.clone());
        let line = h_flex()
            .id(("world", index))
            .debug_selector(|| format!("world-{}", world.folder));
        carry::draggable(line, carried)
            .context_menu(move |menu, window, cx| {
                let (tab, world) = (tab.clone(), for_menu.clone());
                let open = menu::entry(IconName::Play, s::OPEN, move |_, cx| {
                    tab.update(cx, |_, cx| cx.emit(OpenWorld(world.clone())))
                        .ok();
                });
                let menu = menu
                    .item(open.disabled(!can_open))
                    .separator()
                    .item(menu::open_folder(folder.clone()));
                carry::copy_to_menu(menu, &id, copy.clone(), window, cx)
            })
            .gap_3()
            .py_2()
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(picture_tile(row.picture.clone(), &world.name, px(36.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .truncate()
                            .child(world.name.clone()),
                    )
                    .when(!about.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(about.join(" · ")),
                        )
                    })
                    .when(world.damaged, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(theme.warning)
                                .child(s::WORLD_DAMAGED),
                        )
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("world-open-{index}")))
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::Play))
                    .label(s::OPEN)
                    .tooltip(s::OPEN_WORLD_TOOLTIP)
                    .disabled(!can_open)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenWorld(to_open.clone())))),
            )
            .into_any_element()
    }
}

impl Render for WorldsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        let busy = AppState::get(cx).jobs.read(cx).profile_busy(&self.id, cx);
        let mut body = v_flex().gap_4();
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("worlds", problem, Some(&profile), cx));
        }
        match &self.loaded {
            Some(l) if l.rows.is_empty() => {
                body = body.child(
                    v_flex()
                        .p_6()
                        .items_center()
                        .rounded(theme.radius)
                        .border_1()
                        .border_dashed()
                        .border_color(theme.border)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(IconName::Earth).large())
                        .child(s::NO_WORLDS),
                );
            }
            Some(l) => {
                if l.too_old {
                    body = body.child(
                        h_flex()
                            .gap_2()
                            .p_2()
                            .rounded(theme.radius)
                            .bg(theme.warning.opacity(0.1))
                            .text_xs()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .xsmall()
                                    .text_color(theme.warning),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(s::cannot_open_worlds(&profile.version)),
                            ),
                    );
                }
                let can_open = !busy && !l.too_old;
                let words = self.filter.words(cx);
                let shown = |r: &Row| has_words(&words, &[&r.world.name, &r.world.folder]);
                let drawn: Vec<_> = l
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| shown(r))
                    .map(|(i, r)| {
                        let folder = l.saves.join(&r.world.folder);
                        self.render_row(i, r, folder, can_open, cx)
                    })
                    .collect();
                let count = s::filtered_count(drawn.len(), l.rows.len(), "world", s::WORLDS_WORD);
                body = body
                    .child(self.filter.render(count, cx))
                    .child(match drawn.is_empty() {
                        true => nothing_matches(cx).into_any_element(),
                        false => v_flex().children(drawn).into_any_element(),
                    });
            }
            None if self.loading => {
                body = body.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(s::LOADING),
                )
            }
            None => {}
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ferrite_launcher::ProfileTab;
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{drag_onto, in_menu_of, wait_for, wait_to_see, window_with};
    use crate::views::shell::{Route, Shell};

    #[gpui::test]
    fn a_world_goes_to_other_profiles(cx: &mut TestAppContext) {
        let (_dir, shell, mut cx) = window_with(&["P", "Q", "R"], cx, |window, cx| {
            let store = AppState::services(cx).profiles();
            let game = store.game_dir_of(&store.get("p").unwrap()).unwrap();
            fs::create_dir_all(game.join("saves/Island")).unwrap();
            fs::write(game.join("saves/Island/level.dat"), "x").unwrap();
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::show_tab("p", ProfileTab::Worlds, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        wait_to_see("world-Island", cx);
        let store = cx.read(AppState::services).profiles();
        let has = |id: &str| {
            let game = store.game_dir_of(&store.get(id).unwrap()).unwrap();
            game.join("saves/Island/level.dat").exists()
        };
        drag_onto("world-Island", "profile-q", cx);
        wait_for(cx, |_| has("q"));
        // The last entry has the other profiles in it.
        assert!(!has("r"));
        in_menu_of("world-Island", "up right down enter", cx);
        wait_for(cx, |_| has("r"));
        assert!(has("p"));
    }
}
