//! An account's skin and cape, with a preview that turns.
//!
//! The page reads the account's look on a worker thread, then keeps every
//! choice (a skin file, the arm width, the default skin, a cape) as a
//! pending change shown in the preview until "Save changes" sends it to
//! Minecraft services. The preview is drawn by `ferrite_skin::render` on
//! the UI thread at the screen's pixel density; dragging turns it.
//!
//! Below the skin is the skin library (`ferrite_app::flows::skin_library`):
//! skins added from files and the own skins Ferrite saw on the user's
//! accounts. Choosing one makes it the pending skin like a file would, so
//! saving it is an ordinary skin change, which a look kept for every
//! launch follows.

use std::path::PathBuf;
use std::sync::Arc;

use ferrite_app::Problem;
use ferrite_app::flows::appearance::{
    self, AccountLook, CapeChange, Change, Look, OfflineLook, SkinChange,
};
use ferrite_app::flows::kept_look::{self, KeptLook, KeptSkin};
use ferrite_app::flows::skin_library::{self, LibrarySkin};
use ferrite_launcher::Launcher;
use ferrite_skin::{CapeTexture, DefaultSkin, Image, Scene, SkinModel, SkinTexture};
use gpui::{
    AppContext as _, Context, Entity, ExternalPaths, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, PathPromptOptions, Pixels,
    Point, Render, RenderImage, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::notification::Notification;
use gpui_component::spinner::Spinner;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::menu;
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
/// Size of a skin in the library list, in logical pixels; it is drawn at
/// twice that and shrunk, which also smooths its edges.
const THUMB_W: f32 = 42.;
const THUMB_H: f32 = 70.;
/// Width of a skin's tile in the library list: four fit the column.
const LIBRARY_TILE_W: f32 = 92.;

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

/// A skin in the library with its small picture.
struct LibraryItem {
    skin: LibrarySkin,
    thumb: Option<Arc<RenderImage>>,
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
    /// The library id of the kept skin, to mark it in the library.
    kept_id: Option<String>,
    // The skin library.
    library: Vec<LibraryItem>,
    /// The library skin chosen as the pending skin.
    library_choice: Option<String>,
    library_name: Entity<InputState>,
    library_busy: bool,
    library_problem: Option<Problem>,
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
        let library_name =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::SKIN_NAME_PLACEHOLDER));
        cx.subscribe_in(
            &library_name,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let name = input.read(cx).value().trim().to_owned();
                    this.rename_library_skin(name, cx);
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
            kept_id: None,
            library: Vec::new(),
            library_choice: None,
            library_name,
            library_busy: false,
            library_problem: None,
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
            // Read after the look, which may have added the skin in use.
            let library = match &look {
                AccountLook::Microsoft(_) => Some(library_with_pictures(&launcher)),
                AccountLook::Offline(_) => None,
            };
            Ok::<_, appearance::AppearanceError>((look, default, kept, library))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loaded = match result {
                    Ok(Ok((AccountLook::Microsoft(look), default_skin, kept, library))) => {
                        this.take_look(&look);
                        this.keep_problem = kept.as_ref().err().map(|e| Problem::from_error(e));
                        this.kept_id = kept.as_ref().ok().and_then(|k| kept_skin_id(k.as_ref()?));
                        if let Some(library) = library {
                            this.take_library(library);
                        }
                        Loaded::Microsoft {
                            look: Box::new(look),
                            default_skin,
                            kept: kept.ok().flatten(),
                        }
                    }
                    Ok(Ok((AccountLook::Offline(look), _, _, _))) => {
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
        self.library_choice = None;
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
                        this.library_choice = None;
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
        self.library_choice = None;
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
                        this.reload_library(cx);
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
                        Ok(Ok(k)) => {
                            this.kept_id = k.as_ref().and_then(kept_skin_id);
                            *kept = k;
                        }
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
                        this.kept_id = new.as_ref().and_then(kept_skin_id);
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

    /// Show the library as read by [`library_with_pictures`].
    fn take_library(&mut self, library: Result<Vec<(LibrarySkin, Option<Image>)>, String>) {
        match library {
            Ok(items) => {
                self.library = items
                    .into_iter()
                    .map(|(skin, picture)| LibraryItem {
                        skin,
                        thumb: picture.as_ref().map(render_image),
                    })
                    .collect();
                if self
                    .library_choice
                    .as_ref()
                    .is_some_and(|id| !self.library.iter().any(|i| &i.skin.id == id))
                {
                    self.library_choice = None;
                }
            }
            Err(e) => self.library_problem = Some(Problem::new(s::library_problem(&e))),
        }
    }

    /// Read the library again, after it changed.
    fn reload_library(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let work = background::run(move || library_with_pictures(&services.launcher()));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.take_library(result.and_then(|r| r));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Make library skin `id` the pending skin, with its arms.
    fn choose_library_skin(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.library.iter().find(|i| i.skin.id == id) else {
            return;
        };
        let name = item.skin.name.clone().unwrap_or_default();
        let model = item.skin.model;
        self.library_name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.path.update(cx, |p, cx| p.set_value("", window, cx));
        let services = AppState::services(cx);
        let work = background::run(move || {
            skin_library::picture(&services.launcher(), &id).map(|p| (id, p))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok((id, (png, texture)))) => {
                        this.file_error = None;
                        this.library_problem = None;
                        this.new_skin = Some(NewSkin { png, texture });
                        this.library_choice = Some(id);
                        this.reset_skin = false;
                        this.model = model;
                        this.skin_serial += 1;
                    }
                    Ok(Err(e)) => this.library_problem = Some(Problem::from_error(&e)),
                    Err(e) => this.library_problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Run `work` on the library, then read it again. `then` gets the
    /// result on the UI thread.
    fn change_library<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Launcher) -> Result<T, skin_library::LibraryError> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.library_busy {
            return;
        }
        self.library_busy = true;
        self.library_problem = None;
        let services = AppState::services(cx);
        let job = background::run(move || {
            let launcher = services.launcher();
            let done = work(&launcher)?;
            Ok::<_, skin_library::LibraryError>((done, library_with_pictures(&launcher)))
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, window, cx| {
                this.library_busy = false;
                match result {
                    Ok(Ok((done, library))) => {
                        this.take_library(library);
                        then(this, done, window, cx);
                    }
                    Ok(Err(e)) => this.library_problem = Some(Problem::from_error(&e)),
                    Err(e) => this.library_problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Put the skin chosen from a file into the library.
    fn add_pending_to_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new) = &self.new_skin else {
            return;
        };
        let png = new.png.clone();
        let model = self.model;
        let path = self.path.read(cx).value().trim().to_owned();
        let name = std::path::Path::new(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned());
        self.change_library(
            move |launcher| skin_library::add(launcher, &png, name.as_deref(), Some(model)),
            |this, skin, window, cx| {
                this.library_choice = Some(skin.id.clone());
                let name = skin.name.unwrap_or_default();
                this.library_name
                    .update(cx, |input, cx| input.set_value(name, window, cx));
                window.push_notification(Notification::success(s::ADDED_TO_LIBRARY), cx);
            },
            window,
            cx,
        );
    }

    /// Ask for skin files and add them all.
    fn add_library_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(s::ADD_SKIN_FILES.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    this.add_files_to_library(paths, window, cx);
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

    fn add_files_to_library(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_library(
            move |launcher| {
                paths
                    .iter()
                    .map(|p| skin_library::add_file(launcher, p, None, None))
                    .collect::<Result<Vec<_>, _>>()
            },
            |_, added, window, cx| {
                window.push_notification(Notification::success(s::skins_added(added.len())), cx);
            },
            window,
            cx,
        );
    }

    fn rename_library_skin(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(id) = self.library_choice.clone() else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || {
            let launcher = services.launcher();
            let name = (!name.is_empty()).then_some(name);
            skin_library::rename(&launcher, &id, name.as_deref())?;
            Ok::<_, skin_library::LibraryError>(library_with_pictures(&launcher))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(library)) => this.take_library(library),
                    Ok(Err(e)) => this.library_problem = Some(Problem::from_error(&e)),
                    Err(e) => this.library_problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Take the skin `id` out of the library; a pending one stays pending.
    fn remove_library_skin(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.change_library(
            move |launcher| skin_library::remove(launcher, &id),
            |_, _, window, cx| {
                window.push_notification(Notification::success(s::REMOVED_FROM_LIBRARY), cx);
            },
            window,
            cx,
        );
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
        let chosen = self
            .library_choice
            .as_ref()
            .and_then(|id| self.library.iter().find(|i| &i.skin.id == id));
        let current = if let Some(item) = chosen {
            s::from_library(&library_label(&item.skin)).into()
        } else if self.new_skin.is_some() {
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
            let named = look
                .library_id
                .as_ref()
                .and_then(|id| self.library.iter().find(|i| &i.skin.id == id))
                .and_then(|i| i.skin.name.as_deref());
            match (&look.default_name, named) {
                (Some(name), _) => s::default_skin_named(name).into(),
                (None, Some(name)) => s::own_skin_named(name).into(),
                (None, None) => s::OWN_SKIN.into(),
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
                h_flex()
                    .gap_2()
                    .child(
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
                    )
                    .when(
                        self.new_skin.is_some() && self.library_choice.is_none(),
                        |d| {
                            d.child(
                                Button::new("skin-to-library")
                                    .small()
                                    .ghost()
                                    .icon(Icon::new(IconName::Plus))
                                    .label(s::ADD_TO_LIBRARY)
                                    .disabled(self.library_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_pending_to_library(window, cx)
                                    })),
                            )
                        },
                    ),
            )
    }

    fn render_library(&self, look: &Look, kept: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // With nothing pending, the skin in use is the one marked.
        let marked = match &self.library_choice {
            Some(id) => Some(id.as_str()),
            None if self.new_skin.is_none() && !self.reset_skin => look.library_id.as_deref(),
            None => None,
        };
        let mut grid = h_flex().gap_2().flex_wrap();
        for item in &self.library {
            let skin = &item.skin;
            let (id, skin_id) = (skin.id.clone(), skin.id.clone());
            let view = cx.entity().downgrade();
            let (for_menu, busy) = ((view.clone(), view), self.library_busy);
            let selected = marked == Some(skin.id.as_str());
            let note = if look.library_id.as_deref() == Some(skin.id.as_str()) {
                SharedString::from(s::IN_USE)
            } else if self.kept_id.as_deref() == Some(skin.id.as_str()) {
                s::KEPT.into()
            } else if let Some(seen) = skin
                .seen
                .first()
                .filter(|seen| seen.at >= skin.added_at || !skin.added)
            {
                s::ago_short(seen.at, now).into()
            } else {
                s::ADDED.into()
            };
            let picture = match &item.thumb {
                Some(t) => img(t.clone())
                    .w(px(THUMB_W))
                    .h(px(THUMB_H))
                    .into_any_element(),
                None => div()
                    .w(px(THUMB_W))
                    .h(px(THUMB_H))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(s::CAPE_PICTURE_MISSING)
                    .into_any_element(),
            };
            grid = grid.child(
                v_flex()
                    .id(SharedString::from(format!("library-{}", skin.id)))
                    .w(px(LIBRARY_TILE_W))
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
                    .child(picture)
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_center()
                            .truncate()
                            .child(library_label(skin)),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_center()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(note),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_library_skin(id.clone(), window, cx)
                    }))
                    .context_menu(move |menu, _, _| {
                        let (choosing, removing) = for_menu.clone();
                        let (chosen, removed) = (skin_id.clone(), skin_id.clone());
                        menu.item(menu::entry(
                            IconName::Shirt,
                            s::CHOOSE,
                            move |window, cx| {
                                choosing
                                    .update(cx, |t, cx| {
                                        t.choose_library_skin(chosen.clone(), window, cx)
                                    })
                                    .ok();
                            },
                        ))
                        .separator()
                        .item(
                            menu::entry(
                                IconName::Trash,
                                s::REMOVE_FROM_LIBRARY,
                                move |window, cx| {
                                    removing
                                        .update(cx, |t, cx| {
                                            t.remove_library_skin(removed.clone(), window, cx)
                                        })
                                        .ok();
                                },
                            )
                            .danger()
                            .disabled(busy),
                        )
                    }),
            );
        }
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().font_medium().child(s::SKIN_LIBRARY))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(s::library_count(self.library.len())),
                    )
                    .child(div().flex_1())
                    .when(self.library_busy, |d| d.child(Spinner::new().small()))
                    .child(
                        Button::new("library-add")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::ADD_SKIN_FILES)
                            .disabled(self.library_busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_library_files(window, cx)
                            })),
                    ),
            )
            .child(help(s::SKIN_LIBRARY_HELP, cx))
            .when(kept, |d| d.child(help(s::SKIN_LIBRARY_KEEP_HELP, cx)))
            .map(|d| {
                if self.library.is_empty() {
                    d.child(help(s::SKIN_LIBRARY_EMPTY, cx))
                } else {
                    d.child(grid)
                }
            })
            .when(self.library_choice.is_some(), |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.library_name).small()))
                        .child(
                            Button::new("library-remove")
                                .small()
                                .ghost()
                                .icon(Icon::new(IconName::Trash))
                                .label(s::REMOVE_FROM_LIBRARY)
                                .disabled(self.library_busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(id) = this.library_choice.clone() {
                                        this.remove_library_skin(id, window, cx)
                                    }
                                })),
                        ),
                )
            })
            .when_some(look.library_problem.clone(), |d, p| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(s::library_problem(&p)),
                )
            })
            .when_some(self.library_problem.clone(), |d, p| {
                d.child(problem_panel("appearance-library", &p, None, cx))
            })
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
                    .child(self.render_library(&look, kept.is_some(), cx))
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

