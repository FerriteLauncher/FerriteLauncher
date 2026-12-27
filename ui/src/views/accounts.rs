//! Accounts: choose, add offline, remove, and Microsoft sign-in with a
//! device code.

use ferrite_accounts::Account;
use ferrite_app::Problem;
use ferrite_app::flows::login::{self, LoginError};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::spinner::Spinner;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::carry::{self, Carried};
use super::menu;
use super::problem::problem_panel;
use super::shell::Route;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;

pub struct AccountsView {
    offline_name: Entity<InputState>,
    error: Option<SharedString>,
}

impl AccountsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let accounts = AppState::get(cx).accounts.clone();
        cx.observe(&accounts, |_, _, cx| cx.notify()).detach();
        Self {
            offline_name: cx
                .new(|cx| InputState::new(window, cx).placeholder(s::OFFLINE_NAME_PLACEHOLDER)),
            error: None,
        }
    }

    fn add_offline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.offline_name.read(cx).value().trim().to_owned();
        if let Err(e) = ferrite_accounts::auth::offline(&name) {
            self.error = Some(e.to_string().into());
            cx.notify();
            return;
        }
        self.error = None;
        self.offline_name
            .update(cx, |i, cx| i.set_value("", window, cx));
        change(cx, move |launcher, accounts| {
            launcher.add_offline_account(accounts, &name)?;
            Ok(None)
        });
    }

    /// Adding an offline name, or why that is not possible yet.
    fn offline_section(&self, has_owner: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let help = |text: &'static str| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let section = v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::ADD_OFFLINE));
        if !has_owner {
            return section.child(help(s::OFFLINE_NEEDS_OWNER));
        }
        section
            .child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(260.)).child(Input::new(&self.offline_name)))
                    .child(
                        Button::new("add-offline")
                            .outline()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::ADD)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_offline(window, cx)),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(help(s::OFFLINE_HELP))
    }
}

/// Change the accounts file on a worker thread and report the outcome.
fn change(
    cx: &mut App,
    edit: impl FnOnce(
        &ferrite_launcher::Launcher,
        &mut ferrite_accounts::Accounts,
    ) -> Result<Option<String>, ferrite_launcher::LauncherError>
    + Send
    + 'static,
) {
    let model = AppState::get(cx).accounts.clone();
    model.update(cx, |m, cx| {
        m.change(cx, edit, |outcome, cx| {
            let note = match outcome {
                Ok(Some(warning)) => Some(Notification::warning(warning)),
                Ok(None) => None,
                Err(e) => Some(Notification::error(e)),
            };
            if let Some(note) = note
                && let Some(window) = cx.active_window()
            {
                window
                    .update(cx, |_, window, cx| window.push_notification(note, cx))
                    .ok();
            }
        })
    });
}

/// The room between two accounts in the list.
const GAP: f32 = 4.;

fn use_account(id: &str, cx: &mut App) {
    let id = id.to_owned();
    change(cx, move |_, accounts| {
        accounts.selected = Some(id);
        Ok(None)
    })
}

fn remove(id: &str, cx: &mut App) {
    let id = id.to_owned();
    change(cx, move |launcher, accounts| {
        let Some(removed) = accounts.remove(&id) else {
            return Ok(None);
        };
        // A kept skin goes with the account.
        let _ = ferrite_app::flows::kept_look::forget_account(launcher, &removed);
        let tokens = launcher.forget_tokens(&removed).err();
        Ok(tokens.map(|e| s::tokens_not_deleted(removed.name(), &e.to_string())))
    })
}

/// Put the account `id` at the place `to` of the list.
fn put(id: &SharedString, to: usize, _: &mut Window, cx: &mut App) {
    let id = id.clone();
    change(cx, move |_, accounts| {
        let list = &mut accounts.accounts;
        if let Some(from) = list.iter().position(|a| a.id() == *id) {
            *list = carry::moved(std::mem::take(list), from, to);
        }
        Ok(None)
    })
}

