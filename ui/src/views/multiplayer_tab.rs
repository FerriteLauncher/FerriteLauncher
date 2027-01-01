//! The Multiplayer tab: the servers of the game's Multiplayer screen
//! (`servers.dat`), changed here or in the game, each with a button that
//! starts the game and joins it. Each server is asked for its status when
//! the tab is opened: icon, message, players and ping. The server that Ferrite runs itself is
//! the Server tab's.

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use ferrite_app::Problem;
use ferrite_launcher::{LauncherError, ListedServer, Profile, ServerList};
use ferrite_multiplayer::status::{Line, Players, Status};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontStyle, FontWeight,
    HighlightStyle, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, StrikethroughStyle, Styled as _, StyledText,
    UnderlineStyle, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::carry::{self, Carried, CopyOf, Picture};
use super::menu;
use super::problem::problem_panel;
use crate::models::jobs::JobKind;
use crate::models::servers::Answer;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{Filter, has_words, help, nothing_matches, picture_tile};
use crate::{background, icons, theme};

/// The player asked to start the game and join this server.
pub struct Join(pub ListedServer);

/// A server with its picture on disk, ready to draw.
struct Row {
    server: ListedServer,
    picture: Option<PathBuf>,
}

pub struct MultiplayerTab {
    id: String,
    /// `None` until the list was read, and when it cannot be read.
    rows: Option<Vec<Row>>,
    filter: Filter,
    loading: bool,
    /// The tab was opened, and its servers were not asked again yet.
    opened: bool,
    problem: Option<Problem>,
    /// A change is being written.
    changing: bool,
    /// The game of this profile ran at the last look.
    playing: bool,
}

/// Which servers to ask.
enum Ask {
    /// Those never asked.
    New,
    /// Those asked some time ago.
    Old,
    All,
}

impl EventEmitter<Join> for MultiplayerTab {}

