//! The page of one template: its name, description and mod loader, the
//! mods and packs it holds (added by search, taken out, packs switched
//! on), and the settings new profiles get. Changes are kept in a draft
//! until Save.

use std::rc::Rc;

use ferrite_app::Problem;
use ferrite_app::flows::templates as flow;
use ferrite_launcher::{
    ModCheck, ModLoader, ModSource, NetworkAccess, PageOf, Profile, Project, SandboxChoice,
    Template, TemplateItem, TemplateItemKind,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_component::notification::Notification;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::add_dialog::{self, Adding, Collecting};
use super::carry::{self, Carried, Picture};
use super::memory_field::{MemoryChanged, MemoryField, MemoryOf};
use super::menu;
use super::problem::problem_panel;
use super::version_fields::{LATEST_RELEASE, label_row, tall_label_row};
use crate::background;
use crate::icons::IconRequest;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, project_icon};

pub struct TemplateView {
    id: String,
    /// The template as saved.
    saved: Option<Template>,
    /// The template with the changes made here.
    draft: Option<Template>,
    name: Entity<InputState>,
    description: Entity<InputState>,
    memory: Entity<MemoryField>,
    jvm_args: Entity<TextareaState>,
    /// The text fields changed since the draft was taken.
    typed: bool,
    saving: bool,
    problem: Option<Problem>,
}

fn args_text(args: &[String]) -> String {
    args.join("\n")
}

