//! The Templates page: the list of profile templates, a new template
//! (empty or from a profile), and deleting one.

use ferrite_app::Problem;
use ferrite_app::flows::templates::{self as flow, FromProfile};
use ferrite_launcher::{ModLoader, Profile, Template};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_component::notification::Notification;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _,
    StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::menu;
use super::problem::problem_panel;
use super::shell::Route;
use super::version_fields::label_row;
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

pub struct TemplatesPage;

impl TemplatesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let templates = AppState::get(cx).templates.clone();
        cx.observe(&templates, |_, _, cx| cx.notify()).detach();
        Self
    }
}

impl Render for TemplatesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let model = AppState::get(cx).templates.read(cx);
        let mut list = v_flex().gap_2();
        if model.loaded && model.templates.is_empty() {
            list = list.child(
                v_flex()
                    .gap_1()
                    .p_4()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(div().text_sm().font_medium().child(s::NO_TEMPLATES))
                    .child(help(s::NO_TEMPLATES_HELP, cx)),
            );
        }
        for t in &model.templates {
            let (open_id, new_id, delete) = (t.id.clone(), t.id.clone(), t.clone());
            let for_menu = t.clone();
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("template-{}", t.id)))
                    .debug_selector(|| format!("template-{}", t.id))
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.secondary))
                    .on_click(move |_, _, cx| {
                        AppState::navigate(Route::Template(open_id.clone()), cx)
                    })
                    .context_menu(move |menu, _, _| template_menu(&for_menu, menu))
                    .child(Icon::new(IconName::LayoutTemplate).text_color(theme.muted_foreground))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .truncate()
                                    .child(t.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(t.summary()),
                            )
                            .when(!t.description.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(t.description.clone()),
                                )
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("use-{}", t.id)))
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::NEW_PROFILE)
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                super::add_profile::open_with_template(&new_id, window, cx)
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("delete-{}", t.id)))
                            .small()
                            .ghost()
                            .icon(Icon::new(IconName::Trash))
                            .tooltip(s::DELETE_TEMPLATE)
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                confirm_delete(&delete, window, cx)
                            }),
                    ),
            );
        }
        if !model.skipped.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(s::skipped_templates(model.skipped.len())),
            );
        }
        if let Some(e) = &model.error {
            list = list.child(div().text_xs().text_color(theme.danger).child(e.clone()));
        }
        v_flex()
            .id("templates-page")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .max_w(px(720.))
                    .px_6()
                    .py_5()
                    .gap_4()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .text_2xl()
                                    .font_semibold()
                                    .child(s::TEMPLATES),
                            )
                            .child(
                                Button::new("new-template")
                                    .primary()
                                    .icon(Icon::new(IconName::Plus))
                                    .label(s::NEW_TEMPLATE)
                                    .on_click(|_, window, cx| open_new(None, window, cx)),
                            ),
                    )
                    .child(help(s::TEMPLATES_HELP, cx))
                    .child(list),
            )
    }
}

fn template_menu(template: &Template, menu: PopupMenu) -> PopupMenu {
    let entry = |icon, label, act: fn(&Template, &mut Window, &mut App)| {
        let template = template.clone();
        menu::entry(icon, label, move |window, cx| act(&template, window, cx))
    };
    let new = entry(IconName::Plus, s::NEW_PROFILE_MENU, |t, window, cx| {
        super::add_profile::open_with_template(&t.id, window, cx)
    });
    let edit = entry(IconName::Pencil, s::EDIT_TEMPLATE_MENU, |t, _, cx| {
        AppState::navigate(Route::Template(t.id.clone()), cx)
    });
    menu.item(new)
        .item(edit)
        .separator()
        .item(entry(IconName::Trash, s::DELETE_MENU, confirm_delete).danger())
}

/// Ask, then delete `template`. Profiles made from it stay.
pub fn confirm_delete(template: &Template, window: &mut Window, cx: &mut App) {
    let (id, name) = (template.id.clone(), template.name.clone());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (id, name) = (id.clone(), name.clone());
        alert
            .icon(Icon::new(IconName::Trash))
            .title(s::DELETE_TEMPLATE)
            .description(s::delete_template_question(&name))
            .show_cancel(true)
            .ok_text(s::DELETE)
            .on_ok(move |_, window, cx| {
                let services = AppState::services(cx);
                match services.templates().delete(&id) {
                    Ok(t) => {
                        let model = AppState::get(cx).templates.clone();
                        model.update(cx, |m, cx| m.forget(&t.id, cx));
                        AppState::navigate(Route::Templates, cx);
                        window.push_notification(Notification::success(s::deleted(&t.name)), cx);
                    }
                    Err(e) => window.push_notification(
                        Notification::error(Problem::from_error(&e).full_text()),
                        cx,
                    ),
                }
                true
            })
    });
}

