//! Mods from jar files that the user has, such as a download or one's own
//! build.
//!
//! [`ModManager::read_jars`] says what the files are: whether they are mods,
//! which project published them, found by their contents, and which jars in
//! the mods folder have the same mod. It changes nothing.
//! [`ModManager::plan_jars`] makes an [`InstallPlan`] with those that are
//! wanted. One that a source knows becomes a mod like any that is
//! downloaded, only that its file is copied. The others are copied without a
//! record ([`InstallPlan::jars`]). The files themselves stay where they are.
//!
//! What either needs is added like for any other mod, and a jar in the mods
//! folder that has the same mod makes way ([`InstallPlan::leaving`]), a jar
//! of the user's own too: two copies of a mod do not start.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use ferrite_jar::Jar;
use ferrite_net::download::{bytes_sha1, file_sha1};

use crate::model::{InstalledMod, ModSource, ModVersion, Project, ProviderError, is_safe_jar_name};
use crate::scan::{ScannedJar, read_jar};
use crate::switch::{Place, disk_name, jar_of_off_name, place};
use crate::{InstallPlan, ModManager, ModManifest, ModsError, Planner, Result, io_err};

/// What a file that is not a mod seems to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherFile {
    ResourcePack,
    ShaderPack,
    Modpack,
    /// For a server that runs plugins, such as Paper.
    Plugin,
    Unknown,
}

/// What a file is for the loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarKind {
    Mod,
    /// A mod for these loaders only.
    OtherLoader(Vec<&'static str>),
    NotAMod(OtherFile),
    /// It cannot be opened, or what it says about its mod cannot be read.
    Unreadable(String),
}

/// A jar in the mods folder with the same mod as a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SameMod {
    /// Its name while it is on.
    pub file: String,
    pub title: String,
    pub version: Option<String>,
    pub off: bool,
    /// It has the very same contents.
    pub same_file: bool,
    /// The launcher did not install it.
    pub by_hand: bool,
}

/// A file that the user wants among the mods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarFile {
    pub path: PathBuf,
    pub sha1: String,
    pub size: u64,
    pub kind: JarKind,
    pub jar: ScannedJar,
    /// The project and version it is from, if a source knows it.
    pub published: Option<Box<(Project, ModVersion)>>,
    /// Jars in the mods folder with the same mod.
    pub there: Vec<SameMod>,
}

impl JarFile {
    /// The name of the file as it is.
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }

    /// The name of the mod, or of the file when it does not say.
    pub fn title(&self) -> String {
        if let Some(published) = &self.published {
            return published.0.title.clone();
        }
        let first = self.jar.mods.first();
        first.map_or_else(|| self.name(), |m| m.name.clone().unwrap_or(m.id.clone()))
    }

    pub fn version(&self) -> Option<&str> {
        match &self.published {
            Some(published) => Some(&published.1.version_number),
            None => self.jar.mods.first()?.version.as_deref(),
        }
    }

    /// Whether `other` has the same mod.
    pub fn is_same_mod(&self, other: &JarFile) -> bool {
        let project = |f: &JarFile| {
            let published = f.published.as_ref()?;
            Some((published.0.source, published.0.id.clone()))
        };
        self.sha1 == other.sha1
            || project(self).is_some_and(|p| project(other) == Some(p))
            || self.jar.has_mod_of(&other.jar)
    }

    /// The name it gets in the mods folder: the one it was published under,
    /// without the ` (1)` of a second download, or its own.
    fn file_name(&self) -> String {
        let published = self.published.as_ref().map(|p| p.1.file.file_name.clone());
        let name = self.name();
        let own = jar_of_off_name(&name).unwrap_or(&name).to_owned();
        let made_up = self.jar.mods.first().map(|m| {
            let version = m.version.as_deref().unwrap_or("0");
            format!("{}-{version}.jar", m.id)
        });
        let names = [published, Some(own), made_up].into_iter().flatten();
        let mut safe = names.filter(|n| is_safe_jar_name(n));
        safe.next().unwrap_or_else(|| format!("{}.jar", self.sha1))
    }
}

/// What [`ModManager::read_jars`] found out.
#[derive(Debug, Default)]
pub struct JarsRead {
    /// One for each path, in their order.
    pub files: Vec<JarFile>,
    /// The sources that could not be asked. A file that only they know is
    /// taken for one that nobody knows.
    pub failed: Vec<(ModSource, ProviderError)>,
}