/// The menu of `account` in the list.
fn account_menu(account: &Account, menu: PopupMenu, cx: &App) -> PopupMenu {
    let model = AppState::get(cx).accounts.read(cx);
    let id = account.id();
    let in_use = model.accounts.selected.as_ref() == Some(&id);
    let (select_id, remove_id) = (id.clone(), id.clone());
    menu.when(!in_use, |menu| {
        menu.item(menu::entry(IconName::Check, s::USE, move |_, cx| {
            use_account(&select_id, cx)
        }))
    })
    .item(skin_entry(id))
    .item(menu::copy_text(s::COPY_NAME, account.name().to_owned()))
    .separator()
    .item(
        menu::entry(IconName::Trash, s::REMOVE, move |_, cx| {
            remove(&remove_id, cx)
        })
        .danger(),
    )
}

fn skin_entry(id: String) -> PopupMenuItem {
    menu::entry(IconName::Shirt, s::SKIN_AND_CAPE, move |_, cx| {
        AppState::navigate(Route::Appearance(id.clone()), cx)
    })
}

/// The menu of the account in use, in the sidebar: another one, or its
/// skin.
pub fn switch_menu(menu: PopupMenu, cx: &App) -> PopupMenu {
    let accounts = &AppState::get(cx).accounts.read(cx).accounts;
    let selected = accounts.selected.as_ref();
    let menu = accounts.accounts.iter().fold(menu, |menu, a| {
        let id = a.id();
        let in_use = selected == Some(&id);
        let entry = menu::plain_entry(a.name().to_owned(), move |_, cx| use_account(&id, cx));
        menu.item(entry.checked(in_use))
    });
    let there = selected.filter(|id| accounts.accounts.iter().any(|a| a.id() == **id));
    match there {
        Some(id) => menu.separator().item(skin_entry(id.clone())),
        None => menu,
    }
}

impl Render for AccountsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let model = AppState::get(cx).accounts.read(cx);
        let selected = model.accounts.selected.clone();
        // What the accounts file says; starting and adding also look for
        // the sign-in in the keychain.
        let has_owner = model.accounts.accounts.iter().any(Account::owns_minecraft);
        let mut list = v_flex().gap(px(GAP));
        if model.accounts.accounts.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::NO_ACCOUNTS),
            );
        }
        for (ix, a) in model.accounts.accounts.iter().enumerate() {
            let id = a.id();
            let is_selected = selected.as_deref() == Some(id.as_str());
            let kind = match a {
                Account::Offline { .. } if has_owner => s::OFFLINE,
                Account::Offline { .. } => s::OFFLINE_NO_OWNER,
                Account::Microsoft { .. } => s::MICROSOFT,
            };
            let (select_id, remove_id, look_id) = (id.clone(), id.clone(), id.clone());
            let (for_menu, view) = (a.clone(), cx.entity_id());
            let mut carried = Carried::new(a.name().to_owned());
            if model.accounts.accounts.len() > 1 {
                carried = carried.within(view, id.clone(), Some(ix));
            }
            let row = h_flex()
                .id(SharedString::from(format!("account-{id}")))
                .debug_selector(|| format!("account-{}", a.name()));
            let row = carry::draggable(row, carried)
                .context_menu(move |menu, _, cx| account_menu(&for_menu, menu, cx))
                .gap_3()
                .px_3()
                .py_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(if is_selected {
                    theme.primary
                } else {
                    theme.border
                })
                .child(Icon::new(IconName::CircleUser))
                .child(
                    v_flex()
                        .flex_1()
                        .child(div().text_sm().font_medium().child(a.name().to_owned()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(kind),
                        ),
                )
                .when(is_selected, |d| {
                    d.child(div().text_xs().text_color(theme.primary).child(s::IN_USE))
                })
                .when(!is_selected, |d| {
                    d.child(
                        Button::new(SharedString::from(format!("use-{id}")))
                            .small()
                            .outline()
                            .label(s::USE)
                            .on_click(move |_, _, cx| use_account(&select_id, cx)),
                    )
                })
                .child(
                    Button::new(SharedString::from(format!("look-{id}")))
                        .small()
                        .ghost()
                        .icon(Icon::new(IconName::Shirt))
                        .label(s::SKIN_AND_CAPE)
                        .on_click(move |_, _, cx| {
                            AppState::navigate(Route::Appearance(look_id.clone()), cx)
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("remove-{id}")))
                        .small()
                        .ghost()
                        .icon(Icon::new(IconName::Trash))
                        .tooltip(s::REMOVE)
                        .on_click(move |_, _, cx| remove(&remove_id, cx)),
                );
            list = list.child(carry::slot(ix, row, GAP, view, put, cx));
        }

        let client_id = AppState::get(cx).settings.client_id().to_owned();
        let microsoft = h_flex().child(
            Button::new("microsoft-sign-in")
                .primary()
                .icon(Icon::new(IconName::LogIn))
                .label(s::SIGN_IN_MICROSOFT)
                .on_click(move |_, window, cx| open_sign_in(client_id.clone(), window, cx)),
        );

        v_flex()
            .max_w(px(640.))
            .px_6()
            .py_5()
            .gap_5()
            .child(div().text_2xl().font_semibold().child(s::ACCOUNTS))
            .child(list)
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_medium().child(s::MICROSOFT_ACCOUNT))
                    .child(microsoft),
            )
            .child(self.offline_section(has_owner, cx))
    }
}

