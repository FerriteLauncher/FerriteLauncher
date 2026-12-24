//! The files of modpacks that have to be downloaded by hand: which
//! profiles miss some, and the watch over the Downloads folder that puts
//! them in place as they arrive.
//!
//! The watch runs while a profile misses files and the window is open,
//! whatever page it shows. Every change of the profiles starts it again if
//! it ended; it ends by itself once nothing is missing.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use ferrite_app::Problem;
use ferrite_app::flows::downloads::{self, INTERVAL, Look};
use ferrite_app::flows::modpack::default_downloads;
use ferrite_launcher::{BlockedFile, Downloads, FillReport, LauncherError, Profile};
use gpui::{App, Context, Entity, EventEmitter};

use super::jobs::JobsModel;
use super::profiles::ProfilesModel;
use crate::background;
use crate::state::AppState;
use crate::strings as s;

/// Files of a profile's pack were put in place.
#[derive(Clone)]
pub struct FilesPlaced {
    pub profile: String,
    /// The profile's name.
    pub name: String,
    /// The names of the files.
    pub files: Vec<String>,
    /// How many are still missing.
    pub left: usize,
}

/// A file of a pack that has to be downloaded by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandFile {
    path: String,
    /// The name of the mod.
    pub title: String,
    pub file_name: String,
    /// Where it can be downloaded.
    pub page: Option<String>,
    pub in_place: bool,
}

/// The hand-downloaded files of one profile's pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackFiles {
    /// Those that are missing or were since Ferrite was started. They keep
    /// their order, so that no button moves when a file arrives.
    pub files: Vec<HandFile>,
    /// What keeps a downloaded file from being put in place.
    pub problems: Vec<String>,
    /// A job works on the profile (the game runs), so its files are left
    /// alone until that ended.
    pub held: bool,
    /// What came of the user asking to look, when nothing was found.
    pub note: Option<String>,
}

impl PackFiles {
    /// How many files are missing.
    pub fn missing(&self) -> usize {
        self.files.iter().filter(|f| !f.in_place).count()
    }

    /// Take what is missing now. Returns the names of the files that are
    /// in place since the last time.
    fn now_missing(&mut self, missing: &[BlockedFile]) -> Vec<String> {
        let mut names = Vec::new();
        for file in &mut self.files {
            let in_place = !missing.iter().any(|m| m.path.as_str() == file.path);
            if in_place && !file.in_place {
                names.push(file.file_name.clone());
            }
            file.in_place = in_place;
        }
        for m in missing {
            if !self.files.iter().any(|f| f.path == m.path.as_str()) {
                self.files.push(HandFile {
                    path: m.path.as_str().to_owned(),
                    title: m.title.clone().unwrap_or_else(|| m.file_name().to_owned()),
                    file_name: m.file_name().to_owned(),
                    page: m.page_url.clone(),
                    in_place: false,
                });
            }
        }
        names
    }

    fn take(&mut self, report: FillReport) -> Vec<String> {
        let mut names = self.now_missing(&report.missing);
        // Files placed at the first look were never seen missing, so only
        // their names are known.
        let in_place = report.placed.iter().map(|(p, _)| p);
        for path in in_place.chain(&report.already_there) {
            if !self.files.iter().any(|f| f.path == path.as_str()) {
                let name = path.file_name().to_owned();
                self.files.push(HandFile {
                    path: path.as_str().to_owned(),
                    title: name.clone(),
                    file_name: name.clone(),
                    page: None,
                    in_place: true,
                });
                names.push(name);
            }
        }
        self.held = false;
        if !names.is_empty() {
            self.note = None;
        }
        self.problems = report
            .mismatched
            .iter()
            .map(|(path, found)| s::mismatched_file(path.as_str(), &found.display().to_string()))
            .chain(
                report
                    .occupied
                    .iter()
                    .map(|(path, _)| s::occupied_file(path.as_str())),
            )
            .chain(
                report
                    .failed
                    .iter()
                    .map(|(path, why)| s::failed_file(path.as_str(), why)),
            )
            .collect();
        names
    }
}

/// What a look on a worker thread brings back.
struct Looked {
    dirs: Vec<PathBuf>,
    look: Look,
    /// Profiles with a running job, and what they miss.
    held: Vec<(Profile, Vec<BlockedFile>)>,
}