/// A mod to put into the mods folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JarPick<'a> {
    File(&'a JarFile),
    /// This version of its project, downloaded in place of the file, which
    /// does not fit.
    Instead(&'a JarFile, &'a ModVersion),
}

/// A jar that a plan copies into the mods folder and that no source knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedJar {
    pub path: PathBuf,
    /// Its name in the mods folder.
    pub file_name: String,
    pub sha1: String,
    pub title: String,
    pub version: Option<String>,
}

/// A jar that makes way for another one with the same mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeavingJar {
    /// Its name while it is on.
    pub file: String,
    pub title: String,
    pub version: Option<String>,
    pub off: bool,
    /// The title of the mod that takes its place.
    pub for_mod: String,
}

impl LeavingJar {
    pub(crate) fn disk_name(&self) -> String {
        disk_name(&self.file, self.off)
    }
}

/// A file as `loader` sees it, without looking at the mods folder.
fn kind_of(path: &Path, manager: &ModManager) -> (JarKind, ScannedJar) {
    let jar = match read_jar(path, manager.target.loader) {
        Ok(jar) => jar,
        Err(e) => return (JarKind::Unreadable(e.to_string()), ScannedJar::default()),
    };
    let holds_mods = jar.is_mod() || !jar.bundled.is_empty() || !jar.language_providers.is_empty();
    let kind = match holds_mods {
        true => JarKind::Mod,
        false if !jar.other_loaders.is_empty() => JarKind::OtherLoader(jar.other_loaders.clone()),
        false => JarKind::NotAMod(other_file(path)),
    };
    (kind, jar)
}

fn other_file(path: &Path) -> OtherFile {
    let Ok(jar) = Jar::open(path) else {
        return OtherFile::Unknown;
    };
    let has = |name: &str| jar.contains(name);
    let has_any = |folder: &str| !jar.files_under(folder).is_empty();
    if has("modrinth.index.json") || (has("manifest.json") && has("modlist.html")) {
        OtherFile::Modpack
    } else if has("plugin.yml") || has("paper-plugin.yml") {
        OtherFile::Plugin
    } else if has("pack.mcmeta") && has_any("assets/") {
        OtherFile::ResourcePack
    } else if has_any("shaders/") {
        OtherFile::ShaderPack
    } else {
        OtherFile::Unknown
    }
}

/// Whether the version `a` of a mod is newer than `b`, by their numbers.
pub fn is_newer(a: &str, b: &str) -> bool {
    crate::version::compare(a, b).is_gt()
}

impl ModManager {
    /// Look at `paths`, which the user wants among the mods.
    pub fn read_jars(&self, paths: &[PathBuf]) -> Result<JarsRead> {
        self.read(paths, true)
    }

    /// Look at the jar `path`, which the user built. No source is asked for
    /// it: it is the user's own, also when one of them has the same file.
    pub fn read_built(&self, path: &Path) -> Result<JarFile> {
        let mut read = self.read(&[path.to_owned()], false)?;
        Ok(read.files.remove(0))
    }

    fn read(&self, paths: &[PathBuf], ask: bool) -> Result<JarsRead> {
        let mut out = JarsRead::default();
        for path in paths {
            let (sha1, size, (kind, jar)) = match fs::read(path) {
                Ok(bytes) => (bytes_sha1(&bytes), bytes.len() as u64, kind_of(path, self)),
                Err(e) => {
                    let kind = JarKind::Unreadable(e.to_string());
                    (String::new(), 0, (kind, ScannedJar::default()))
                }
            };
            out.files.push(JarFile {
                path: path.clone(),
                sha1,
                size,
                kind,
                jar,
                published: None,
                there: Vec::new(),
            });
        }
        let manifest = self.manifest()?;
        if ask {
            self.recognise(&mut out, &manifest);
        }
        self.find_same_mods(&mut out.files, &manifest)?;
        Ok(out)
    }