/// What the sign-in job reports.
pub enum SignInMsg {
    Code { user_code: String, url: String },
}

/// Start a Microsoft sign-in and show its dialog.
fn open_sign_in(client_id: String, window: &mut Window, cx: &mut App) {
    let services = AppState::services(cx);
    let jobs = AppState::jobs(cx);
    let job = jobs.update(cx, |jobs, cx| {
        jobs.start(
            JobSpec {
                kind: JobKind::SignIn,
                title: s::SIGN_IN_MICROSOFT.into(),
                profile: None,
                stop: None,
            },
            move |r: &Reporter<SignInMsg>| -> Result<String, LoginError> {
                let launcher = services.launcher();
                // Stops here, before any code is shown, when the keychain
                // cannot store the tokens.
                let device = login::start(&launcher, &client_id)?;
                let code = device.code();
                r.emit(SignInMsg::Code {
                    user_code: code.user_code.clone(),
                    url: code.verification_uri.clone(),
                });
                device.finish(&launcher, &r.cancel)
            },
            |job: &mut Job, SignInMsg::Code { user_code, url }| {
                job.detail = Some(format!("{user_code}\n{url}"));
            },
            |job, result, cx| {
                let accounts = AppState::get(cx).accounts.clone();
                accounts.update(cx, |m, cx| m.reload(cx));
                match result {
                    Ok(name) => {
                        job.notes.push(s::signed_in(&name));
                        JobState::Succeeded
                    }
                    Err(LoginError::Cancelled) => JobState::Cancelled,
                    Err(e) => JobState::Failed(Problem::from_error(&e)),
                }
            },
            cx,
        )
    });
    let view = cx.new(|cx| SignInView::new(job, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(s::SIGN_IN_MICROSOFT)
            .w(px(460.))
            .child(view.clone())
    });
}

struct SignInView {
    job: Entity<Job>,
    closed: bool,
}

impl SignInView {
    fn new(job: Entity<Job>, cx: &mut Context<Self>) -> Self {
        cx.observe(&job, |_, _, cx| cx.notify()).detach();
        Self { job, closed: false }
    }
}