impl MultiplayerTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (profiles, jobs) = (state.profiles.clone(), state.jobs.clone());
        let servers = state.servers.clone();
        cx.observe(&profiles, |_, _, cx| cx.notify()).detach();
        cx.observe(&servers, |_, _, cx| cx.notify()).detach();
        cx.observe(&jobs, |this, jobs, cx| {
            let playing = jobs.read(cx).running(cx).any(|j| {
                let j = j.read(cx);
                j.kind == JobKind::Play && j.profile.as_deref() == Some(this.id.as_str())
            });
            // The game may have changed the list.
            if this.playing && !playing {
                this.reload(cx);
            }
            this.playing = playing;
            cx.notify();
        })
        .detach();
        let mut this = Self {
            id: profile.id.clone(),
            rows: None,
            filter: Filter::new(s::SERVERS_WORD, window, cx),
            loading: false,
            opened: true,
            problem: None,
            changing: false,
            playing: false,
        };
        this.reload(cx);
        this
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    fn busy(&self, cx: &App) -> bool {
        self.changing || AppState::get(cx).jobs.read(cx).profile_busy(&self.id, cx)
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<Vec<Row>, LauncherError> {
            let launcher = services.launcher();
            let cache = launcher.layout().icon_cache_dir();
            let servers = launcher.server_list(&profile)?.servers();
            Ok(servers
                .into_iter()
                .map(|server| Row {
                    picture: server
                        .icon
                        .as_deref()
                        .and_then(|bytes| icons::from_bytes(bytes, &cache)),
                    server,
                })
                .collect())
        });
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(rows)) => {
                        this.rows = Some(rows);
                        if std::mem::take(&mut this.opened) {
                            this.ask(Ask::Old, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        this.rows = None;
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

    /// Look at the list again because the tab was opened: an old problem
    /// may be gone.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        self.opened = true;
        self.reload(cx);
    }

    /// Ask the servers of the list for their status.
    fn ask(&self, which: Ask, cx: &mut Context<Self>) {
        // The game can write the list. Asking for a name it put there
        // would carry something out of a sandbox without network.
        if self.profile(cx).is_none_or(|p| p.sandbox.blocks_network()) {
            return;
        }
        let rows = self.rows.iter().flatten();
        let addresses = rows.map(|r| r.server.address.as_str());
        let servers = AppState::get(cx).servers.clone();
        servers.update(cx, |servers, cx| match which {
            Ask::New => servers.ask_new(addresses, cx),
            Ask::Old => servers.ask_old(addresses, cx),
            Ask::All => servers.ask(addresses, cx),
        });
    }

    fn is_asking(&self, cx: &App) -> bool {
        let servers = AppState::get(cx).servers.read(cx);
        let mut rows = self.rows.iter().flatten();
        rows.any(|r| servers.is_asking(&r.server.address))
    }

    /// Move the server at `from` one place up (`-1`) or down (`1`).
    fn shift(&mut self, from: usize, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = from.checked_add_signed(by) {
            self.put(from, to, window, cx);
        }
    }

    /// Move the server at `from` to the place `to`.
    fn put(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        self.change(from, move |list, at| list.move_to(at, to), None, window, cx);
    }

    /// Change the list off the UI thread, then read it again. `work` gets
    /// the place of the server shown at `index`, unless something else
    /// changed the list meanwhile.
    fn change(
        &mut self,
        index: usize,
        work: impl FnOnce(&mut ServerList, usize) -> Result<(), ferrite_launcher::ServerListError>
        + Send
        + 'static,
        done: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(profile), Some(row)) = (
            self.profile(cx),
            self.rows.as_ref().and_then(|r| r.get(index)),
        ) else {
            return;
        };
        let (services, shown) = (AppState::services(cx), row.server.clone());
        let task = background::run(move || -> Result<(), LauncherError> {
            let mut list = services.launcher().server_list(&profile)?;
            let at = list.still_at(index, &shown)?;
            work(&mut list, at)?;
            Ok(list.save()?)
        });
        self.changing = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.changing = false;
                match result {
                    Ok(Ok(())) => {
                        if let Some(text) = done {
                            window.push_notification(Notification::success(text), cx);
                        }
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `count` is how many servers there are, when the row can be moved.
    fn render_row(
        &self,
        index: usize,
        count: Option<usize>,
        row: &Row,
        can_join: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = self.busy(cx);
        let name = shown_name(&row.server);
        let id = |what: &str| SharedString::from(format!("{what}-{index}"));
        let tab = cx.entity().downgrade();
        let (to_edit, to_remove, to_join) =
            (row.server.clone(), row.server.clone(), row.server.clone());
        let (edit_tab, remove_tab) = (tab.clone(), tab);
        // Without network for the game, its servers are not asked, and what
        // another profile learned would look as if they were.
        let servers = AppState::get(cx).servers.read(cx);
        let answer = servers.answer(&row.server.address).filter(|_| can_join);
        let picture = match answer {
            Some(Answer::Online { picture, .. }) => picture.clone(),
            _ => row.picture.clone(),
        };
        let version = match answer {
            Some(Answer::Online { status, .. }) => status.version.clone(),
            _ => None,
        };
        let (message, numbers) = match answer {
            Some(Answer::Online { status, .. }) => {
                (message(&status.motd, cx), Some(numbers(index, status, cx)))
            }
            Some(Answer::Offline { why, details }) => {
                let details = SharedString::from(details.clone());
                let why = div()
                    .id(id("server-offline"))
                    .text_xs()
                    .text_color(theme.danger)
                    .child(*why)
                    .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx));
                (vec![why.into_any_element()], None)
            }
            None if servers.is_asking(&row.server.address) && can_join => {
                (vec![help(s::ASKING_SERVER, cx).into_any_element()], None)
            }
            None => (Vec::new(), None),
        };
        let mut carried = Carried::new(name.clone())
            .picture(Picture::File(picture.clone()))
            .copy(&self.id, Some(CopyOf::Server(row.server.clone())));
        if count.is_some() && !busy {
            carried = carried.within(cx.entity_id(), index.to_string(), Some(index));
        }
        let entries = RowEntries {
            index,
            count,
            server: row.server.clone(),
            can_join,
        };
        let for_menu = cx.entity().downgrade();
        let line = h_flex()
            .id(id("server"))
            .debug_selector(|| format!("server-{}", row.server.address));
        let line = carry::draggable(line, carried)
            .context_menu(move |menu, window, cx| entries.menu(&for_menu, menu, window, cx))
            .gap_3()
            .py_2()
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(picture_tile(picture, &name, px(48.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(name.clone()))
                    .children(message)
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(div().flex_none().child(row.server.address.clone()))
                            .when_some(version, |d, v| {
                                d.child(div().flex_none().child("·"))
                                    .child(div().min_w_0().truncate().child(v))
                            }),
                    ),
            )
            .children(numbers)
            .child(
                h_flex()
                    .gap_0p5()
                    .child(
                        Button::new(id("server-up"))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronUp))
                            .tooltip(s::MOVE_UP)
                            .disabled(busy || count.is_none() || index == 0)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.shift(index, -1, window, cx)
                            })),
                    )
                    .child(
                        Button::new(id("server-down"))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronDown))
                            .tooltip(s::MOVE_DOWN)
                            .disabled(busy || count.is_none_or(|n| index + 1 == n))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.shift(index, 1, window, cx)
                            })),
                    )
                    .child(
                        Button::new(id("server-edit"))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Pencil))
                            .tooltip(s::EDIT_LISTED_SERVER)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                open_entry(
                                    edit_tab.clone(),
                                    Some((index, to_edit.clone())),
                                    window,
                                    cx,
                                )
                            }),
                    )
                    .child(
                        Button::new(id("server-remove"))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Trash))
                            .tooltip(s::REMOVE_LISTED_SERVER)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                open_remove(remove_tab.clone(), index, &to_remove, window, cx)
                            }),
                    ),
            )
            .child(
                Button::new(id("server-join"))
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::Play))
                    .label(s::JOIN)
                    .tooltip(s::JOIN_TOOLTIP)
                    .disabled(busy || !can_join)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Join(to_join.clone())))),
            );
        if count.is_none() {
            return line.into_any_element();
        }
        let tab = cx.entity().downgrade();
        let put = move |from: &SharedString, to: usize, window: &mut Window, cx: &mut App| {
            if let Ok(from) = from.parse() {
                tab.update(cx, |t, cx| t.put(from, to, window, cx)).ok();
            }
        };
        carry::slot(index, line, 0., cx.entity_id(), put, cx).into_any_element()
    }
}

