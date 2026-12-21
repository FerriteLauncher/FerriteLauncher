//! An account's skin and cape, with a preview that turns.
//!
//! The page reads the account's look on a worker thread, then keeps every
//! choice (a skin file, the arm width, the default skin, a cape) as a
//! pending change shown in the preview until "Save changes" sends it to
//! Minecraft services. The preview is drawn by `ferrite_skin::render` on
//! the UI thread at the screen's pixel density; dragging turns it.

use std::path::PathBuf;
use std::sync::Arc;

use ferrite_app::Problem;
use ferrite_app::flows::appearance::{
    self, AccountLook, CapeChange, Change, Look, OfflineLook, SkinChange,
};
use ferrite_app::flows::kept_look::{self, KeptLook};
use ferrite_skin::{CapeTexture, DefaultSkin, Image, Scene, SkinModel, SkinTexture};
use gpui::{
    AppContext as _, Context, Entity, ExternalPaths, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, PathPromptOptions, Pixels,
    Point, Render, RenderImage, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::spinner::Spinner;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::problem::problem_panel;
use super::shell::Route;
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

/// Size of the preview in logical pixels.
const PREVIEW_W: f32 = 240.;
const PREVIEW_H: f32 = 400.;
/// Degrees of turn per logical pixel dragged.
const DRAG_DEGREES: f32 = 0.7;
/// Each cape pixel is drawn this many pixels wide in the cape list.
const CAPE_THUMB_SCALE: u32 = 3;

enum Loaded {
    Loading,
    Failed(Problem),
    Microsoft {
        look: Box<Look>,
        default_skin: Option<(DefaultSkin, Option<SkinTexture>)>,
        /// The look put back before every launch, if that is on.
        kept: Option<KeptLook>,
    },
    Offline(OfflineLook),
}

/// A skin file chosen but not saved.
struct NewSkin {
    png: Vec<u8>,
    texture: SkinTexture,
}

/// What the preview was drawn from, to draw again only when it changes.
#[derive(Clone, PartialEq)]
struct PreviewKey {
    skin: u64,
    model: SkinModel,
    cape: Option<String>,
    yaw: i32,
    pitch: i32,
    outer: bool,
    scale: u32,
}

pub struct AppearanceView {
    account_id: String,
    account_name: String,
    loaded: Loaded,
    // Pending changes.
    new_skin: Option<NewSkin>,
    reset_skin: bool,
    model: SkinModel,
    /// `Some(None)` hides the cape; `None` keeps the one shown.
    cape: Option<Option<String>>,
    // The preview.
    yaw: f32,
    pitch: f32,
    outer: bool,
    drag: Option<(Point<Pixels>, f32, f32)>,
    preview: Option<(PreviewKey, Arc<RenderImage>)>,
    cape_thumbs: Vec<(String, Arc<RenderImage>)>,
    /// Counts skin pictures, so each gets its own preview key.
    skin_serial: u64,
    path: Entity<InputState>,
    file_error: Option<String>,
    saving: bool,
    problem: Option<Problem>,
    /// Turning "keep" on or off is under way.
    keeping: bool,
    keep_problem: Option<Problem>,
}

impl AppearanceView {
    pub fn new(account_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account_name = AppState::get(cx)
            .accounts
            .read(cx)
            .accounts
            .find(Some(&account_id))
            .map(|a| a.name().to_owned())
            .unwrap_or_else(|| account_id.clone());
        let path = cx.new(|cx| InputState::new(window, cx).placeholder(s::SKIN_FILE_PLACEHOLDER));
        cx.subscribe_in(
            &path,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let value = input.read(cx).value().trim().to_owned();
                    if !value.is_empty() {
                        this.read_skin(PathBuf::from(value), window, cx);
                    }
                }
            },
        )
        .detach();
        let mut view = Self {
            account_id,
            account_name,
            loaded: Loaded::Loading,
            new_skin: None,
            reset_skin: false,
            model: SkinModel::Classic,
            cape: None,
            yaw: ferrite_skin::render::FRONT_YAW,
            pitch: ferrite_skin::render::DEFAULT_PITCH,
            outer: true,
            drag: None,
            preview: None,
            cape_thumbs: Vec::new(),
            skin_serial: 0,
            path,
            file_error: None,
            saving: false,
            problem: None,
            keeping: false,
            keep_problem: None,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let id = self.account_id.clone();
        let work = background::run(move || {
            let launcher = services.launcher();
            let look = appearance::load(&launcher, &id)?;
            let default = match &look {
                AccountLook::Microsoft(look) => {
                    appearance::default_skin(&launcher, &look.profile.id)
                }
                AccountLook::Offline(_) => None,
            };
            // A kept look that cannot be read shows as off, with why.
            let kept = match &look {
                AccountLook::Microsoft(_) => kept_look::kept(&launcher, &id),
                AccountLook::Offline(_) => Ok(None),
            };
            Ok::<_, appearance::AppearanceError>((look, default, kept))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loaded = match result {
                    Ok(Ok((AccountLook::Microsoft(look), default_skin, kept))) => {
                        this.take_look(&look);
                        this.keep_problem = kept.as_ref().err().map(|e| Problem::from_error(e));
                        Loaded::Microsoft {
                            look: Box::new(look),
                            default_skin,
                            kept: kept.ok().flatten(),
                        }
                    }
                    Ok(Ok((AccountLook::Offline(look), _, _))) => {
                        this.model = look.skin.model;
                        Loaded::Offline(look)
                    }
                    Ok(Err(e)) => Loaded::Failed(Problem::from_error(&e)),
                    Err(e) => Loaded::Failed(Problem::new(e)),
                };
                this.skin_serial += 1;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Start from what the account has now, with nothing pending.
    fn take_look(&mut self, look: &Look) {
        self.model = look.model;
        self.new_skin = None;
        self.reset_skin = false;
        self.cape = None;
        self.cape_thumbs = look
            .capes
            .iter()
            .filter_map(|(cape, texture)| {
                let t = texture.as_ref()?;
                Some((cape.id.clone(), cape_thumb(t)))
            })
            .collect();
    }

    fn look(&self) -> Option<&Look> {
        match &self.loaded {
            Loaded::Microsoft { look, .. } => Some(look),
            _ => None,
        }
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::SKIN.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        this.read_skin(p, window, cx);
                    }
                }
                Ok(Err(e)) => window.push_notification(
                    Notification::error(format!(
                        "{} {}",
                        s::file_picker_failed(&e.to_string()),
                        s::SKIN_FILE_HELP
                    )),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Read and check a skin file; it becomes the pending skin.
    fn read_skin(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.path.update(cx, |p, cx| {
            p.set_value(path.display().to_string(), window, cx)
        });
        let work = background::run(move || appearance::read_skin_file(&path));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok((png, texture))) => {
                        this.file_error = None;
                        this.new_skin = Some(NewSkin { png, texture });
                        this.reset_skin = false;
                        this.skin_serial += 1;
                    }
                    Ok(Err(e)) => this.file_error = Some(Problem::from_error(&e).full_text()),
                    Err(e) => this.file_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn use_default(&mut self, cx: &mut Context<Self>) {
        self.reset_skin = true;
        self.new_skin = None;
        if let Loaded::Microsoft {
            default_skin: Some((d, _)),
            ..
        } = &self.loaded
        {
            self.model = d.model;
        }
        self.skin_serial += 1;
        cx.notify();
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Loaded::Microsoft { look, .. } = &self.loaded {
            let look = look.clone();
            self.take_look(&look);
        }
        self.file_error = None;
        self.problem = None;
        self.skin_serial += 1;
        self.path.update(cx, |p, cx| p.set_value("", window, cx));
        cx.notify();
    }

    /// The change the pending choices make, and its parts for the user.
    fn change(&self) -> (Change, Vec<&'static str>) {
        let mut change = Change::default();
        let mut parts = Vec::new();
        let Some(look) = self.look() else {
            return (change, parts);
        };
        if self.reset_skin {
            change.skin = Some(SkinChange::Reset);
            parts.push(s::CHANGE_DEFAULT_SKIN);
        } else if let Some(new) = &self.new_skin {
            change.skin = Some(SkinChange::Upload {
                png: new.png.clone(),
                model: self.model,
            });
            parts.push(s::CHANGE_NEW_SKIN);
        } else if self.model != look.model
            && let Some(png) = &look.skin_png
        {
            change.skin = Some(SkinChange::Upload {
                png: png.clone(),
                model: self.model,
            });
            parts.push(s::CHANGE_ARMS);
        }
        if let Some(cape) = &self.cape
            && cape.as_deref() != look.active_cape()
        {
            change.cape = Some(match cape {
                Some(id) => CapeChange::Show(id.clone()),
                None => CapeChange::Hide,
            });
            parts.push(s::CHANGE_CAPE);
        }
        (change, parts)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (change, _) = self.change();
        if change.is_empty() || self.saving {
            return;
        }
        self.saving = true;
        self.problem = None;
        let services = AppState::services(cx);
        let id = self.account_id.clone();
        let work = background::run(move || appearance::apply(&services.launcher(), &id, &change));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(look)) => {
                        this.take_look(&look);
                        if let Loaded::Microsoft { look: old, .. } = &mut this.loaded {
                            **old = look;
                        }
                        this.reload_kept(cx);
                        this.skin_serial += 1;
                        this.path.update(cx, |p, cx| p.set_value("", window, cx));
                        window.push_notification(Notification::success(s::SKIN_SAVED), cx);
                    }
                    Ok(Err(e)) => {
                        // A skin that went through before the cape failed is
                        // the account's look now; read it again.
                        let partly = matches!(e, appearance::AppearanceError::CapeAfterSkin(_));
                        this.problem = Some(Problem::from_error(&e));
                        if partly {
                            this.load(cx);
                        }
                    }
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Read the kept look again, after a save it followed.
    fn reload_kept(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let id = self.account_id.clone();
        let work = background::run(move || kept_look::kept(&services.launcher(), &id));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if let Loaded::Microsoft { kept, .. } = &mut this.loaded {
                    match result {
                        Ok(Ok(k)) => *kept = k,
                        Ok(Err(e)) => this.keep_problem = Some(Problem::from_error(&e)),
                        Err(e) => this.keep_problem = Some(Problem::new(e)),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Turn putting the saved skin and cape back at every launch on or
    /// off. On keeps what Minecraft services have now, not pending
    /// choices.
    fn set_keep(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(look) = self.look().cloned() else {
            return;
        };
        if self.keeping {
            return;
        }
        self.keeping = true;
        self.keep_problem = None;
        let services = AppState::services(cx);
        let id = self.account_id.clone();
        let work = background::run(move || {
            let launcher = services.launcher();
            if on {
                let kept = KeptLook::from_look(&look, None)?;
                kept_look::keep(&launcher, &id, &kept)?;
                Ok(Some(kept))
            } else {
                kept_look::forget(&launcher, &id)?;
                Ok(None)
            }
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result: Result<Result<Option<KeptLook>, kept_look::KeepError>, _> = work.await;
            this.update(cx, |this, cx| {
                this.keeping = false;
                match result {
                    Ok(Ok(new)) => {
                        if let Loaded::Microsoft { kept, .. } = &mut this.loaded {
                            *kept = new;
                        }
                    }
                    Ok(Err(e)) => this.keep_problem = Some(Problem::from_error(&e)),
                    Err(e) => this.keep_problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The skin, arms and cape the preview shows.
    fn shown(
        &self,
    ) -> (
        Option<&SkinTexture>,
        SkinModel,
        Option<(&str, &CapeTexture)>,
    ) {
        match &self.loaded {
            Loaded::Microsoft {
                look, default_skin, ..
            } => {
                let skin = if let Some(new) = &self.new_skin {
                    Some(&new.texture)
                } else if self.reset_skin {
                    default_skin.as_ref().and_then(|(_, t)| t.as_ref())
                } else {
                    look.skin.as_ref()
                };
                let cape_id = match &self.cape {
                    Some(choice) => choice.as_deref(),
                    None => look.active_cape(),
                };
                let cape = cape_id.and_then(|id| {
                    look.capes
                        .iter()
                        .find(|(c, _)| c.id == id)
                        .and_then(|(c, t)| t.as_ref().map(|t| (c.id.as_str(), t)))
                });
                (skin, self.model, cape)
            }
            Loaded::Offline(look) => (look.texture.as_ref(), look.skin.model, None),
            _ => (None, self.model, None),
        }
    }

    /// The preview picture, drawn again when what it shows changed.
    fn preview(&mut self, window: &mut Window) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let (skin, model, cape) = self.shown();
        let skin = skin?;
        let key = PreviewKey {
            skin: self.skin_serial,
            model,
            cape: cape.map(|(id, _)| id.to_owned()),
            yaw: self.yaw.round() as i32,
            pitch: self.pitch.round() as i32,
            outer: self.outer,
            scale: (scale * 100.) as u32,
        };
        if let Some((old_key, image)) = &self.preview
            && *old_key == key
        {
            return Some(image.clone());
        }
        let picture = ferrite_skin::render(
            &Scene {
                skin,
                model,
                cape: cape.map(|(_, t)| t),
                yaw: self.yaw,
                pitch: self.pitch,
                outer_layer: self.outer,
            },
            (PREVIEW_W * scale) as u32,
            (PREVIEW_H * scale) as u32,
        );
        let image = render_image(&picture);
        if let Some((_, old)) = self.preview.replace((key, image.clone())) {
            window.drop_image(old).ok();
        }
        Some(image)
    }

    fn render_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let picture = self.preview(window);
        v_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .id("skin-preview")
                    .w(px(PREVIEW_W))
                    .h(px(PREVIEW_H))
                    .rounded(theme.radius_lg)
                    .bg(theme.muted)
                    .cursor_grab()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, _| {
                            this.drag = Some((e.position, this.yaw, this.pitch));
                        }),
                    )
                    .map(|d| match picture {
                        Some(image) => d.child(img(image).w(px(PREVIEW_W)).h(px(PREVIEW_H))),
                        None => d.child(help(s::NO_PREVIEW, cx)),
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("view-front")
                            .small()
                            .outline()
                            .label(s::FRONT)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.yaw = ferrite_skin::render::FRONT_YAW;
                                this.pitch = ferrite_skin::render::DEFAULT_PITCH;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("view-back")
                            .small()
                            .outline()
                            .label(s::BACK_SIDE)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.yaw = 180. + ferrite_skin::render::FRONT_YAW;
                                this.pitch = ferrite_skin::render::DEFAULT_PITCH;
                                cx.notify();
                            })),
                    )
                    .child(
                        Switch::new("outer-layer")
                            .small()
                            .checked(self.outer)
                            .label(s::OUTER_LAYER)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.outer = *on;
                                cx.notify();
                            })),
                    ),
            )
            .child(help(s::DRAG_TO_TURN, cx))
    }

    fn render_skin(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let current = if self.new_skin.is_some() {
            SharedString::from(s::NEW_SKIN_FROM_FILE)
        } else if self.reset_skin {
            match &self.loaded {
                Loaded::Microsoft {
                    default_skin: Some((d, _)),
                    ..
                } => s::default_skin_named(&d.display_name()).into(),
                _ => s::CHANGE_DEFAULT_SKIN.into(),
            }
        } else {
            match &look.default_name {
                Some(name) => s::default_skin_named(name).into(),
                None => s::OWN_SKIN.into(),
            }
        };
        let can_change_arms = self.new_skin.is_some() || self.reset_skin || look.skin_png.is_some();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().font_medium().child(s::SKIN))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(current),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(div().text_xs().w(px(40.)).child(s::ARMS))
                    .child(
                        ButtonGroup::new("arms")
                            .small()
                            .outline()
                            .disabled(!can_change_arms || self.reset_skin)
                            .child(
                                Button::new("arms-classic")
                                    .label(s::ARMS_CLASSIC)
                                    .selected(self.model == SkinModel::Classic),
                            )
                            .child(
                                Button::new("arms-slim")
                                    .label(s::ARMS_SLIM)
                                    .selected(self.model == SkinModel::Slim),
                            )
                            .on_click(cx.listener(|this, sel: &Vec<usize>, _, cx| {
                                if let Some(&i) = sel.first() {
                                    this.model = if i == 0 {
                                        SkinModel::Classic
                                    } else {
                                        SkinModel::Slim
                                    };
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.path)))
                    .child(
                        Button::new("skin-browse")
                            .outline()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(s::CHOOSE_FILE)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                            ),
                    ),
            )
            .when_some(self.file_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(help(s::SKIN_FILE_HELP, cx))
            .child(
                h_flex().child(
                    Button::new("skin-default")
                        .small()
                        .ghost()
                        .icon(Icon::new(IconName::RotateCcw))
                        .label(s::USE_DEFAULT_SKIN)
                        .disabled(
                            self.reset_skin
                                || (look.default_name.is_some() && self.new_skin.is_none()),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.use_default(cx))),
                ),
            )
    }

    fn render_capes(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let chosen: Option<String> = match &self.cape {
            Some(choice) => choice.clone(),
            None => look.active_cape().map(str::to_owned),
        };
        let tile = |id: SharedString, selected: bool| {
            v_flex()
                .id(id)
                .w(px(84.))
                .gap_1()
                .p_2()
                .items_center()
                .rounded(theme.radius)
                .border_1()
                .border_color(if selected {
                    theme.primary
                } else {
                    theme.border
                })
                .when(selected, |d| d.bg(theme.accent))
                .cursor_pointer()
                .hover(|d| d.bg(theme.accent))
        };
        let mut row = h_flex().gap_2().flex_wrap().child(
            tile("cape-none".into(), chosen.is_none())
                .child(
                    div()
                        .w(px(10. * CAPE_THUMB_SCALE as f32))
                        .h(px(16. * CAPE_THUMB_SCALE as f32))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(IconName::X).text_color(theme.muted_foreground)),
                )
                .child(div().text_xs().child(s::NO_CAPE))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cape = Some(None);
                    cx.notify();
                })),
        );
        for (cape, _) in &look.capes {
            let id = cape.id.clone();
            let thumb = self
                .cape_thumbs
                .iter()
                .find(|(c, _)| *c == cape.id)
                .map(|(_, t)| t.clone());
            let size = (
                px(10. * CAPE_THUMB_SCALE as f32),
                px(16. * CAPE_THUMB_SCALE as f32),
            );
            row = row.child(
                tile(
                    SharedString::from(format!("cape-{}", cape.id)),
                    chosen.as_deref() == Some(&cape.id),
                )
                .child(match thumb {
                    Some(t) => img(t).w(size.0).h(size.1).into_any_element(),
                    None => div()
                        .w(size.0)
                        .h(size.1)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(s::CAPE_PICTURE_MISSING)
                        .into_any_element(),
                })
                .child(div().text_xs().truncate().child(cape.name().to_owned()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.cape = Some(Some(id.clone()));
                    cx.notify();
                })),
            );
        }
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::CAPE))
            .map(|d| {
                if look.capes.is_empty() {
                    d.child(help(s::NO_CAPES_OWNED, cx))
                } else {
                    d.child(row)
                }
            })
    }

    fn render_keep(
        &self,
        look: &Look,
        kept: Option<&KeptLook>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let elsewhere = kept.is_some_and(|k| kept_look::differences(k, &look.profile).any());
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::EVERY_LAUNCH))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Switch::new("skin-keep")
                            .checked(kept.is_some())
                            .label(s::KEEP_LOOK)
                            .disabled(self.keeping || self.saving)
                            .on_click(cx.listener(|this, on: &bool, _, cx| this.set_keep(*on, cx))),
                    )
                    .when(self.keeping, |d| d.child(Spinner::new().small())),
            )
            .child(help(s::KEEP_LOOK_HELP, cx))
            .when(elsewhere, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(s::KEPT_LOOK_DIFFERS),
                )
            })
            .when_some(self.keep_problem.clone(), |d, p| {
                d.child(problem_panel("appearance-keep", &p, None, cx))
            })
    }

    fn render_save(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (change, parts) = self.change();
        let pending = !change.is_empty();
        v_flex()
            .gap_2()
            .when(pending, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(s::not_saved(&parts)),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("skin-save")
                            .primary()
                            .label(if self.saving {
                                s::SAVING
                            } else {
                                s::SAVE_CHANGES
                            })
                            .disabled(!pending || self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("skin-discard")
                            .ghost()
                            .label(s::DISCARD)
                            .disabled(!pending || self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
                    )
                    .when(self.saving, |d| d.child(Spinner::new().small())),
            )
    }
}