fn args_of(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The room between two rows.
const GAP: f32 = 2.;

/// Switch the pack `id` of `source` on or off in `t`. One shader pack at
/// most is on.
fn set_on(t: &mut Template, kind: TemplateItemKind, source: ModSource, id: &str, on: bool) {
    if kind == TemplateItemKind::Shader {
        return t.set_shader_on(on.then_some((source, id)));
    }
    let mut packs = t.resource_packs.iter_mut();
    if let Some(i) = packs.find(|i| i.source == source && i.project_id == id) {
        i.on = on;
    }
}

/// The menu of `item`.
fn item_menu(
    kind: TemplateItemKind,
    item: &TemplateItem,
    view: &WeakEntity<TemplateView>,
    menu: PopupMenu,
) -> PopupMenu {
    let entry = |icon, label, act: fn(&mut Template, TemplateItemKind, &TemplateItem)| {
        let (view, item) = (view.clone(), item.clone());
        menu::entry(icon, label, move |_, cx| {
            view.update(cx, |this, cx| this.change(cx, |t| act(t, kind, &item)))
                .ok();
        })
    };
    let of = match kind {
        TemplateItemKind::Modpack => PageOf::Modpack,
        TemplateItemKind::Mod => PageOf::Mod,
        TemplateItemKind::ResourcePack => PageOf::ResourcePack,
        TemplateItemKind::Shader => PageOf::Shader,
    };
    let is_pack = matches!(
        kind,
        TemplateItemKind::ResourcePack | TemplateItemKind::Shader
    );
    let (icon, label) = menu::switch_look(!item.on);
    menu.when(is_pack, |menu| {
        menu.item(entry(icon, label, |t, kind, i| {
            set_on(t, kind, i.source, &i.project_id, !i.on)
        }))
    })
    .item(menu::open_page(
        item.source,
        of,
        &item.project_id,
        item.slug.as_deref(),
    ))
    .separator()
    .item(entry(IconName::X, s::TAKE_OUT_MENU, |t, kind, i| {
        t.remove(kind, i.source, &i.project_id);
    }))
}

impl TemplateView {
    pub fn new(id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let name = input(s::TEMPLATE_NAME_PLACEHOLDER, window, cx);
        let description = input(s::TEMPLATE_DESCRIPTION_PLACEHOLDER, window, cx);
        let memory = cx.new(|cx| MemoryField::new(MemoryOf::Template, None, window, cx));
        cx.subscribe(&memory, |this, _, _: &MemoryChanged, cx| {
            this.typed = true;
            cx.notify();
        })
        .detach();
        let jvm_args = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        for i in [&name, &description] {
            cx.subscribe(i, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.typed = true;
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&jvm_args, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                this.typed = true;
                cx.notify();
            }
        })
        .detach();
        let templates = AppState::get(cx).templates.clone();
        cx.observe_in(&templates, window, |this, _, window, cx| {
            this.take_saved(window, cx)
        })
        .detach();
        let mut this = Self {
            id,
            saved: None,
            draft: None,
            name,
            description,
            memory,
            jvm_args,
            typed: false,
            saving: false,
            problem: None,
        };
        this.take_saved(window, cx);
        this
    }

    /// Take the saved template into the form, unless there are changes
    /// here that are not saved yet.
    fn take_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = AppState::get(cx).templates.read(cx).get(&self.id).cloned();
        if saved == self.saved {
            return;
        }
        let unchanged = self.draft == self.saved && !self.typed;
        self.saved = saved.clone();
        if unchanged {
            self.reset(window, cx);
        }
        cx.notify();
    }

    /// Throw the changes away.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = self.saved.clone();
        if let Some(t) = &self.saved {
            let (name, description) = (t.name.clone(), t.description.clone());
            let memory = t.settings.max_memory_mb;
            let jvm = args_text(&t.settings.jvm_args);
            self.name.update(cx, |i, cx| i.set_value(name, window, cx));
            self.description
                .update(cx, |i, cx| i.set_value(description, window, cx));
            self.memory
                .update(cx, |i, cx| i.set_value(memory, window, cx));
            self.jvm_args
                .update(cx, |i, cx| i.set_value(jvm, window, cx));
        }
        self.typed = false;
        self.problem = None;
        cx.notify();
    }

    fn dirty(&self) -> bool {
        self.typed || self.draft != self.saved
    }

    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Template)) {
        if let Some(t) = &mut self.draft {
            f(t);
            cx.notify();
        }
    }

    /// The draft with the text fields put in.
    fn edited(&self, cx: &Context<Self>) -> Result<Template, Problem> {
        let mut t = self
            .draft
            .clone()
            .ok_or_else(|| Problem::new(s::TEMPLATE_GONE))?;
        t.name = self.name.read(cx).value().trim().to_owned();
        t.description = self.description.read(cx).value().trim().to_owned();
        t.settings.max_memory_mb = self.memory.read(cx).value().map_err(Problem::new)?;
        t.settings.jvm_args = args_of(&self.jvm_args.read(cx).value());
        Ok(t)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = match self.edited(cx) {
            Ok(t) => t,
            Err(p) => {
                self.problem = Some(p);
                cx.notify();
                return;
            }
        };
        let services = AppState::services(cx);
        let work = background::run(move || services.templates().save(&t).map(|()| t));
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(t)) => {
                        this.saved = Some(t.clone());
                        this.draft = Some(t.clone());
                        this.typed = false;
                        let model = AppState::get(cx).templates.clone();
                        model.update(cx, |m, cx| m.put(t, cx));
                        window.push_notification(Notification::success(s::TEMPLATE_SAVED), cx);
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

    /// Search for mods or packs to put into the draft.
    fn add(&mut self, kind: TemplateItemKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.draft else { return };
        // Searches are for one Minecraft version: the one the template
        // was made for, or else the newest release.
        let version = t.made_for.clone().unwrap_or_else(|| LATEST_RELEASE.into());
        let mut sample = Profile::new("template-search", t.name.clone(), version);
        sample.loader = t.loader.map(|kind| ferrite_launcher::LoaderSetting {
            kind,
            version: None,
        });
        let me = cx.entity().downgrade();
        let into = |kind: TemplateItemKind| {
            let items = t.items(kind).iter();
            let me = me.clone();
            Collecting {
                present: items.map(|i| (i.source, i.project_id.clone())).collect(),
                collect: Rc::new(move |projects: Vec<Project>, any, _, cx| {
                    me.update(cx, |this, cx| this.take(kind, &projects, any, cx))
                        .ok();
                }),
            }
        };
        match flow::pack_kind(kind) {
            Some(pack) => {
                add_dialog::open_collect(&sample, Adding::Packs(pack), into(kind), window, cx)
            }
            None => {
                let tab = match kind {
                    TemplateItemKind::Modpack => add_dialog::Tab::Modpacks,
                    _ => add_dialog::Tab::Mods,
                };
                let (mods, packs) = (into(TemplateItemKind::Mod), into(TemplateItemKind::Modpack));
                add_dialog::open_collect_mods(&sample, mods, packs, tab, window, cx)
            }
        }
    }

    /// Put what was picked in the dialog into the draft.
    fn take(
        &mut self,
        kind: TemplateItemKind,
        projects: &[Project],
        any_version: bool,
        cx: &mut Context<Self>,
    ) {
        self.change(cx, |t| {
            for p in projects {
                let mut item = flow::item_of(p);
                item.any_version = any_version && flow::pack_kind(kind).is_some();
                // A pack added here is meant to be used.
                item.on = kind == TemplateItemKind::ResourcePack;
                t.add(kind, item);
            }
            if kind == TemplateItemKind::Shader
                && !t.shaders.iter().any(|s| s.on)
                && let Some(first) = projects.first()
            {
                t.set_shader_on(Some((first.source, &first.id)));
            }
        });
    }

    fn render_items(
        &self,
        t: &Template,
        kind: TemplateItemKind,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let items = t.items(kind);
        let mut rows = v_flex().gap(px(GAP));
        if items.is_empty() {
            rows = rows.child(help(
                match kind {
                    TemplateItemKind::Modpack => s::TEMPLATE_NO_MODPACKS,
                    TemplateItemKind::Mod if t.loader.is_none() => s::NO_MODS_WITHOUT_LOADER,
                    TemplateItemKind::Mod => s::TEMPLATE_NO_MODS,
                    TemplateItemKind::ResourcePack => s::TEMPLATE_NO_RESOURCE_PACKS,
                    TemplateItemKind::Shader => s::TEMPLATE_NO_SHADERS,
                },
                cx,
            ));
        }
        for (i, item) in items.iter().enumerate() {
            let icon = IconRequest::from_url(item.icon_url.as_deref());
            let picture = Picture::Icon(icon.clone());
            let icon = project_icon(icon.as_ref(), &item.title, px(32.), cx);
            let mut meta = vec![item.source.name().to_owned()];
            if item.channel != ferrite_launcher::Channel::Release {
                meta.push(s::channel_allowed(item.channel.key()));
            }
            if item.any_version {
                meta.push(s::ANY_MINECRAFT_VERSION.to_owned());
            }
            if !item.off.is_empty() {
                meta.push(s::mods_off(item.off.len()));
            }
            let key = |what: &str| SharedString::from(format!("{}-{what}-{i}", kind.key()));
            let (source, id) = (item.source, item.project_id.clone());
            let on_switch = match kind {
                TemplateItemKind::Modpack | TemplateItemKind::Mod => None,
                TemplateItemKind::ResourcePack => {
                    let id = id.clone();
                    Some(
                        Switch::new(key("on"))
                            .small()
                            .label(s::SWITCHED_ON)
                            .checked(item.on)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                let on = *on;
                                this.change(cx, |t| {
                                    set_on(t, TemplateItemKind::ResourcePack, source, &id, on)
                                })
                            })),
                    )
                }
                TemplateItemKind::Shader => {
                    let id = id.clone();
                    Some(
                        Switch::new(key("use"))
                            .small()
                            .label(s::IN_USE)
                            .checked(item.on)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                let on = *on;
                                this.change(cx, |t| {
                                    set_on(t, TemplateItemKind::Shader, source, &id, on)
                                })
                            })),
                    )
                }
            };
            // The order of the others means nothing.
            let ordered = kind == TemplateItemKind::ResourcePack && items.len() > 1;
            let view = cx.entity_id();
            let mut carried = Carried::new(item.title.clone()).picture(picture);
            if ordered {
                carried = carried.within(view, i.to_string(), Some(i));
            }
            let (tab, for_menu) = (cx.entity().downgrade(), item.clone());
            let row = h_flex()
                .id(key("row"))
                .debug_selector(|| format!("item-{}", item.project_id));
            let row = carry::draggable(row, carried)
                .hover(|d| d.bg(theme.secondary))
                .context_menu(move |menu, _, _| item_menu(kind, &for_menu, &tab, menu))
                .gap_3()
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .child(icon)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .truncate()
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(meta.join(" · ")),
                        ),
                )
                .children(on_switch)
                .child(
                    Button::new(key("remove"))
                        .small()
                        .ghost()
                        .icon(Icon::new(IconName::X))
                        .tooltip(s::TAKE_OUT)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change(cx, |t| {
                                t.remove(kind, source, &id);
                            })
                        })),
                );
            if !ordered {
                rows = rows.child(row);
                continue;
            }
            let tab = cx.entity().downgrade();
            let put = move |from: &SharedString, to: usize, _: &mut Window, cx: &mut App| {
                let Ok(from) = from.parse() else { return };
                tab.update(cx, |this, cx| {
                    this.change(cx, |t| {
                        let packs = std::mem::take(&mut t.resource_packs);
                        t.resource_packs = carry::moved(packs, from, to);
                    })
                })
                .ok();
            };
            rows = rows.child(carry::slot(i, row, GAP, view, put, cx));
        }
        let heading = match kind {
            TemplateItemKind::Modpack => s::MODPACKS,
            TemplateItemKind::Mod => s::TAB_MODS,
            TemplateItemKind::ResourcePack => s::TAB_RESOURCE_PACKS,
            TemplateItemKind::Shader => s::SHADER_PACKS,
        };
        let can_add = flow::pack_kind(kind).is_some() || t.loader.is_some();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_semibold()
                            .child(format!("{heading} ({})", items.len())),
                    )
                    .child(
                        Button::new(SharedString::from(format!("add-{}", kind.key())))
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::Plus))
                            .label(match kind {
                                TemplateItemKind::Modpack => s::ADD_MODPACKS,
                                TemplateItemKind::Mod => s::ADD_MODS,
                                TemplateItemKind::ResourcePack => s::ADD_RESOURCE_PACKS,
                                TemplateItemKind::Shader => s::ADD_SHADER_PACKS,
                            })
                            .disabled(!can_add)
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.add(kind, window, cx)),
                            ),
                    ),
            )
            .child(rows)
    }

    /// A choice for one part of the sandbox.
    fn render_sandbox_part<T: Copy + PartialEq + 'static>(
        &self,
        name: &'static str,
        labels: [&'static str; 3],
        ways: [Option<T>; 3],
        chosen: Option<T>,
        set: fn(&mut SandboxChoice, Option<T>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<T> {
        let buttons = labels.into_iter().enumerate().map(|(i, label)| {
            Button::new((name, i))
                .label(label)
                .selected(ways[i] == chosen)
        });
        let choose = cx.listener(move |this, sel: &Vec<usize>, _, cx| {
            if let Some(i) = sel.first() {
                let way = ways[*i];
                this.change(cx, |t| set(&mut t.settings.sandbox, way));
            }
        });
        let group = ButtonGroup::new(name).outline().small();
        label_row(name, group.children(buttons).on_click(choose))
    }

    fn render_settings(&self, t: &Template, cx: &mut Context<Self>) -> impl IntoElement {
        let checks: [(Option<ModCheck>, &'static str); 4] = [
            (None, s::AS_A_NEW_PROFILE),
            (Some(ModCheck::Strict), s::MODS_CHECK_STRICT),
            (Some(ModCheck::Warn), s::MODS_CHECK_WARN),
            (Some(ModCheck::Off), s::MODS_CHECK_OFF),
        ];
        let check = checks
            .iter()
            .position(|(c, _)| *c == t.settings.mod_check)
            .unwrap_or(0);
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(s::NEW_PROFILE_SETTINGS),
            )
            .child(tall_label_row(s::MEMORY, self.memory.clone()))
            .child(label_row(
                s::JVM_ARGS,
                div()
                    .w(px(360.))
                    .child(Textarea::new(&self.jvm_args).small()),
            ))
            .child(self.render_sandbox_part(
                s::TEMPLATE_FILES,
                [s::AS_A_NEW_PROFILE, s::TEMPLATE_KEPT, s::TEMPLATE_OPEN],
                [None, Some(true), Some(false)],
                t.settings.sandbox.files,
                |sandbox, files| sandbox.files = files,
                cx,
            ))
            .child(self.render_sandbox_part(
                s::SANDBOX_NETWORK,
                [s::AS_A_NEW_PROFILE, s::NETWORK_ALLOWED, s::NETWORK_BLOCKED],
                // The rules are something for a single profile.
                [
                    None,
                    Some(NetworkAccess::Allowed),
                    Some(NetworkAccess::Blocked),
                ],
                t.settings.sandbox.network,
                |sandbox, network| sandbox.network = network,
                cx,
            ))
            .child(self.render_sandbox_part(
                s::TEMPLATE_TOKEN,
                [s::AS_A_NEW_PROFILE, s::TEMPLATE_KEPT, s::TEMPLATE_GIVEN],
                [None, Some(false), Some(true)],
                t.settings.sandbox.real_token,
                |sandbox, real| sandbox.real_token = real,
                cx,
            ))
            .child(label_row(
                s::MODS_CHECK,
                ButtonGroup::new("template-mod-check")
                    .outline()
                    .small()
                    .children(checks.iter().enumerate().map(|(i, (_, label))| {
                        Button::new(("tmc", i)).label(*label).selected(i == check)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            let c = checks[*i].0;
                            this.change(cx, |t| t.settings.mod_check = c);
                        }
                    })),
            ))
    }
}