/// The New template dialog; with `profile`, it starts from that profile.
pub fn open_new(profile: Option<&Profile>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| NewTemplateView::new(profile, window, cx));
    let title = if profile.is_some() {
        s::SAVE_AS_TEMPLATE
    } else {
        s::NEW_TEMPLATE
    };
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(title)
            .w(px(560.))
            .child(view.clone())
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Empty,
    Profile,
}

struct NewTemplateView {
    name: Entity<InputState>,
    start: Start,
    loader: Option<ModLoader>,
    /// Profiles to start from, by name.
    profiles: Vec<Profile>,
    profile_select: Entity<SelectState<Vec<SharedString>>>,
    /// What the chosen profile gives (read in the background).
    preview: Option<Result<FromProfile, Problem>>,
    reading: bool,
    problem: Option<Problem>,
    saving: bool,
}

impl NewTemplateView {
    fn new(profile: Option<&Profile>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut profiles = AppState::get(cx).profiles.read(cx).profiles.clone();
        profiles.sort_by_key(|p| p.name.to_lowercase());
        let names: Vec<SharedString> = profiles.iter().map(|p| p.name.clone().into()).collect();
        let index = profile
            .and_then(|p| profiles.iter().position(|q| q.id == p.id))
            .map(IndexPath::new);
        let profile_select = cx.new(|cx| SelectState::new(names, index, window, cx));
        cx.subscribe_in(
            &profile_select,
            window,
            |this, _, e: &SelectEvent<Vec<SharedString>>, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = e {
                    this.read_profile(cx);
                }
            },
        )
        .detach();
        let default_name = profile.map(|p| p.name.clone()).unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(s::TEMPLATE_NAME_PLACEHOLDER)
                .default_value(default_name)
        });
        name.update(cx, |n, cx| n.focus(window, cx));
        crate::widgets::on_enter(&name, window, cx, |this, window, cx| {
            if this.can_create() {
                this.create(window, cx)
            }
        });
        let mut this = Self {
            name,
            start: if profile.is_some() {
                Start::Profile
            } else {
                Start::Empty
            },
            loader: Some(ModLoader::Fabric),
            profiles,
            profile_select,
            preview: None,
            reading: false,
            problem: None,
            saving: false,
        };
        if profile.is_some() {
            this.read_profile(cx);
        }
        this
    }

    fn chosen_profile(&self, cx: &App) -> Option<Profile> {
        let row = self.profile_select.read(cx).selected_index(cx)?.row;
        self.profiles.get(row).cloned()
    }

    /// Read what the chosen profile would give, to show it before saving.
    fn read_profile(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.chosen_profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || {
            flow::from_profile(&services.launcher_for(&profile), &profile, &profile.name)
        });
        self.reading = true;
        self.preview = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.reading = false;
                this.preview = Some(match result {
                    Ok(Ok(made)) => Ok(made),
                    Ok(Err(e)) => Err(Problem::from_error(&e)),
                    Err(e) => Err(Problem::new(e)),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the template can be made: nothing is being saved, and a
    /// profile to start from has been read.
    fn can_create(&self) -> bool {
        let ready = match self.start {
            Start::Empty => true,
            Start::Profile => matches!(self.preview, Some(Ok(_))),
        };
        !self.saving && ready
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.problem = Some(Problem::new(s::NAME_REQUIRED));
            cx.notify();
            return;
        }
        let services = AppState::services(cx);
        let mut template = match self.start {
            Start::Empty => Template::new(String::new(), name, self.loader),
            Start::Profile => match &self.preview {
                Some(Ok(made)) => {
                    let mut t = made.template.clone();
                    t.name = name;
                    t
                }
                _ => return,
            },
        };
        template.created_at = 0;
        let work = background::run(move || services.templates().insert(template));
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(t)) => {
                        let id = t.id.clone();
                        let model = AppState::get(cx).templates.clone();
                        model.update(cx, |m, cx| m.put(t, cx));
                        AppState::navigate(Route::Template(id), cx);
                        window.close_dialog(cx);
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

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut out = v_flex().gap_1();
        match &self.preview {
            None if self.reading => out = out.child(help(s::LOADING, cx)),
            None => {}
            Some(Err(p)) => out = out.child(problem_panel("template-from", p, None, cx)),
            Some(Ok(made)) => {
                out = out
                    .child(
                        div()
                            .text_sm()
                            .child(s::template_gets(&made.template.summary())),
                    )
                    .when(!made.dependencies.is_empty(), |d| {
                        let titles: Vec<&str> =
                            made.dependencies.iter().map(String::as_str).collect();
                        d.child(help(s::dependencies_not_kept(&titles), cx))
                    })
                    .when(!made.switched_off.is_empty(), |d| {
                        d.child(help(s::switched_off_not_kept(&made.switched_off), cx))
                    });
                if !made.left_out.is_empty() {
                    let names: Vec<&str> = made.left_out.iter().map(|l| l.name.as_str()).collect();
                    out = out.child(
                        div()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(s::hand_added_left_out(&names)),
                    );
                }
            }
        }
        out
    }
}