#[derive(Default)]
pub struct DownloadsModel {
    /// Locked by whoever puts files in place, so that never two do.
    downloads: Arc<Mutex<Downloads>>,
    /// Folders the user chose besides the Downloads folder.
    chosen: Vec<PathBuf>,
    /// The folders of the last look.
    pub watched: Vec<PathBuf>,
    /// Those of them that could not be read, with the reason.
    pub unreadable: Vec<(PathBuf, String)>,
    packs: HashMap<String, PackFiles>,
    /// Profiles whose files a dialog shows, which tells itself what
    /// arrives.
    shown: HashSet<String>,
    /// The profile whose files the user just asked to look for.
    pub asking: Option<String>,
    watching: bool,
}

impl EventEmitter<FilesPlaced> for DownloadsModel {}

impl DownloadsModel {
    pub fn new(profiles: &Entity<ProfilesModel>, cx: &mut Context<Self>) -> Self {
        cx.observe(profiles, |this, _, cx| this.watch(cx)).detach();
        Self::default()
    }

    /// `None` when nothing was missing since Ferrite was started, or
    /// nobody looked yet.
    pub fn files(&self, profile: &str) -> Option<&PackFiles> {
        self.packs.get(profile)
    }

    pub fn is_shown(&self, profile: &str) -> bool {
        self.shown.contains(profile)
    }

    pub fn set_shown(&mut self, profile: &str, shown: bool) {
        if shown {
            self.shown.insert(profile.to_owned());
        } else {
            self.shown.remove(profile);
        }
    }

    /// Held while files are put in place outside of the watch.
    pub fn lock(&self) -> Arc<Mutex<Downloads>> {
        self.downloads.clone()
    }