impl Render for TemplateView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(t) = self.draft.clone() else {
            let loaded = AppState::get(cx).templates.read(cx).loaded;
            return v_flex()
                .p_6()
                .child(help(if loaded { s::TEMPLATE_GONE } else { s::LOADING }, cx))
                .into_any_element();
        };
        let loaders = [
            (None, s::VANILLA),
            (Some(ModLoader::Fabric), "Fabric"),
            (Some(ModLoader::NeoForge), "NeoForge"),
        ];
        let current = loaders
            .iter()
            .position(|(l, _)| *l == t.loader)
            .unwrap_or(0);
        let dirty = self.dirty();
        let saved = self.saved.clone();
        let id = self.id.clone();
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .id("template-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .max_w(px(760.))
                            .px_6()
                            .py_5()
                            .gap_5()
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        Icon::new(IconName::LayoutTemplate)
                                            .size(px(28.))
                                            .text_color(theme.muted_foreground),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div().text_2xl().font_semibold().truncate().child(
                                                    saved
                                                        .as_ref()
                                                        .map(|s| s.name.clone())
                                                        .unwrap_or_default(),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme.muted_foreground)
                                                    .child(t.summary()),
                                            ),
                                    )
                                    .child(
                                        Button::new("template-new-profile")
                                            .primary()
                                            .icon(Icon::new(IconName::Plus))
                                            .label(s::NEW_PROFILE)
                                            .on_click(move |_, window, cx| {
                                                super::add_profile::open_with_template(
                                                    &id, window, cx,
                                                )
                                            }),
                                    )
                                    .when_some(saved.clone(), |d, saved| {
                                        d.child(
                                            Button::new("template-delete")
                                                .ghost()
                                                .large()
                                                .icon(Icon::new(IconName::Trash))
                                                .tooltip(s::DELETE_TEMPLATE)
                                                .on_click(move |_, window, cx| {
                                                    super::templates::confirm_delete(
                                                        &saved, window, cx,
                                                    )
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                v_flex()
                                    .gap_3()
                                    .child(label_row(
                                        s::TEMPLATE_NAME,
                                        div().w(px(320.)).child(Input::new(&self.name).small()),
                                    ))
                                    .child(label_row(
                                        s::DESCRIPTION,
                                        div()
                                            .w(px(420.))
                                            .child(Input::new(&self.description).small()),
                                    ))
                                    .child(label_row(
                                        s::MOD_LOADER,
                                        ButtonGroup::new("template-loader")
                                            .outline()
                                            .small()
                                            .children(loaders.iter().enumerate().map(
                                                |(i, (_, label))| {
                                                    Button::new(("tel", i))
                                                        .label(*label)
                                                        .selected(i == current)
                                                },
                                            ))
                                            .on_click(cx.listener(
                                                move |this, sel: &Vec<usize>, _, cx| {
                                                    if let Some(i) = sel.first() {
                                                        let loader = loaders[*i].0;
                                                        this.change(cx, |t| {
                                                            t.set_loader(loader);
                                                        });
                                                    }
                                                },
                                            )),
                                    ))
                                    .child(help(s::TEMPLATE_LOADER_HELP, cx)),
                            )
                            .child(self.render_items(&t, TemplateItemKind::Modpack, cx))
                            .child(self.render_items(&t, TemplateItemKind::Mod, cx))
                            .child(self.render_items(&t, TemplateItemKind::ResourcePack, cx))
                            .child(self.render_items(&t, TemplateItemKind::Shader, cx))
                            .child(self.render_settings(&t, cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .px_6()
                    .py_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().map(|d| match &self.problem {
                        Some(p) => d.child(problem_panel("template-save", p, None, cx)),
                        None => d.child(help(
                            if dirty {
                                s::UNSAVED_CHANGES
                            } else {
                                s::TEMPLATE_USE_HELP
                            },
                            cx,
                        )),
                    }))
                    .child(
                        Button::new("template-discard")
                            .ghost()
                            .label(s::DISCARD)
                            .disabled(!dirty || self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                    )
                    .child(
                        Button::new("template-save")
                            .primary()
                            .label(s::SAVE)
                            .loading(self.saving)
                            .disabled(!dirty || self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, point};

    use super::*;
    use crate::state::testing::{drag_to, in_menu_of, window_with};

    #[gpui::test]
    fn packs_of_a_template_by_mouse(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = window_with(&[], cx, |window, cx| {
            let mut template = Template::new(String::new(), "T", None);
            template.resource_packs = ["a", "b", "c"]
                .map(|id| TemplateItem::new(ModSource::Modrinth, id, id))
                .into();
            let made = AppState::services(cx).templates().insert(template);
            let made = made.unwrap();
            let model = AppState::get(cx).templates.clone();
            model.update(cx, |m, cx| m.put(made, cx));
            TemplateView::new("t".into(), window, cx)
        });
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(900.), px(1400.)));
        cx.run_until_parked();
        let packs = |cx: &gpui::App| -> String {
            let draft = view.read(cx).draft.as_ref().unwrap();
            let packs = draft.resource_packs.iter();
            let one = |i: &TemplateItem| format!("{}{}", i.title, if i.on { "+" } else { "" });
            packs.map(one).collect()
        };
        assert_eq!(cx.read(packs), "abc");
        let a = cx.debug_bounds("item-a").unwrap();
        drag_to("item-c", a.origin + point(px(60.), px(4.)), cx);
        assert_eq!(cx.read(packs), "cab");
        in_menu_of("item-a", "down enter", cx);
        assert_eq!(cx.read(packs), "ca+b");
        in_menu_of("item-c", "up enter", cx);
        assert_eq!(cx.read(packs), "a+b");
        // Nothing is saved before the button for it.
        let saved = cx.read(AppState::services).templates().list().unwrap();
        assert_eq!(saved.templates[0].resource_packs.len(), 3);
    }
}