impl Render for AppearanceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let header = h_flex()
            .gap_3()
            .child(
                Button::new("appearance-back")
                    .ghost()
                    .icon(Icon::new(IconName::ChevronLeft))
                    .tooltip(s::BACK)
                    .on_click(|_, _, cx| AppState::navigate(Route::Accounts, cx)),
            )
            .child(
                div()
                    .text_2xl()
                    .font_semibold()
                    .child(s::skin_of(&self.account_name)),
            );

        let side: gpui::AnyElement = match &self.loaded {
            Loaded::Loading => h_flex()
                .gap_2()
                .text_sm()
                .child(Spinner::new().small())
                .child(s::LOADING)
                .into_any_element(),
            Loaded::Failed(p) => problem_panel("appearance-load", p, None, cx).into_any_element(),
            Loaded::Offline(look) => v_flex()
                .gap_2()
                .max_w(px(380.))
                .child(div().text_sm().font_medium().child(s::OFFLINE_LOOK_TITLE))
                .child(div().text_sm().child(s::offline_default_skin(
                    &look.name,
                    &look.skin.display_name(),
                    look.skin.model == SkinModel::Slim,
                )))
                .child(help(s::OFFLINE_LOOK_TEXT, cx))
                .when(look.texture.is_none(), |d| {
                    d.child(help(s::OFFLINE_NO_TEXTURE, cx))
                })
                .into_any_element(),
            Loaded::Microsoft { look, kept, .. } => {
                let look = look.clone();
                let kept = kept.clone();
                let replaced = AppState::get(cx).settings.mirrors.services_url.is_some()
                    || AppState::get(cx).env_mirrors.services_url.is_some();
                v_flex()
                    .gap_5()
                    .w(px(400.))
                    .child(self.render_skin(&look, cx))
                    .child(self.render_capes(&look, cx))
                    .when(!look.missing.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(theme.warning)
                                .child(s::missing_pictures(&look.missing)),
                        )
                    })
                    .when_some(self.problem.clone(), |d, p| {
                        d.child(problem_panel("appearance-save", &p, None, cx))
                    })
                    .child(self.render_save(cx))
                    .child(self.render_keep(&look, kept.as_ref(), cx))
                    .when(replaced, |d| d.child(help(s::SKIN_TEST_SERVICES, cx)))
                    .into_any_element()
            }
        };

        v_flex()
            .id("appearance-page")
            .size_full()
            .px_6()
            .py_5()
            .gap_5()
            .overflow_y_scroll()
            // Dragging anywhere on the page keeps turning the preview.
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some((start, yaw, pitch)) = this.drag else {
                    return;
                };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    return;
                }
                let dx = f32::from(e.position.x - start.x);
                let dy = f32::from(e.position.y - start.y);
                this.yaw = (yaw - dx * DRAG_DEGREES).rem_euclid(360.);
                this.pitch = (pitch + dy * DRAG_DEGREES).clamp(-80., 80.);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if matches!(this.loaded, Loaded::Microsoft { .. })
                    && let Some(p) = paths.paths().first()
                {
                    this.read_skin(p.clone(), window, cx);
                }
            }))
            .child(header)
            .child(
                h_flex()
                    .gap_8()
                    .items_start()
                    .when(
                        matches!(self.loaded, Loaded::Microsoft { .. } | Loaded::Offline(_)),
                        |d| d.child(self.render_preview(window, cx)),
                    )
                    .child(side),
            )
    }
}