impl Render for NewTemplateView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaders = [
            (None, s::VANILLA),
            (Some(ModLoader::Fabric), "Fabric"),
            (Some(ModLoader::NeoForge), "NeoForge"),
        ];
        v_flex()
            .gap_3()
            .child(label_row(
                s::TEMPLATE_NAME,
                div().w(px(320.)).child(Input::new(&self.name).small()),
            ))
            .child(label_row(
                s::START_FROM,
                ButtonGroup::new("start-from")
                    .outline()
                    .small()
                    .child(
                        Button::new("start-empty")
                            .label(s::START_EMPTY)
                            .selected(self.start == Start::Empty),
                    )
                    .child(
                        Button::new("start-profile")
                            .label(s::START_PROFILE)
                            .selected(self.start == Start::Profile),
                    )
                    .on_click(cx.listener(|this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.start = [Start::Empty, Start::Profile][*i];
                            if this.start == Start::Profile && this.preview.is_none() {
                                this.read_profile(cx);
                            }
                            cx.notify();
                        }
                    })),
            ))
            .map(|d| match self.start {
                Start::Empty => {
                    let current = loaders
                        .iter()
                        .position(|(l, _)| *l == self.loader)
                        .unwrap_or(0);
                    d.child(label_row(
                        s::MOD_LOADER,
                        ButtonGroup::new("template-loader")
                            .outline()
                            .small()
                            .children(loaders.iter().enumerate().map(|(i, (_, label))| {
                                Button::new(("tl", i)).label(*label).selected(i == current)
                            }))
                            .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                                if let Some(i) = sel.first() {
                                    this.loader = loaders[*i].0;
                                    cx.notify();
                                }
                            })),
                    ))
                    .child(help(s::EMPTY_TEMPLATE_HELP, cx))
                }
                Start::Profile => d
                    .child(label_row(
                        s::PROFILE,
                        div()
                            .w(px(320.))
                            .child(Select::new(&self.profile_select).small()),
                    ))
                    .child(self.render_preview(cx)),
            })
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("new-template", &p, None, cx))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("create-template")
                        .primary()
                        .label(s::CREATE_TEMPLATE)
                        .loading(self.saving)
                        .disabled(!self.can_create())
                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{drag_onto, in_menu_of, window_with};
    use crate::views::shell::Shell;

    #[gpui::test]
    fn templates_by_mouse(cx: &mut TestAppContext) {
        let (_dir, _, mut cx) = window_with(&["P"], cx, |window, cx| {
            Shell::new(Route::Templates, window, cx)
        });
        let cx = &mut cx;
        // A profile that is dropped there becomes one, after its name.
        drag_onto("profile-p", "nav-templates", cx);
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        cx.update(|window, cx| window.close_all_dialogs(cx));

        let store = cx.read(AppState::services);
        let template = Template::new(String::new(), "T", None);
        let made = store.templates().insert(template).unwrap();
        assert_eq!(made.id, "t");
        cx.update(|_, cx| {
            let model = AppState::get(cx).templates.clone();
            model.update(cx, |m, cx| m.put(made, cx));
        });
        for keys in ["down enter", "up enter"] {
            in_menu_of("template-t", keys, cx);
            assert!(
                cx.update(|window, cx| window.has_active_dialog(cx)),
                "{keys}"
            );
            cx.update(|window, cx| window.close_all_dialogs(cx));
        }
        assert_eq!(store.templates().list().unwrap().templates.len(), 1);
    }
}