    /// Look now, and again every few seconds while files are missing.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watching {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| {
            while let Ok(look) = this.update(cx, |this, cx| this.look(cx)) {
                let looked = look.await;
                let again = this.update(cx, |this, cx| {
                    this.watching = looked.is_ok_and(|l| this.take(l, cx));
                    this.watching
                });
                if !again.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(INTERVAL).await;
            }
        })
        .detach();
    }

    fn look(&self, cx: &App) -> impl Future<Output = Result<Looked, String>> + use<> {
        let state = AppState::get(cx);
        let jobs: &JobsModel = state.jobs.read(cx);
        let (busy, free): (Vec<Profile>, Vec<Profile>) = state
            .profiles
            .read(cx)
            .profiles
            .iter()
            .cloned()
            .partition(|p| jobs.profile_busy(&p.id, cx));
        let (services, downloads) = (state.services.clone(), self.downloads.clone());
        let chosen = self.chosen.clone();
        background::run(move || {
            let mut dirs = default_downloads();
            for dir in chosen {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
            let launcher = services.launcher();
            let mut downloads = downloads.lock().unwrap_or_else(PoisonError::into_inner);
            let look = downloads::look(&launcher, &mut downloads, &free, &dirs);
            let held = launcher
                .missing_pack_files(&busy)
                .into_iter()
                .map(|p| {
                    let record = launcher.modpack_record(&p).ok().flatten();
                    (p, record.map(|r| r.blocked).unwrap_or_default())
                })
                .collect();
            Looked { dirs, look, held }
        })
    }

    /// Returns whether files are still missing.
    fn take(&mut self, looked: Looked, cx: &mut Context<Self>) -> bool {
        let Looked { dirs, look, held } = looked;
        let before = (
            self.packs.clone(),
            std::mem::replace(&mut self.watched, dirs),
            std::mem::replace(&mut self.unreadable, look.unreadable),
        );
        let mut seen = HashSet::new();
        for (profile, result) in look.profiles {
            seen.insert(profile.id.clone());
            let files = self.packs.entry(profile.id.clone()).or_default();
            let names = match result {
                Ok(report) => files.take(report),
                Err(e) => {
                    files.problems = vec![Problem::from_error(&e).full_text()];
                    Vec::new()
                }
            };
            self.tell(&profile, names, cx);
        }
        for (profile, missing) in held {
            seen.insert(profile.id.clone());
            let files = self.packs.entry(profile.id).or_default();
            files.now_missing(&missing);
            files.held = true;
        }
        // Filled in by the `ferrite` command meanwhile, or deleted.
        let profiles = AppState::get(cx).profiles.clone();
        let gone: Vec<String> = self
            .packs
            .iter()
            .filter(|(id, f)| !seen.contains(*id) && f.missing() > 0)
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            match profiles.read(cx).get(&id).cloned() {
                Some(profile) => {
                    let files = self.packs.entry(id).or_default();
                    let names = files.take(FillReport::default());
                    self.tell(&profile, names, cx);
                }
                None => {
                    self.packs.remove(&id);
                }
            }
        }
        if before.0 != self.packs || before.1 != self.watched || before.2 != self.unreadable {
            cx.notify();
        }
        !seen.is_empty()
    }

    fn tell(&self, profile: &Profile, files: Vec<String>, cx: &mut Context<Self>) {
        if !files.is_empty() {
            cx.emit(FilesPlaced {
                profile: profile.id.clone(),
                name: profile.name.clone(),
                files,
                left: self.files(&profile.id).map_or(0, PackFiles::missing),
            });
        }
    }

    /// The user wants `profile`'s files taken from the Downloads folder
    /// now, or from `folder`, which is watched too from now on.
    pub fn ask(&mut self, profile: &Profile, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let (services, downloads) = (AppState::services(cx), self.downloads.clone());
        if let Some(f) = &folder
            && !self.chosen.contains(f)
        {
            self.chosen.push(f.clone());
        }
        self.asking = Some(profile.id.clone());
        self.packs.entry(profile.id.clone()).or_default().note = None;
        cx.notify();
        let profile = profile.clone();
        cx.spawn(async move |this, cx| {
            let p = profile.clone();
            let result = background::run(move || {
                let dirs = folder.map_or_else(default_downloads, |f| vec![f]);
                let _one = downloads.lock().unwrap_or_else(PoisonError::into_inner);
                let report = services.launcher().fill_modpack(&p, &dirs)?;
                let looked_in: Vec<_> = dirs.iter().map(|d| d.display().to_string()).collect();
                Ok::<_, LauncherError>((report, looked_in.join(", ")))
            })
            .await;
            this.update(cx, |this, cx| {
                this.asking = None;
                let files = this.packs.entry(profile.id.clone()).or_default();
                let names = match result {
                    Ok(Ok((report, looked_in))) => {
                        let names = files.take(report);
                        if names.is_empty() && !looked_in.is_empty() {
                            files.note = Some(s::nothing_found(&looked_in));
                        }
                        names
                    }
                    Ok(Err(e)) => {
                        files.problems = vec![Problem::from_error(&e).full_text()];
                        Vec::new()
                    }
                    Err(e) => {
                        files.problems = vec![e];
                        Vec::new()
                    }
                };
                this.tell(&profile, names, cx);
                cx.notify();
                this.watch(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, title: &str) -> BlockedFile {
        let origin = serde_json::json!({"source": "modrinth"});
        serde_json::from_value(serde_json::json!({
            "path": path, "title": title, "origin": origin,
        }))
        .unwrap()
    }

    fn shown(files: &PackFiles) -> Vec<(&str, bool)> {
        files
            .files
            .iter()
            .map(|f| (f.title.as_str(), f.in_place))
            .collect()
    }

    #[test]
    fn files_keep_their_order_when_they_arrive() {
        let (a, b) = (file("mods/a.jar", "Mod A"), file("mods/b.jar", "Mod B"));
        let mut files = PackFiles::default();
        let found = |f: &BlockedFile| (f.path.clone(), PathBuf::from("/dl/x"));
        // One was there at the first look, so only its name is known.
        let names = files.take(FillReport {
            placed: vec![found(&file("mods/c.jar", "Mod C"))],
            missing: vec![a.clone(), b.clone()],
            ..Default::default()
        });
        assert_eq!(names, ["c.jar"]);
        let all = [("Mod A", false), ("Mod B", false), ("c.jar", true)];
        assert_eq!(shown(&files), all);

        files.note = Some("nothing found".into());
        let names = files.take(FillReport {
            placed: vec![found(&a)],
            mismatched: vec![found(&b)],
            missing: vec![b.clone()],
            ..Default::default()
        });
        assert_eq!(names, ["a.jar"]);
        let all = [("Mod A", true), ("Mod B", false), ("c.jar", true)];
        assert_eq!(shown(&files), all);
        assert_eq!((files.problems.len(), files.missing()), (1, 1));
        assert_eq!(files.note, None);

        // The same again changes nothing.
        let before = files.clone();
        let again = FillReport {
            mismatched: vec![found(&b)],
            missing: vec![b.clone()],
            ..Default::default()
        };
        assert!(files.take(again).is_empty());
        assert_eq!(files, before);

        assert_eq!(files.take(FillReport::default()), ["b.jar"]);
        assert!(files.missing() == 0 && files.problems.is_empty());
    }
}