/// What the menu of a server is about.
struct RowEntries {
    index: usize,
    /// How many there are, when it can be moved.
    count: Option<usize>,
    server: ListedServer,
    can_join: bool,
}

impl RowEntries {
    fn menu(
        &self,
        tab: &WeakEntity<MultiplayerTab>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(view) = tab.upgrade() else {
            return menu;
        };
        let (busy, profile) = (view.read(cx).busy(cx), view.read(cx).id.clone());
        let (index, server) = (self.index, &self.server);
        let (to_join, joining) = (server.clone(), tab.clone());
        let join = menu::entry(IconName::Play, s::JOIN, move |_, cx| {
            joining
                .update(cx, |_, cx| cx.emit(Join(to_join.clone())))
                .ok();
        });
        let (to_edit, editing) = (server.clone(), tab.clone());
        let edit = menu::entry(IconName::Pencil, s::EDIT_MENU, move |window, cx| {
            open_entry(editing.clone(), Some((index, to_edit.clone())), window, cx)
        });
        let mut menu = menu
            .item(join.disabled(busy || !self.can_join))
            .separator()
            .item(edit.disabled(busy));
        let count = self.count.unwrap_or(0);
        let moves = [
            (IconName::ArrowUp, s::MOVE_UP, -1, count > 0 && index > 0),
            (IconName::ArrowDown, s::MOVE_DOWN, 1, index + 1 < count),
        ];
        for (icon, label, by, _) in moves.into_iter().filter(|m| m.3) {
            let tab = tab.clone();
            let shift = menu::entry(icon, label, move |window, cx| {
                tab.update(cx, |t, cx| t.shift(index, by, window, cx)).ok();
            });
            menu = menu.item(shift.disabled(busy));
        }
        menu = menu
            .separator()
            .item(menu::copy_text(s::COPY_ADDRESS, server.address.clone()));
        menu = carry::copy_to_menu(
            menu,
            &profile,
            Some(CopyOf::Server(server.clone())),
            window,
            cx,
        );
        let (to_remove, tab) = (server.clone(), tab.clone());
        let remove =
            menu::remove(move |window, cx| open_remove(tab.clone(), index, &to_remove, window, cx));
        menu.separator().item(remove.disabled(busy))
    }
}

