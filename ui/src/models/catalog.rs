//! Minecraft and loader versions for pickers, loaded once per session.

use std::collections::HashMap;
use std::sync::Arc;

use ferrite_app::catalog::{self, LoaderVersionEntry, VersionList};
use ferrite_launcher::ModLoader;
use gpui::Context;

use crate::background;
use crate::state::AppState;

#[derive(Debug, Clone)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Default)]
pub struct CatalogModel {
    versions: Option<Load<Arc<VersionList>>>,
    loaders: HashMap<(ModLoader, String), Load<Arc<Vec<LoaderVersionEntry>>>>,
}

impl CatalogModel {
    pub fn versions(&self) -> Option<&Load<Arc<VersionList>>> {
        self.versions.as_ref()
    }

    pub fn loader_versions(
        &self,
        loader: ModLoader,
        minecraft: &str,
    ) -> Option<&Load<Arc<Vec<LoaderVersionEntry>>>> {
        self.loaders.get(&(loader, minecraft.to_owned()))
    }

    /// Start loading the version list unless it is loaded or loading.
    pub fn ensure_versions(&mut self, cx: &mut Context<Self>) {
        if matches!(self.versions, Some(Load::Loading | Load::Ready(_))) {
            return;
        }
        self.versions = Some(Load::Loading);
        let services = AppState::services(cx);
        let load = background::run(move || catalog::versions(&services.launcher()));
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |this, cx| {
                this.versions = Some(match result {
                    Ok(Ok(list)) => Load::Ready(Arc::new(list)),
                    Ok(Err(p)) => Load::Failed(p.full_text()),
                    Err(e) => Load::Failed(e),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Start loading the loader versions for `minecraft`. Aliases such as
    /// `latest-release` are looked up in the version list first.
    pub fn ensure_loader_versions(
        &mut self,
        loader: ModLoader,
        minecraft: &str,
        cx: &mut Context<Self>,
    ) {
        let minecraft = self.resolve(minecraft).to_owned();
        let key = (loader, minecraft.clone());
        if matches!(self.loaders.get(&key), Some(Load::Loading | Load::Ready(_))) {
            return;
        }
        self.loaders.insert(key.clone(), Load::Loading);
        let services = AppState::services(cx);
        let load = background::run(move || {
            catalog::loader_versions(&services.launcher(), loader, &minecraft)
        });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |this, cx| {
                let value = match result {
                    Ok(Ok(list)) => Load::Ready(Arc::new(list)),
                    Ok(Err(p)) => Load::Failed(p.full_text()),
                    Err(e) => Load::Failed(e),
                };
                this.loaders.insert(key, value);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `latest-release` and `latest-snapshot` as version ids, when the
    /// list is loaded.
    pub fn resolve<'a>(&'a self, version: &'a str) -> &'a str {
        match (&self.versions, version) {
            (Some(Load::Ready(list)), "latest-release") => &list.latest_release,
            (Some(Load::Ready(list)), "latest-snapshot") => &list.latest_snapshot,
            _ => version,
        }
    }

    /// Forget everything, so pickers load again (after the mirrors changed).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.versions = None;
        self.loaders.clear();
        cx.notify();
    }
}
