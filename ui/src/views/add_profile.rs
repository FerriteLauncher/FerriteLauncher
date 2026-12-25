//! The New profile dialog: a new one, one from a modpack, or those of
//! another launcher. Each way is a view of its own, which stays as it is
//! while another one shows, so that looking around loses nothing.

use ferrite_launcher::PackSource;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window,
    prelude::FluentBuilder as _,
};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{WindowExt as _, v_flex};

use super::import_modpack::ImportView;
use super::migrate::MigrateView;
use super::new_profile::NewProfileView;
use super::project_details;
use crate::strings as s;

/// Where the new profile comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    New,
    Modpack,
    Launcher,
}

impl Way {
    const ALL: [Way; 3] = [Way::New, Way::Modpack, Way::Launcher];

    fn label(self) -> &'static str {
        match self {
            Way::New => s::WAY_NEW,
            Way::Modpack => s::WAY_MODPACK,
            Way::Launcher => s::WAY_LAUNCHER,
        }
    }
}

pub fn open(way: Way, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddProfileView::new(way, None, window, cx));
    show(view, window, cx);
}

/// The dialog for a new profile from the template `template` (an id).
pub fn open_with_template(template: &str, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddProfileView::new(Way::New, Some(template), window, cx));
    show(view, window, cx);
}

/// The dialog for a new profile from the modpack `source`.
pub fn open_with_pack(source: PackSource, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddProfileView::new(Way::Modpack, None, window, cx));
    let modpack = view.read(cx).modpack.clone();
    show(view, window, cx);
    if let Some(modpack) = modpack {
        modpack.update(cx, |v, cx| v.read(source, None, window, cx));
    }
}

fn show(view: Entity<AddProfileView>, window: &mut Window, cx: &mut App) {
    let shown = view.clone();
    window.open_dialog(cx, move |d, window, cx| {
        let width = match shown.read(cx).has_details(cx) {
            true => project_details::dialog_width(window),
            false => project_details::NARROW,
        };
        crate::widgets::enter_for_focused(d)
            .title(s::NEW_PROFILE)
            .w(width)
            .child(shown.clone())
    });
    // A dialog takes the focus when it opens.
    view.update(cx, |v, cx| v.focus_first(window, cx));
}

pub struct AddProfileView {
    way: Way,
    /// The way is given with a template.
    has_template: bool,
    new: Option<Entity<NewProfileView>>,
    modpack: Option<Entity<ImportView>>,
    launcher: Option<Entity<MigrateView>>,
    /// Has the focus where no text field takes it, so that Esc closes the
    /// dialog.
    focus: FocusHandle,
}

impl AddProfileView {
    fn new(way: Way, template: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new = template.map(|t| {
            let template = Some(t.to_owned());
            cx.new(|cx| NewProfileView::new(template, window, cx))
        });
        let mut this = Self {
            way,
            has_template: new.is_some(),
            new,
            modpack: None,
            launcher: None,
            focus: cx.focus_handle(),
        };
        this.make(window, cx);
        this
    }

    fn go(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        self.way = way;
        self.make(window, cx);
        self.focus_first(window, cx);
        cx.notify();
    }

    /// Make the view of the chosen way when it shows for the first time.
    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.way {
            Way::New if self.new.is_none() => {
                self.new = Some(cx.new(|cx| NewProfileView::new(None, window, cx)));
            }
            Way::Modpack if self.modpack.is_none() => {
                let view = cx.new(|cx| ImportView::new(window, cx));
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                self.modpack = Some(view);
            }
            Way::Launcher if self.launcher.is_none() => {
                let view = cx.new(MigrateView::new);
                // Tests do not look at the launchers of their computer.
                if !cfg!(test) {
                    view.update(cx, |v, cx| v.find(cx));
                }
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                self.launcher = Some(view);
            }
            _ => {}
        }
    }

    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.way, &self.new, &self.modpack) {
            (Way::New, Some(view), _) => view.update(cx, |v, cx| v.focus(window, cx)),
            (Way::Modpack, _, Some(view)) => view.update(cx, |v, cx| v.focus(window, cx)),
            _ => window.focus(&self.focus, cx),
        }
    }

    /// Whether there is still something to choose: not with a template, and
    /// not once a modpack or profiles are being copied.
    fn has_ways(&self, cx: &App) -> bool {
        let is_started = match self.way {
            Way::New => self.has_template,
            Way::Modpack => self
                .modpack
                .as_ref()
                .is_some_and(|v| v.read(cx).is_started()),
            Way::Launcher => self
                .launcher
                .as_ref()
                .is_some_and(|v| v.read(cx).is_started()),
        };
        !is_started
    }

    fn has_details(&self, cx: &App) -> bool {
        let modpack = self.modpack.as_ref().filter(|_| self.way == Way::Modpack);
        modpack.is_some_and(|v| v.read(cx).has_details(cx))
    }

    /// A folder is a launcher's, and a file a modpack.
    fn take_dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        if !self.has_ways(cx) {
            return;
        }
        if path.is_dir() {
            self.go(Way::Launcher, window, cx);
            if let Some(view) = &self.launcher {
                view.update(cx, |v, cx| v.take_folder(path, cx));
            }
        } else {
            self.go(Way::Modpack, window, cx);
            if let Some(view) = &self.modpack {
                view.update(cx, |v, cx| v.take_file(path, window, cx));
            }
        }
    }
}