/// The server's message in its colors.
fn message(motd: &[Line], cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let line = |line: &Line| {
        let mut text = String::new();
        let highlights: Vec<(Range<usize>, HighlightStyle)> = line
            .iter()
            .map(|span| {
                let start = text.len();
                text.push_str(&span.text);
                let color = span.color.map(|c| theme::readable(c, theme.background));
                let style = HighlightStyle {
                    color,
                    font_weight: span.bold.then_some(FontWeight::BOLD),
                    font_style: span.italic.then_some(FontStyle::Italic),
                    underline: span.underlined.then(|| UnderlineStyle {
                        thickness: px(1.),
                        color,
                        wavy: false,
                    }),
                    strikethrough: span.strikethrough.then(|| StrikethroughStyle {
                        thickness: px(1.),
                        color,
                    }),
                    ..Default::default()
                };
                (start..text.len(), style)
            })
            .collect();
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .truncate()
            .child(StyledText::new(text).with_highlights(highlights))
            .into_any_element()
    };
    motd.iter().map(line).collect()
}

/// How many play there and how far away it is.
fn numbers(index: usize, status: &Status, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let entry = |icon: IconName, color: Hsla, text: String| {
        h_flex()
            .gap_1()
            .justify_end()
            .child(Icon::new(icon).xsmall().text_color(color))
            .child(text)
    };
    let players = match &status.players {
        Some(p) => s::players(p.online, p.max),
        // What the game shows then.
        None => "???".to_owned(),
    };
    let names = status.players.as_ref().and_then(names);
    let (signal, color) = match status.ping {
        t if t < Duration::from_millis(150) => (IconName::Signal, theme.success),
        t if t < Duration::from_millis(300) => (IconName::SignalHigh, theme.success),
        t if t < Duration::from_millis(600) => (IconName::SignalMedium, theme.warning),
        _ => (IconName::SignalLow, theme.danger),
    };
    v_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .child(
            entry(IconName::Users, theme.muted_foreground, players)
                .id(SharedString::from(format!("server-players-{index}")))
                .when_some(names, |d, names| {
                    d.tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))
                }),
        )
        .child(entry(signal, color, s::ping(status.ping)))
        .into_any_element()
}

/// The players a server names, one to a line.
fn names(players: &Players) -> Option<SharedString> {
    let more = players.online.saturating_sub(players.sample.len() as i64);
    let mut lines = players.sample.clone();
    if lines.is_empty() {
        return None;
    }
    if more > 0 {
        lines.push(s::more_players(more));
    }
    Some(lines.join("\n").into())
}

/// The name to show: without color codes, or the address when nothing is
/// left.
pub fn shown_name(server: &ListedServer) -> String {
    let name = server.plain_name();
    if name.is_empty() {
        server.address.clone()
    } else {
        name
    }
}

