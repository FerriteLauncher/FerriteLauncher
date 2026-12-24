//! In place of a profile's tabs while it is not known which folder is its
//! game directory: the folders it could be, and what else to do.

use ferrite_launcher::{
    FolderCandidate, FolderChoice, FolderProblem, FolderProblemKind, GameDir, Profile,
};
use gpui::{
    Context, IntoElement, ParentElement as _, PathPromptOptions, SharedString, Styled as _, Window,
    div, prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

pub struct FolderView {
    id: String,
    busy: bool,
    error: Option<String>,
}

impl FolderView {
    pub fn new(id: String) -> Self {
        Self {
            id,
            busy: false,
            error: None,
        }
    }

    fn choose(&mut self, choice: FolderChoice, cx: &mut Context<Self>) {
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || services.profiles().use_folder(&id, &choice));
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.error = match result {
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => Some(ferrite_app::Problem::from_error(&e).full_text()),
                    Err(e) => Some(e),
                };
                Self::look_again(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn look_again(cx: &mut Context<Self>) {
        let profiles = AppState::get(cx).profiles.clone();
        profiles.update(cx, |m, cx| m.reload(cx));
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(s::FOLDER_USE.into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = paths.await;
            this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.choose(FolderChoice::Existing(path), cx);
                    }
                }
                Ok(Err(e)) => {
                    this.error = Some(s::file_picker_failed(&e.to_string()));
                    cx.notify();
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn render_candidate(
        &self,
        i: usize,
        c: &FolderCandidate,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (open, choice) = (c.path.clone(), FolderChoice::Existing(c.path.clone()));
        h_flex()
            .gap_3()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::Folder).text_color(theme.muted_foreground))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(c.name()))
                    .child(help(
                        if c.used_before {
                            format!(
                                "{} · {}",
                                s::FOLDER_USED_BEFORE,
                                s::folder_holds(c.mods, c.worlds)
                            )
                        } else {
                            s::folder_holds(c.mods, c.worlds)
                        },
                        cx,
                    )),
            )
            .child(
                Button::new(SharedString::from(format!("open-folder-{i}")))
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::FolderOpen))
                    .label(s::FOLDER_OPEN)
                    .on_click(move |_, _, cx| cx.open_with_system(&open)),
            )
            .child(
                Button::new(SharedString::from(format!("use-folder-{i}")))
                    .small()
                    .outline()
                    .label(s::FOLDER_USE)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(choice.clone(), cx))),
            )
    }

    /// The panel for `problem` of `profile`.
    pub fn panel(
        &mut self,
        profile: &Profile,
        problem: &FolderProblem,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let expected = problem.expected.display().to_string();
        let (title, text) = match problem.kind {
            FolderProblemKind::Missing => (s::FOLDER_MISSING, s::folder_missing_text(&expected)),
            FolderProblemKind::Unsure => (s::FOLDER_UNSURE, s::folder_unsure_text(&expected)),
        };
        let own = profile.game_dir == GameDir::Instance;
        // The folder a user chose is made again only where nothing is.
        let can_empty = own || problem.kind == FolderProblemKind::Missing;
        let all = problem.expected.parent().map(|p| p.to_path_buf());
        let candidates: Vec<_> = problem
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| self.render_candidate(i, c, cx).into_any_element())
            .collect();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(IconName::TriangleAlert).text_color(theme.warning))
                    .child(div().font_medium().child(title)),
            )
            .child(div().text_sm().child(text))
            .children(candidates)
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .when(!own, |d| {
                        d.child(
                            Button::new("pick-folder")
                                .small()
                                .outline()
                                .icon(Icon::new(IconName::FolderOpen))
                                .label(s::FOLDER_CHOOSE)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.pick(cx))),
                        )
                    })
                    .when(can_empty, |d| {
                        d.child(
                            Button::new("empty-folder")
                                .small()
                                .outline()
                                .label(s::FOLDER_EMPTY)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.choose(FolderChoice::Empty, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("look-again")
                            .small()
                            .ghost()
                            .label(s::FOLDER_LOOK_AGAIN)
                            .on_click(cx.listener(|_, _, _, cx| Self::look_again(cx))),
                    )
                    .when_some(all.filter(|_| own), |d, all| {
                        d.child(
                            Button::new("all-folders")
                                .small()
                                .ghost()
                                .label(s::FOLDER_ALL)
                                .on_click(move |_, _, cx| cx.open_with_system(&all)),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl gpui::Render for FolderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = AppState::get(cx).profiles.read(cx).get(&self.id).cloned();
        match profile
            .as_ref()
            .and_then(|p| Some((p, p.folder.problem.clone()?)))
        {
            Some((profile, problem)) => self.panel(profile, &problem, window, cx),
            None => div().into_any_element(),
        }
    }
}