    /// Ask the sources which project the files are from. When two know one,
    /// the source of the mod that is installed counts, or else the first.
    fn recognise(&self, read: &mut JarsRead, manifest: &ModManifest) {
        let readable = |f: &&mut JarFile| !matches!(f.kind, JarKind::Unreadable(_));
        let mut files: Vec<&mut JarFile> = read.files.iter_mut().filter(readable).collect();
        if files.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        for provider in &self.providers {
            let found = match provider.published(&paths) {
                Ok(found) => found,
                // The user did not set it up, and need not hear of it.
                Err(ProviderError::NotConfigured { .. }) => continue,
                Err(e) => {
                    read.failed.push((provider.source(), e));
                    continue;
                }
            };
            for (file, found) in files.iter_mut().zip(found) {
                let Some((project, mut version)) = found else {
                    continue;
                };
                let is_installed = manifest.get(project.source, &project.id).is_some();
                if file.published.is_some() && !is_installed {
                    continue;
                }
                version.file.sha1 = Some(file.sha1.clone());
                version.file.size = Some(file.size);
                // A library that its author made for this loader.
                let loader = self.target.loader.key();
                let for_loader = version.loaders.iter().any(|l| l == loader);
                if for_loader && file.kind == JarKind::NotAMod(OtherFile::Unknown) {
                    file.kind = JarKind::Mod;
                }
                if !matches!(file.kind, JarKind::NotAMod(_)) {
                    file.published = Some(Box::new((project, version)));
                }
            }
        }
    }

    fn find_same_mods(&self, files: &mut [JarFile], manifest: &ModManifest) -> Result<()> {
        let dir = self.mods_dir();
        let (index, _) = crate::scan::scan_dir(&dir, self.target.loader).map_err(io_err(&dir))?;
        let on = index.jars().iter().map(|j| (j, false));
        let off = index.off_jars().iter().map(|j| (j, true));
        let jars: Vec<_> = on.chain(off).collect();
        for file in files {
            if matches!(file.kind, JarKind::NotAMod(_) | JarKind::Unreadable(_)) {
                continue;
            }
            for (j, off) in &jars {
                let recorded = manifest
                    .mods
                    .iter()
                    .find(|m| m.file_name.eq_ignore_ascii_case(&j.file));
                let is_project = recorded.zip(file.published.as_ref());
                let is_project = is_project.is_some_and(|(m, p)| m.is(p.0.source, &p.0.id));
                let path = dir.join(disk_name(&j.file, *off));
                let is_long = |m: fs::Metadata| m.len() == file.size;
                let same_file = fs::metadata(&path).is_ok_and(is_long)
                    && file_sha1(&path).is_ok_and(|sha1| sha1 == file.sha1);
                if !is_project && !same_file && !j.jar.has_mod_of(&file.jar) {
                    continue;
                }
                let first = j.jar.mods.first();
                let own_title = first.map(|m| m.name.clone().unwrap_or(m.id.clone()));
                file.there.push(SameMod {
                    file: j.file.clone(),
                    title: recorded
                        .map(|m| m.title.clone())
                        .or(own_title)
                        .unwrap_or_else(|| j.file.clone()),
                    version: recorded
                        .map(|m| m.version_number.clone())
                        .or_else(|| first?.version.clone()),
                    off: *off,
                    same_file,
                    by_hand: recorded.is_none(),
                });
            }
        }
        Ok(())
    }

    /// The jar `file` in the mods folder, which has no record, as a source
    /// that published it knows it. `None` when none does.
    pub fn recognised(&self, file: &str) -> Result<Option<InstalledMod>> {
        let place = place(&self.mods_dir(), file);
        let off = place == Place::Off;
        let mut read = self.read_jars(&[self.mods_dir().join(disk_name(file, off))])?;
        let Some(published) = read.files.pop().and_then(|f| f.published) else {
            // Nobody can say so when a source did not answer.
            return match read.failed.pop() {
                Some((source, error)) => Err(ModsError::Provider {
                    source_name: source.name(),
                    error,
                }),
                None => Ok(None),
            };
        };
        let (project, version) = *published;
        let mut m = InstalledMod::new(&project, &version, &self.target, true);
        (m.file_name, m.off) = (file.to_owned(), off);
        Ok(Some(m))
    }