impl Render for MultiplayerTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        let can_join = !profile.sandbox.blocks_network();
        // Those that a change here or the game added.
        self.ask(Ask::New, cx);
        let asking = self.is_asking(cx);
        let tab = cx.entity().downgrade();
        let notice = |icon: IconName, text: &'static str| {
            h_flex()
                .gap_2()
                .p_2()
                .rounded(theme.radius)
                .bg(theme.warning.opacity(0.1))
                .text_xs()
                .child(Icon::new(icon).xsmall().text_color(theme.warning))
                .child(div().flex_1().min_w_0().child(text))
        };
        let mut body = v_flex().gap_4().child(
            h_flex()
                .gap_3()
                .child(
                    Button::new("add-listed-server")
                        .primary()
                        .icon(Icon::new(IconName::Plus))
                        .label(s::ADD_LISTED_SERVER)
                        .disabled(self.busy(cx) || self.rows.is_none())
                        .on_click(move |_, window, cx| open_entry(tab.clone(), None, window, cx)),
                )
                .child(
                    Button::new("refresh-listed-servers")
                        .outline()
                        .icon(Icon::new(IconName::RefreshCw))
                        .label(s::REFRESH_SERVERS)
                        .tooltip(s::REFRESH_SERVERS_TOOLTIP)
                        .loading(asking && can_join)
                        .disabled(
                            asking || !can_join || self.rows.as_ref().is_none_or(Vec::is_empty),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.ask(Ask::All, cx))),
                ),
        );
        if self.busy(cx) && !self.changing {
            body = body.child(notice(IconName::Lock, s::LISTED_SERVERS_LOCKED));
        }
        if !can_join {
            body = body.child(notice(
                IconName::TriangleAlert,
                s::BLOCKED_NETWORK_NO_SERVER,
            ));
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("multiplayer", problem, Some(&profile), cx));
        }
        match &self.rows {
            Some(rows) if rows.is_empty() => {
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
                        .child(Icon::new(IconName::Globe).large())
                        .child(s::NO_LISTED_SERVERS),
                );
            }
            Some(rows) => {
                let words = self.filter.words(cx);
                let shown =
                    |r: &Row| has_words(&words, &[&shown_name(&r.server), &r.server.address]);
                // Moving one past a row that does not show would look like
                // nothing happened.
                let n = words.is_empty().then_some(rows.len());
                let drawn: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| shown(r))
                    .map(|(i, r)| self.render_row(i, n, r, can_join, cx))
                    .collect();
                let count = s::filtered_count(drawn.len(), rows.len(), "server", s::SERVERS_WORD);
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

/// Add a server, or with `entry` change the one shown at its place.
fn open_entry(
    tab: WeakEntity<MultiplayerTab>,
    entry: Option<(usize, ListedServer)>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match entry {
        Some(_) => s::EDIT_LISTED_SERVER,
        None => s::ADD_LISTED_SERVER,
    };
    let view = cx.new(|cx| EntryView::new(tab, entry, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        let on_enter = view.clone();
        d.title(title)
            .w(px(460.))
            .child(view.clone())
            // Enter saves. The dialog closes once that worked.
            .on_ok(move |_, window, cx| {
                on_enter.update(cx, |v, cx| v.save(window, cx));
                false
            })
    });
}

struct EntryView {
    tab: WeakEntity<MultiplayerTab>,
    entry: Option<(usize, ListedServer)>,
    name: Entity<InputState>,
    address: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

impl EntryView {
    fn new(
        tab: WeakEntity<MultiplayerTab>,
        entry: Option<(usize, ListedServer)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (name, address) = match &entry {
            Some((_, s)) => (s.name.clone(), s.address.clone()),
            None => Default::default(),
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(s::LISTED_SERVER_NAME_PLACEHOLDER)
                .default_value(name)
        });
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(s::LISTED_SERVER_ADDRESS_PLACEHOLDER)
                .default_value(address)
        });
        address.update(cx, |a, cx| a.focus(window, cx));
        Self {
            tab,
            entry,
            name,
            address,
            error: None,
            busy: false,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self
            .tab
            .upgrade()
            .and_then(|t| t.read(cx).profile(cx))
            .filter(|_| !self.busy)
        else {
            return;
        };
        let name = self.name.read(cx).value().to_string();
        let address = self.address.read(cx).value().to_string();
        let (services, entry) = (AppState::services(cx), self.entry.clone());
        let work = background::run(move || -> Result<(), LauncherError> {
            let mut list = services.launcher().server_list(&profile)?;
            match entry {
                Some((index, shown)) => {
                    let at = list.still_at(index, &shown)?;
                    list.edit(at, &name, &address)?;
                }
                None => {
                    list.add(&name, &address)?;
                }
            }
            Ok(list.save()?)
        });
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => {
                        this.tab.update(cx, |t, cx| t.refresh(cx)).ok();
                        window.close_dialog(cx);
                    }
                    Ok(Err(e)) => this.error = Some(Problem::from_error(&e).full_text()),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for EntryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(Input::new(input))
        };
        v_flex()
            .gap_3()
            .child(
                field(s::LISTED_SERVER_ADDRESS, &self.address)
                    .child(help(s::LISTED_SERVER_ADDRESS_HELP, cx)),
            )
            .child(field(s::LISTED_SERVER_NAME, &self.name))
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("save-listed-server")
                        .primary()
                        .label(match self.entry {
                            Some(_) => s::SAVE,
                            None => s::ADD,
                        })
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
}