impl Render for SignInView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let done = self.job.read(cx).state == JobState::Succeeded;
        if done && !self.closed {
            self.closed = true;
            let note = self.job.read(cx).notes.last().cloned().unwrap_or_default();
            window.close_dialog(cx);
            window.push_notification(Notification::success(note), cx);
        }
        let job = self.job.read(cx);
        let mut body = v_flex().gap_3();
        match (&job.state, &job.detail) {
            (JobState::Failed(problem), _) => {
                body = body.child(problem_panel("sign-in", problem, None, cx));
            }
            (JobState::Cancelled, _) => {
                body = body.child(div().text_sm().child(s::CANCELLED));
            }
            (_, None) => {
                body = body.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(Spinner::new().small())
                        .child(s::SIGN_IN_STARTING),
                );
            }
            (_, Some(detail)) => {
                let mut parts = detail.split('\n');
                let code = parts.next().unwrap_or_default().to_owned();
                let url = parts.next().unwrap_or_default().to_owned();
                let (copy_code, open_url) = (code.clone(), url.clone());
                body = body
                    .child(div().text_sm().child(s::sign_in_instructions(&url)))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .px_4()
                                    .py_2()
                                    .rounded(theme.radius)
                                    .bg(theme.muted)
                                    .font_family(theme.mono_font_family.clone())
                                    .text_2xl()
                                    .font_semibold()
                                    .child(code),
                            )
                            .child(
                                Button::new("copy-code")
                                    .outline()
                                    .icon(Icon::new(IconName::Copy))
                                    .label(s::COPY)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_code.clone(),
                                        ))
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("open-sign-in")
                                    .primary()
                                    .icon(Icon::new(IconName::ExternalLink))
                                    .label(s::OPEN_SIGN_IN_PAGE)
                                    .on_click(move |_, _, cx| cx.open_url(&open_url)),
                            )
                            .child(Spinner::new().small())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(s::WAITING_FOR_SIGN_IN),
                            ),
                    );
            }
        }
        let running = job.is_running();
        let cancel = job.cancel.clone();
        body.child(
            h_flex().justify_end().child(
                Button::new("sign-in-cancel")
                    .ghost()
                    .label(if running { s::CANCEL } else { s::CLOSE })
                    .disabled(false)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cancel.cancel();
                        window.close_dialog(cx);
                    })),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{drag_to, in_menu_of, wait_for, window_with};
    use crate::views::shell::Shell;

    #[gpui::test]
    fn accounts_by_mouse(cx: &mut TestAppContext) {
        let (_dir, _, mut cx) = window_with(&[], cx, |window, cx| {
            Shell::new(Route::Accounts, window, cx)
        });
        let cx = &mut cx;
        let names = |cx: &App| -> String {
            let accounts = &AppState::get(cx).accounts.read(cx).accounts;
            accounts.accounts.iter().map(Account::name).collect()
        };
        let used = |cx: &App| {
            let accounts = &AppState::get(cx).accounts.read(cx).accounts;
            accounts.find(None).map(|a| a.name().to_owned())
        };
        cx.update(|_, cx| {
            change(cx, |_, accounts| {
                for name in ["Ann", "Bob", "Cat"] {
                    let name = name.to_owned();
                    accounts.upsert(Account::Offline { name });
                }
                Ok(None)
            })
        });
        wait_for(cx, |cx| names(cx) == "AnnBobCat");
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        cx.run_until_parked();

        let ann = cx.debug_bounds("account-Ann").unwrap();
        let to = ann.origin + gpui::point(px(60.), px(4.));
        drag_to("account-Cat", to, cx);
        wait_for(cx, |cx| names(cx) == "CatAnnBob");
        cx.run_until_parked();

        in_menu_of("account-Bob", "down enter", cx);
        wait_for(cx, |cx| used(cx).as_deref() == Some("Bob"));
        // The one in the sidebar changes which one is in use.
        in_menu_of("nav-account", "down down enter", cx);
        wait_for(cx, |cx| used(cx).as_deref() == Some("Ann"));
        assert_eq!(cx.read(names), "CatAnnBob");
    }
}