    /// Put `file`, which [`ModManager::read_built`] looked at, in the place
    /// of `old`, the jar of the build before it, without keeping that one for
    /// [`ModManager::undo`]: each build would push out the update there that
    /// can be undone. It is off when the old one is. Returns its name in the
    /// mods folder. `None`, and nothing changes, when that takes a plan: the
    /// old jar is not there, or another one has the same mod.
    pub fn put_built(&self, file: &JarFile, old: &str) -> Result<Option<String>> {
        let dir = self.mods_dir();
        let off = match place(&dir, old) {
            Place::On => false,
            Place::Off => true,
            Place::Missing => return Ok(None),
        };
        if file.there.iter().any(|s| s.file != old) {
            return Ok(None);
        }
        let mut names = Names::new(self, &[JarPick::File(file)]);
        names.0.remove(&old.to_ascii_lowercase());
        let name = names.take(&file.file_name());
        let jar = PlannedJar {
            path: file.path.clone(),
            file_name: name.clone(),
            sha1: file.sha1.clone(),
            title: file.title(),
            version: file.version().map(str::to_owned),
        };
        Copies::make_as(&[jar], &dir, off)?.place()?;
        let (new, old) = (dir.join(disk_name(&name, off)), disk_name(old, off));
        if !old.eq_ignore_ascii_case(&disk_name(&name, off)) {
            let old = dir.join(old);
            if let Err(e) = fs::remove_file(&old) {
                // Two jars with the same mod do not start.
                let _ = fs::remove_file(new);
                return Err(io_err(&old)(e));
            }
        }
        Ok(Some(name))
    }

    /// Delete the jar `file`, which has no record, from the mods folder. One
    /// that is not there, or that has a record, is left alone.
    pub fn take_out(&self, file: &str) -> Result<bool> {
        let recorded = self.manifest()?;
        let mut recorded = recorded.mods.iter();
        let off = match place(&self.mods_dir(), file) {
            _ if recorded.any(|m| m.file_name.eq_ignore_ascii_case(file)) => return Ok(false),
            Place::On => false,
            Place::Off => true,
            Place::Missing => return Ok(false),
        };
        let path = self.mods_dir().join(disk_name(file, off));
        fs::remove_file(&path).map_err(io_err(&path))?;
        Ok(true)
    }

    /// The version of the project of `file` to take in its place when it does
    /// not fit: the newest one that fits, a release if there is one.
    pub fn fitting_version(&self, file: &JarFile) -> Result<Option<ModVersion>> {
        let Some(published) = &file.published else {
            return Ok(None);
        };
        let versions = self.versions_of(published.0.source, &published.0.id, false)?;
        let newest = |channel| crate::pick_version(&versions, &self.target, channel);
        let found = newest(self.shown.channel).or_else(|| newest(crate::Channel::Alpha));
        Ok(found.cloned())
    }

    /// Plan putting `picks` into the mods folder and, with `dependencies`,
    /// what they need. The jars that [`JarFile::there`] names make way.
    pub fn plan_jars(&self, picks: &[JarPick<'_>], dependencies: bool) -> Result<InstallPlan> {
        let manifest = self.manifest()?;
        let mut planner = Planner::new(self, &manifest);
        planner.limit = crate::MAX_PLAN.max(picks.len() + crate::MAX_PLAN / 2);
        let mut names = Names::new(self, picks);
        for pick in picks {
            match pick {
                JarPick::Instead(file, version) => {
                    let Some(published) = &file.published else {
                        continue;
                    };
                    planner.make_way(file, &mut names);
                    planner.add(published.0.clone(), (*version).clone(), true, None)?;
                }
                JarPick::File(file) => planner.add_file(file, &mut names)?,
            }
        }
        if dependencies {
            planner.resolve_dependencies(self.shown.channel)?;
        }
        planner.finish()
    }
}

/// The file names that are taken, in lower case.
struct Names(HashSet<String>);

impl Names {
    fn new(manager: &ModManager, picks: &[JarPick<'_>]) -> Self {
        let mut names = HashSet::new();
        for entry in fs::read_dir(manager.mods_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            let name = jar_of_off_name(&name).unwrap_or(&name);
            names.insert(name.to_ascii_lowercase());
        }
        let published = picks.iter().filter_map(|p| match p {
            JarPick::Instead(_, v) => Some(&v.file.file_name),
            JarPick::File(f) => f.published.as_ref().map(|p| &p.1.file.file_name),
        });
        names.extend(published.map(|n| n.to_ascii_lowercase()));
        Self(names)
    }

    /// `name`, or the same with a number behind it when it is taken.
    fn take(&mut self, name: &str) -> String {
        let stem = &name[..name.len() - ".jar".len()];
        let numbered = (2..).map(|n| format!("{stem}-{n}.jar"));
        std::iter::once(name.to_owned())
            .chain(numbered)
            .find(|n| self.0.insert(n.to_ascii_lowercase()))
            .expect("some number is free")
    }
}

impl Planner<'_> {
    /// Have the jar of `m`, which has no record, leave for a version of the
    /// same project.
    pub(crate) fn leave_jar(&mut self, m: &InstalledMod) {
        let index = self.index();
        index.remove(&m.file_name);
        index.remove_off(&m.file_name);
        self.plan.leaving.push(LeavingJar {
            file: m.file_name.clone(),
            title: m.title.clone(),
            version: Some(m.version_number.clone()),
            off: m.off,
            for_mod: m.title.clone(),
        });
    }