/// The library with a small front picture of each skin, newest first.
/// Runs on a worker thread; errors are messages.
fn library_with_pictures(launcher: &Launcher) -> Result<Vec<(LibrarySkin, Option<Image>)>, String> {
    let skins = skin_library::list(launcher).map_err(|e| Problem::from_error(&e).full_text())?;
    Ok(skins
        .into_iter()
        .map(|skin| {
            let picture = skin_library::picture(launcher, &skin.id)
                .ok()
                .map(|(_, texture)| {
                    ferrite_skin::render(
                        &Scene {
                            skin: &texture,
                            model: skin.model,
                            cape: None,
                            yaw: ferrite_skin::render::FRONT_YAW,
                            pitch: ferrite_skin::render::DEFAULT_PITCH,
                            outer_layer: true,
                        },
                        (THUMB_W * 2.) as u32,
                        (THUMB_H * 2.) as u32,
                    )
                });
            (skin, picture)
        })
        .collect())
}

/// A library skin's name for the list.
fn library_label(skin: &LibrarySkin) -> String {
    s::library_skin_name(
        skin.name.as_deref(),
        skin.seen.first().map(|seen| seen.account.as_str()),
    )
}

/// The library id of a kept own skin.
fn kept_skin_id(kept: &KeptLook) -> Option<String> {
    match &kept.skin {
        KeptSkin::Own { png, .. } => SkinTexture::from_png(png)
            .ok()
            .map(|t| skin_library::skin_id(&t)),
        KeptSkin::Default => None,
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