fn open_remove(
    tab: WeakEntity<MultiplayerTab>,
    index: usize,
    server: &ListedServer,
    window: &mut Window,
    cx: &mut App,
) {
    let name = shown_name(server);
    window.open_dialog(cx, move |d, _, _| {
        let (tab, name) = (tab.clone(), name.clone());
        d.title(s::REMOVE_LISTED_SERVER)
            .w(px(460.))
            .child(
                div()
                    .text_sm()
                    .child(s::remove_listed_server_question(&name)),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("remove-listed-server-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("remove-listed-server")
                            .danger()
                            .label(s::REMOVE)
                            .on_click(move |_, window, cx| {
                                let done = s::listed_server_removed(&name);
                                tab.update(cx, |t, cx| {
                                    t.change(
                                        index,
                                        |list, at| list.remove(at).map(|_| ()),
                                        Some(done),
                                        window,
                                        cx,
                                    )
                                })
                                .ok();
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::ProfileTab;
    use gpui::{TestAppContext, point};

    use super::*;
    use crate::state::testing::{
        drag_onto, drag_to, in_menu_of, wait_for, wait_for_order, wait_to_see, window_with,
    };
    use crate::views::shell::{Route, Shell};

    #[gpui::test]
    fn servers_by_mouse(cx: &mut TestAppContext) {
        let (_dir, shell, mut cx) = window_with(&["P", "Q"], cx, |window, cx| {
            let services = AppState::services(cx);
            let p = services.profiles().get("p").unwrap();
            let mut list = services.launcher().server_list(&p).unwrap();
            for name in ["a", "b", "c"] {
                list.add(name, &format!("{name}.invalid")).unwrap();
            }
            list.save().unwrap();
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        let services = cx.read(AppState::services);
        let names = |id: &str| -> String {
            let profile = services.profiles().get(id).unwrap();
            let list = services.launcher().server_list(&profile).unwrap();
            list.servers().into_iter().map(|s| s.name).collect()
        };
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::show_tab("p", ProfileTab::Multiplayer, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        wait_to_see("server-c.invalid", cx);
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..50 {
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(2));
            }
        };

        let a = cx.debug_bounds("server-a.invalid").unwrap();
        drag_to("server-c.invalid", a.origin + point(px(60.), px(4.)), cx);
        wait_for(cx, |_| names("p") == "cab");
        let [a, b, c] = ["server-a.invalid", "server-b.invalid", "server-c.invalid"];
        wait_for_order(&[c, a, b], cx);
        // Join, edit, up, down.
        in_menu_of("server-a.invalid", "down down down enter", cx);
        wait_for(cx, |_| names("p") == "acb");
        wait_for_order(&[a, c, b], cx);

        // Twice onto another profile: it is there once.
        for _ in 0..2 {
            drag_onto("server-b.invalid", "profile-q", cx);
            wait_for(cx, |_| names("q") == "b");
            settle(cx);
        }
        assert_eq!((names("p"), names("q")), ("acb".into(), "b".into()));

        // Removing asks.
        in_menu_of("server-b.invalid", "up enter", cx);
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(names("p"), "acb");
    }
}