    /// Have the jars with the same mod as `file` leave, but for the very same
    /// file.
    fn make_way(&mut self, file: &JarFile, names: &mut Names) {
        let title = file.title();
        let published = file.published.as_deref();
        let is_project = |s: &SameMod| {
            let mut recorded = self.manifest.mods.iter();
            let m = recorded.find(|m| m.file_name == s.file);
            m.zip(published)
                .is_some_and(|(m, p)| m.is(p.0.source, &p.0.id))
        };
        // Another version of the same project is replaced in the record.
        let leaving = file.there.iter();
        let leaving = leaving.filter(|s| !s.same_file && !is_project(s));
        let leaving: Vec<LeavingJar> = leaving
            .filter(|s| !self.plan.leaving.iter().any(|l| l.file == s.file))
            .map(|s| LeavingJar {
                file: s.file.clone(),
                title: s.title.clone(),
                version: s.version.clone(),
                off: s.off,
                for_mod: title.clone(),
            })
            .collect();
        let index = self.index();
        for l in &leaving {
            index.remove(&l.file);
            index.remove_off(&l.file);
            names.0.remove(&l.file.to_ascii_lowercase());
        }
        self.plan.leaving.extend(leaving);
    }

    fn add_file(&mut self, file: &JarFile, names: &mut Names) -> Result<()> {
        // The very same file is there: at most it goes on, or gets a record.
        let same = file.there.iter().find(|s| s.same_file);
        if let Some(same) = same.filter(|s| s.off) {
            self.switch_on(&same.file, None);
            return Ok(());
        }
        if same.is_some_and(|s| !s.by_hand || file.published.is_none()) {
            return Ok(());
        }
        self.make_way(file, names);
        if let Some((project, version)) = file.published.as_deref() {
            let mut version = version.clone();
            version.file.file_name = same.map_or_else(|| file.file_name(), |s| s.file.clone());
            let cached = self.manager.cache_path(&version);
            self.scanned.insert(cached, file.jar.clone());
            if let Some(i) = self.add(project.clone(), version, true, None)? {
                self.plan.mods[i].from = Some(file.path.clone());
            }
            return Ok(());
        }
        let file_name = names.take(&file.file_name());
        self.index().insert(file_name.clone(), file.jar.clone());
        self.plan.jars.push(PlannedJar {
            path: file.path.clone(),
            file_name,
            sha1: file.sha1.clone(),
            title: file.title(),
            version: file.version().map(str::to_owned),
        });
        Ok(())
    }
}

/// The copies of [`InstallPlan::jars`] beside their places, before anything
/// else changes.
pub(crate) struct Copies(Vec<(PathBuf, PathBuf)>);

impl Copies {
    pub(crate) fn make(jars: &[PlannedJar], dir: &Path) -> Result<Self> {
        Self::make_as(jars, dir, false)
    }

    /// The same with the mods switched `off`.
    fn make_as(jars: &[PlannedJar], dir: &Path, off: bool) -> Result<Self> {
        let mut copies = Copies(Vec::new());
        for jar in jars {
            if !is_safe_jar_name(&jar.file_name) {
                return Err(ModsError::UnsafeFileName {
                    title: jar.title.clone(),
                    file_name: jar.file_name.clone(),
                });
            }
            let part = dir.join(format!(".{}.ferrite-part", jar.file_name));
            let place = dir.join(disk_name(&jar.file_name, off));
            copies.0.push((part.clone(), place));
            fs::copy(&jar.path, &part).map_err(io_err(&jar.path))?;
            if file_sha1(&part).map_err(io_err(&part))? != jar.sha1 {
                return Err(ModsError::FileChanged(jar.path.clone()));
            }
        }
        Ok(copies)
    }

    /// Put them into their places.
    pub(crate) fn place(mut self) -> Result<()> {
        for (part, place) in std::mem::take(&mut self.0) {
            fs::rename(&part, &place).map_err(io_err(&place))?;
        }
        Ok(())
    }
}

impl Drop for Copies {
    fn drop(&mut self) {
        for (part, _) in &self.0 {
            let _ = fs::remove_file(part);
        }
    }
}
