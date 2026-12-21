//! The profile templates on disk.

use ferrite_launcher::Template;
use gpui::Context;

use crate::background;
use crate::state::AppState;

#[derive(Default)]
pub struct TemplatesModel {
    /// By name, ignoring case.
    pub templates: Vec<Template>,
    /// Template files that could not be read.
    pub skipped: Vec<String>,
    pub loaded: bool,
    pub error: Option<String>,
}

impl TemplatesModel {
    pub fn get(&self, id: &str) -> Option<&Template> {
        self.templates.iter().find(|t| t.id == id)
    }

    /// Read the templates again, on a worker thread.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let load = background::run(move || services.templates().list());
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |this, cx| {
                this.loaded = true;
                match result {
                    Ok(Ok(list)) => {
                        this.templates = list.templates;
                        this.skipped = list
                            .problems
                            .iter()
                            .map(|(path, problem)| format!("{}: {problem:#}", path.display()))
                            .collect();
                        this.error = None;
                    }
                    Ok(Err(e)) => {
                        this.error = Some(ferrite_app::Problem::from_error(&e).full_text())
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Replace one template after it changed, or add it.
    pub fn put(&mut self, template: Template, cx: &mut Context<Self>) {
        match self.templates.iter_mut().find(|t| t.id == template.id) {
            Some(t) => *t = template,
            None => self.templates.push(template),
        }
        self.templates.sort_by_key(|t| t.name.to_lowercase());
        cx.notify();
    }

    pub fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        self.templates.retain(|t| t.id != id);
        cx.notify();
    }
}