/// `picture` as an image gpui can draw, at `scale` pixels per logical
/// pixel.
fn render_image(picture: &Image) -> Arc<RenderImage> {
    let mut bgra = picture.pixels.clone();
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, bgra)
        .expect("the buffer has the picture's size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// The outer side of a cape, enlarged without smoothing.
fn cape_thumb(cape: &CapeTexture) -> Arc<RenderImage> {
    let outside = cape.outside();
    let k = CAPE_THUMB_SCALE * 2 / cape.scale().max(1);
    let k = k.max(1);
    let mut big = Image::new(outside.width * k, outside.height * k);
    for y in 0..big.height {
        for x in 0..big.width {
            big.set(x, y, outside.get(x / k, y / k));
        }
    }
    render_image(&big)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_become_bgra_and_capes_are_enlarged() {
        let mut p = Image::new(1, 1);
        p.set(0, 0, [10, 20, 30, 40]);
        assert_eq!(render_image(&p).as_bytes(0).unwrap(), &[30, 20, 10, 40]);

        let mut cape = Image::new(64, 32);
        cape.set(1, 1, [255, 0, 0, 255]);
        let thumb = cape_thumb(&CapeTexture::from_image(cape).unwrap());
        let k = (CAPE_THUMB_SCALE * 2) as usize;
        let bytes = thumb.as_bytes(0).unwrap();
        assert_eq!(bytes.len(), 10 * 16 * k * k * 4);
        // The top-left cape pixel fills a k x k block, in BGRA.
        assert_eq!(&bytes[..4], &[0, 0, 255, 255]);
        let row = 10 * k * 4;
        assert_eq!(
            &bytes[(k - 1) * row + (k - 1) * 4..][..4],
            &[0, 0, 255, 255]
        );
        assert_eq!(bytes[k * 4 + 3], 0);
    }
}