impl Render for AddProfileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view: Option<AnyElement> = match self.way {
            Way::New => self.new.clone().map(IntoElement::into_any_element),
            Way::Modpack => self.modpack.clone().map(IntoElement::into_any_element),
            Way::Launcher => self.launcher.clone().map(IntoElement::into_any_element),
        };
        let selected = Way::ALL.iter().position(|w| *w == self.way);
        v_flex()
            .id("add-profile")
            .track_focus(&self.focus)
            .gap_4()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.take_dropped(paths, window, cx)
            }))
            .when(self.has_ways(cx), |d| {
                d.child(
                    TabBar::new("ways")
                        .underline()
                        .selected_index(selected.unwrap_or(0))
                        .children(Way::ALL.map(|w| Tab::new().label(w.label())))
                        .on_click(cx.listener(|this, index: &usize, window, cx| {
                            this.go(Way::ALL[*index], window, cx)
                        })),
                )
            })
            .children(view)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{Empty, press, wait_for, window_with};

    #[gpui::test]
    fn what_was_typed_stays_while_looking_at_another_way(cx: &mut TestAppContext) {
        let (_dir, _view, mut cx) = window_with(&[], cx, |_, _| Empty);
        let cx = &mut cx;
        let view = cx.update(|window, cx| {
            let view = cx.new(|cx| AddProfileView::new(Way::New, None, window, cx));
            show(view.clone(), window, cx);
            view
        });
        cx.run_until_parked();
        cx.simulate_input("My world");
        cx.update(|window, cx| view.update(cx, |v, cx| v.go(Way::Modpack, window, cx)));
        cx.run_until_parked();
        cx.simulate_input("/x/pack.zip");
        cx.update(|window, cx| view.update(cx, |v, cx| v.go(Way::New, window, cx)));
        cx.run_until_parked();
        // The first field has the focus again.
        cx.simulate_input("!");
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.new.as_ref().unwrap().read(cx).typed_name(cx), "My world!");
            let modpack = v.modpack.as_ref().unwrap().read(cx);
            assert_eq!(modpack.typed(cx), "/x/pack.zip");
            assert!(v.launcher.is_none(), "looked for launchers unasked");
        });
    }

    #[gpui::test]
    fn esc_closes_each_way(cx: &mut TestAppContext) {
        let (_dir, _view, mut cx) = window_with(&[], cx, |_, _| Empty);
        let cx = &mut cx;
        for way in Way::ALL {
            // As when the dialog was opened on another one.
            let first = if way == Way::New {
                Way::Modpack
            } else {
                Way::New
            };
            cx.update(|window, cx| {
                let view = cx.new(|cx| AddProfileView::new(first, None, window, cx));
                show(view.clone(), window, cx);
                view.update(cx, |v, cx| v.go(way, window, cx));
            });
            assert!(press("enter", cx), "{way:?}: Enter closed it");
            assert!(!press("escape", cx), "{way:?}: Esc did not close it");
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn what_is_dropped_finds_its_way(cx: &mut TestAppContext) {
        let game = tempfile::tempdir().unwrap();
        std::fs::write(game.path().join("options.txt"), "x").unwrap();
        let file = game.path().join("pack.mrpack");
        std::fs::write(&file, "not a pack").unwrap();
        let (_dir, view, mut cx) = window_with(&[], cx, |window, cx| {
            AddProfileView::new(Way::New, None, window, cx)
        });
        let cx = &mut cx;
        let mut drop = |path: &std::path::Path| {
            let paths = ExternalPaths([path.to_owned()].into_iter().collect());
            cx.update(|window, cx| {
                view.update(cx, |v, cx| v.take_dropped(&paths, window, cx));
                view.read(cx).way
            })
        };
        assert_eq!(drop(&file), Way::Modpack);
        assert_eq!(drop(game.path()), Way::Launcher);
        let launcher = view.read_with(cx, |v, _| v.launcher.clone().unwrap());
        wait_for(cx, |cx| launcher.read(cx).has_source(game.path()));
    }
}
