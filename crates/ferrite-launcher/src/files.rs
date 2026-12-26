//! Adding files to a profile without saying what they are: which are mods,
//! packs, modpacks or worlds follows from what is in them, whatever they are
//! called. Mods go on as [`crate::jars`] has it. What is not certain is
//! asked, and never put somewhere on a guess.

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use ferrite_migrate::copy::{RESERVE_BYTES, size};
use ferrite_modpack::import::PackArchive;
use ferrite_modpack::installed::target_text;
use ferrite_mods::jars::is_newer;
use ferrite_net::disk::free_space;
use ferrite_packs::{FoundPack, PackKind};
use ferrite_profile::Profile;
use ferrite_tree::{Step, Tree, TreeError};
use ferrite_worlds::World;
use ferrite_worlds::new::{self as worlds, NewWorld};

use crate::{Launcher, LauncherError, OfferedJars, PackRuns};

/// A world that takes more is not copied without a word. Its zip may be much
/// smaller.
const LARGE_WORLD_BYTES: u64 = 4 << 30;

/// What a file may be, going by what is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Mod,
    Modpack,
    World,
    ResourcePack,
    ShaderPack,
    DataPack,
}

impl FileKind {
    fn with_article(self) -> &'static str {
        match self {
            FileKind::Mod => "a mod",
            FileKind::Modpack => "a modpack",
            FileKind::World => "a world",
            FileKind::ResourcePack => "a resource pack",
            FileKind::ShaderPack => "a shader pack",
            FileKind::DataPack => "a data pack",
        }
    }
}

/// What is to be known about a file before it goes anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileNews {
    /// It could be any of these.
    Several(Vec<FileKind>),
    /// Data packs belong to one world.
    DataPack,
    /// Of Minecraft for phones and consoles.
    Bedrock,
    /// An archive that is no zip file.
    OtherArchive,
    Unreadable(String),
    Unknown,
    UnknownFolder,
    /// Mods need a loader, which the profile has not.
    NoLoader,
    /// The very same pack is there, under this name.
    PackThere(String),
    /// Another pack has its name, so it gets this one.
    PackRenamed(String),
    /// One of so many worlds in the file or folder of this name.
    OneOf(usize, String),
    /// It is one of the profile's worlds.
    WorldHere,
    WorldOpen,
    /// The profile has worlds of the same name; it becomes one more.
    WorldBeside,
    /// A newer Minecraft version had it open last than the profile's.
    WorldNewer {
        world: String,
        profile: String,
    },
    WorldLarge(u64),
    NoSpace {
        needed: u64,
        free: u64,
    },
    /// A modpack for something else than the profile has.
    PackForOther {
        pack: String,
        profile: String,
    },
}

impl FileNews {
    /// One line in English about the file.
    pub fn message(&self) -> String {
        match self {
            FileNews::Several(kinds) => {
                let kinds: Vec<_> = kinds.iter().map(|k| k.with_article()).collect();
                format!(
                    "This could be {}. Choose where it goes.",
                    kinds.join(" or ")
                )
            }
            FileNews::DataPack => {
                "This is a data pack. It belongs in the datapacks folder of one of your worlds."
                    .into()
            }
            FileNews::Bedrock => {
                "This is for Minecraft: Bedrock Edition. Java Edition cannot use it.".into()
            }
            FileNews::OtherArchive => {
                "Ferrite reads zip files only. Unpack it, and drop the folder.".into()
            }
            FileNews::Unreadable(why) => {
                format!("This file cannot be read. Try to download it again. ({why})")
            }
            FileNews::Unknown => "Ferrite cannot tell what this is. If there are several things \
                 in it, unpack it and drop those."
                .into(),
            FileNews::UnknownFolder => {
                "Ferrite cannot tell what this folder is. Drop the files in it instead.".into()
            }
            FileNews::NoLoader => "This is a mod, and the profile has no mod loader. Choose one \
                 in Versions & Java first."
                .into(),
            FileNews::PackThere(name) => match name.as_str() {
                "" => "This very pack is there already.".into(),
                name => format!("This very pack is there already, as {name}."),
            },
            FileNews::PackRenamed(name) => {
                format!("Another pack has this name and stays. This one becomes {name}.")
            }
            FileNews::OneOf(n, file) => format!("One of {n} worlds in {file}."),
            FileNews::WorldHere => "This is one of the profile's worlds already.".into(),
            FileNews::WorldOpen => {
                "A game has this world open. Close the game, and drop it again.".into()
            }
            FileNews::WorldBeside => {
                "There is a world with this name. It stays, and this one is added beside it.".into()
            }
            FileNews::WorldNewer { world, profile } => format!(
                "Last played in Minecraft {world}. Opening it in {profile} can damage the copy."
            ),
            FileNews::WorldLarge(bytes) => format!("It takes {} on the disk.", size(*bytes)),
            FileNews::NoSpace { needed, free } => format!(
                "The disk is too full: it takes {}, and {} are free.",
                size(*needed),
                size(*free)
            ),
            FileNews::PackForOther { pack, profile } => format!(
                "It is for {pack} and this profile has {profile}, so it can only become a new \
                 profile."
            ),
        }
    }
}

/// What can be done with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileWay {
    /// Copy it to the packs of this kind and switch it on.
    Pack(PackKind),
    /// Copy it to the worlds.
    World,
    /// Make a new profile of the modpack.
    NewProfile,
    /// Add the modpack to the profile.
    Modpack,
    Leave,
}

/// A file, or a world in one, that the user wants to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedFile {
    pub path: PathBuf,
    pub title: String,
    pub version: Option<String>,
    pub icon: Option<Vec<u8>>,
    pub news: Vec<FileNews>,
    /// There is always one, and the first is the one to suggest.
    pub ways: Vec<FileWay>,
    pack: Option<FoundPack>,
    world: Option<NewWorld>,
}

impl OfferedFile {
    fn new(path: &Path) -> Self {
        let name = path.file_name().unwrap_or(path.as_os_str());
        Self {
            path: path.to_owned(),
            title: name.to_string_lossy().into_owned(),
            version: None,
            icon: None,
            news: Vec::new(),
            ways: vec![FileWay::Leave],
            pack: None,
            world: None,
        }
    }

    fn told(mut self, news: FileNews) -> Self {
        self.news.push(news);
        self
    }

    /// The name of the file as it is.
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }

    /// Whether it can be added without a word. A modpack never is: there are
    /// two things to do with one.
    pub fn is_plain(&self) -> bool {
        self.news.is_empty() && !self.ways.contains(&FileWay::NewProfile)
    }

    /// Whether nothing is left to do about it.
    pub fn is_there(&self) -> bool {
        matches!(
            self.news[..],
            [FileNews::PackThere(_)] | [FileNews::WorldHere]
        )
    }

    /// What is to be said when `way` is taken.
    pub fn news_for(&self, way: FileWay) -> impl Iterator<Item = &FileNews> {
        let counts = move |news: &&FileNews| match news {
            FileNews::PackRenamed(_) | FileNews::WorldBeside => way != FileWay::Leave,
            _ => true,
        };
        self.news.iter().filter(counts)
    }
}

/// The files that the user wants to add, before anything changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfferedFiles {
    /// Those that belong among the mods, if there are any.
    pub jars: Option<OfferedJars>,
    /// All others.
    pub files: Vec<OfferedFile>,
}

/// Something that was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddedFile {
    Pack(PackKind, String),
    World(World),
}

/// What [`Launcher::add_files`] did.
#[derive(Debug, Default)]
pub struct AddedFiles {
    pub added: Vec<AddedFile>,
    /// The titles of those that could not be added. The others were all the
    /// same.
    pub failed: Vec<(String, LauncherError)>,
}

/// What the files in `tree` make it, with the folder in it that is the pack.
/// None when it cannot be told, and more than one when it could be either.
fn kinds(tree: &Tree) -> Vec<(FileKind, String)> {
    const MODS: [&str; 5] = [
        "fabric.mod.json",
        "quilt.mod.json",
        "META-INF/neoforge.mods.toml",
        "META-INF/mods.toml",
        "mcmod.info",
    ];
    let at_top = |kind| vec![(kind, String::new())];
    if tree.is_zip() && MODS.iter().any(|m| tree.has_file(m)) {
        return at_top(FileKind::Mod);
    }
    if tree.is_zip() && is_modpack(tree) {
        return at_top(FileKind::Modpack);
    }
    let mut kinds: Vec<(FileKind, String)> = Vec::new();
    let found = worlds::folders(tree);
    kinds.extend(found.into_iter().map(|f| (FileKind::World, f)));
    let mut packs = packs_in(tree, "");
    if packs.is_empty() && kinds.is_empty() {
        // Zipped with its folder, perhaps with a text file beside it.
        let mut tops: Vec<&str> = tree
            .files()
            .filter_map(|f| f.split_once('/').map(|(top, _)| top))
            .filter(|top| *top != "__MACOSX")
            .collect();
        tops.sort_unstable();
        tops.dedup();
        if let [top] = tops[..] {
            packs = packs_in(tree, top);
        }
    }
    kinds.extend(packs);
    kinds
}

/// The kinds of packs that the folder `at` of `tree` may be.
fn packs_in(tree: &Tree, at: &str) -> Vec<(FileKind, String)> {
    let path = |name: &str| match at {
        "" => name.to_owned(),
        at => format!("{at}/{name}"),
    };
    let has = |name: &str| tree.has_folder(&path(name));
    let has_meta = tree.has_file(&path("pack.mcmeta"));
    // Newer packs may have all they change in folders for some versions.
    let has_overlay = |name: &str| {
        let (outer, inner) = (path(""), format!("{name}/"));
        let inside = |f: &str| {
            f.split_once('/')
                .is_some_and(|(_, f)| f.starts_with(&inner))
        };
        let mut files = tree.files().filter_map(|f| f.strip_prefix(&outer));
        files.any(inside)
    };
    let mut kinds = Vec::new();
    if has("shaders") {
        kinds.push(FileKind::ShaderPack);
    }
    if has_meta && (has("assets") || has_overlay("assets")) {
        kinds.push(FileKind::ResourcePack);
    }
    if has_meta && (has("data") || has_overlay("data")) {
        kinds.push(FileKind::DataPack);
    }
    if has_meta && kinds.is_empty() {
        kinds = vec![FileKind::ResourcePack, FileKind::DataPack];
    }
    kinds.into_iter().map(|k| (k, at.to_owned())).collect()
}

fn is_modpack(tree: &Tree) -> bool {
    if tree.has_file("modrinth.index.json") {
        return true;
    }
    // Others have a file of this name too, such as packs for Bedrock.
    let Ok(bytes) = tree.read_file("manifest.json", 32 << 20) else {
        return false;
    };
    let manifest: Result<serde_json::Value, _> = serde_json::from_slice(&bytes);
    manifest.is_ok_and(|m| m["manifestType"] == "minecraftModpack")
}

/// Whether the file `path` is a modpack.
pub fn is_modpack_file(path: &Path) -> bool {
    path.is_file() && Tree::look(path, 0).is_ok_and(|tree| is_modpack(&tree))
}

fn is_bedrock(tree: &Tree) -> bool {
    let ends = ["mcworld", "mcpack", "mcaddon", "mctemplate"];
    let end = tree.path().extension().and_then(|e| e.to_str());
    let is_named = end.is_some_and(|e| ends.iter().any(|end| e.eq_ignore_ascii_case(end)));
    let has_database = |world: &String| match &world[..] {
        "" => tree.has_folder("db"),
        world => tree.has_folder(&format!("{world}/db")),
    };
    is_named || worlds::folders(tree).iter().any(has_database)
}

/// Whether the file begins like an archive of another kind than zip.
fn is_other_archive(path: &Path) -> bool {
    const BEGINNINGS: [&[u8]; 5] = [
        b"Rar!",
        b"7z\xBC\xAF\x27\x1C",
        b"\x1F\x8B",
        b"\xFD7zXZ",
        b"\x28\xB5\x2F\xFD",
    ];
    let mut begins = Vec::new();
    let read = File::open(path).and_then(|f| f.take(8).read_to_end(&mut begins));
    read.is_ok() && BEGINNINGS.iter().any(|b| begins.starts_with(b))
}

fn has_end(path: &Path, end: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(end))
}

impl Launcher {
    /// Find out what the files and folders `paths` are, and what can be done
    /// with them in `profile`.
    pub fn offer_files(
        &self,
        profile: &Profile,
        paths: &[PathBuf],
    ) -> Result<OfferedFiles, LauncherError> {
        let mut out = OfferedFiles::default();
        let mut jars = Vec::new();
        for path in paths {
            let offered = OfferedFile::new(path);
            let tree = match Tree::look(path, worlds::DEPTH) {
                Ok(tree) => tree,
                // What is said about a jar is said there.
                Err(_) if has_end(path, "jar") => {
                    jars.push(path.clone());
                    continue;
                }
                Err(_) if is_other_archive(path) => {
                    out.files.push(offered.told(FileNews::OtherArchive));
                    continue;
                }
                Err(e) if has_end(path, "zip") || has_end(path, "mrpack") || path.is_dir() => {
                    out.files
                        .push(offered.told(FileNews::Unreadable(e.to_string())));
                    continue;
                }
                Err(_) => {
                    out.files.push(offered.told(FileNews::Unknown));
                    continue;
                }
            };
            if is_bedrock(&tree) {
                out.files.push(offered.told(FileNews::Bedrock));
                continue;
            }
            let kinds = kinds(&tree);
            match kinds[..] {
                [(FileKind::Mod, _)] => jars.push(path.clone()),
                // A library, a plugin, or a mod of before there was a file
                // that says so. Its source may know it.
                [] if has_end(path, "jar") => jars.push(path.clone()),
                [] if path.is_dir() => out.files.push(offered.told(FileNews::UnknownFolder)),
                [] => out.files.push(offered.told(FileNews::Unknown)),
                [(FileKind::Modpack, _)] => out.files.push(self.offer_modpack(profile, path)),
                _ if kinds.iter().all(|(k, _)| *k == FileKind::World) => {
                    for (_, folder) in &kinds {
                        let mut world = self.offer_world(profile, &tree, folder)?;
                        if kinds.len() > 1 && world.ways[0] == FileWay::World {
                            let from = offered.title.clone();
                            world.news.insert(0, FileNews::OneOf(kinds.len(), from));
                        }
                        out.files.push(world);
                    }
                }
                _ => out.files.push(self.offer_pack(profile, &tree, &kinds)?),
            }
        }
        match profile.loader {
            _ if jars.is_empty() => {}
            Some(_) => out.jars = Some(self.offer_jars(PackRuns::Client, profile, &jars)?),
            None => {
                let told = |path: &PathBuf| OfferedFile::new(path).told(FileNews::NoLoader);
                out.files.extend(jars.iter().map(told));
            }
        }
        Ok(out)
    }

    fn offer_modpack(&self, profile: &Profile, path: &Path) -> OfferedFile {
        let mut offered = OfferedFile::new(path);
        let archive = match PackArchive::open(path) {
            Ok(archive) => archive,
            Err(e) => return offered.told(FileNews::Unreadable(e.to_string())),
        };
        let info = archive.info();
        offered.title = info.name.clone();
        offered.version = info.version.clone();
        offered.ways = vec![FileWay::NewProfile, FileWay::Modpack, FileWay::Leave];
        // Without an answer, trying to add it tells.
        let Ok(minecraft) = self.minecraft_version(profile) else {
            return offered;
        };
        let theirs = target_text(&info.minecraft, info.loader.as_ref().map(|l| l.name()));
        let ours = profile.loader.as_ref().map(|l| l.kind.name());
        let ours = target_text(&minecraft, ours);
        let is_same = match &info.loader {
            Some(_) => theirs == ours,
            None => info.minecraft == minecraft,
        };
        // Its mods are what a modpack is added for.
        if !is_same || profile.loader.is_none() {
            offered.ways.retain(|w| *w != FileWay::Modpack);
        }
        if !is_same {
            offered.news.push(FileNews::PackForOther {
                pack: theirs,
                profile: ours,
            });
        }
        offered
    }

    /// The pack in `tree`, which may be any of `kinds`.
    fn offer_pack(
        &self,
        profile: &Profile,
        tree: &Tree,
        kinds: &[(FileKind, String)],
    ) -> Result<OfferedFile, LauncherError> {
        let mut offered = OfferedFile::new(tree.path());
        if let [(FileKind::DataPack, _)] = kinds {
            return Ok(offered.told(FileNews::DataPack));
        }
        let mut ways = Vec::new();
        for (kind, folder) in kinds {
            match kind {
                FileKind::ResourcePack => ways.push(FileWay::Pack(PackKind::ResourcePack)),
                FileKind::ShaderPack => ways.push(FileWay::Pack(PackKind::Shader)),
                FileKind::World if offered.world.is_none() => {
                    match worlds::read(tree, folder) {
                        Ok(world) => offered.world = Some(world),
                        Err(e) => return Ok(offered.told(FileNews::Unreadable(e.to_string()))),
                    }
                    ways.push(FileWay::World);
                }
                _ => {}
            }
        }
        let of_pack = |(k, folder): &(FileKind, String)| {
            matches!(k, FileKind::ResourcePack | FileKind::ShaderPack).then(|| folder.clone())
        };
        if let Some(folder) = kinds.iter().find_map(of_pack) {
            let pack = match tree.sub(&folder) {
                Ok(pack) => pack,
                Err(e) => return Ok(offered.told(FileNews::Unreadable(e.to_string()))),
            };
            offered.icon = pack.read_file("pack.png", 4 << 20).ok();
            offered.pack = Some(FoundPack {
                tree: pack,
                is_whole_zip: tree.is_zip() && folder.is_empty(),
            });
        }
        let mut names: Vec<FileKind> = kinds.iter().map(|k| k.0).collect();
        names.dedup();
        if names.len() > 1 {
            ways.insert(0, FileWay::Leave);
            offered.ways = ways;
            return Ok(offered.told(FileNews::Several(names)));
        }
        ways.push(FileWay::Leave);
        offered.ways = ways;
        let (FileWay::Pack(kind), Some(pack)) = (offered.ways[0], &offered.pack) else {
            return Ok(offered);
        };
        let packs = self.packs(profile)?;
        let same = match pack.is_whole_zip {
            true => packs.same_file(kind, &offered.path)?,
            false => None,
        };
        if let Some(there) = same {
            let other = match there == offered.name() {
                true => String::new(),
                false => there,
            };
            offered.ways = vec![FileWay::Leave];
            return Ok(offered.told(FileNews::PackThere(other)));
        }
        let (name, is_own) = packs.name_for(kind, pack)?;
        if !is_own {
            offered.news.push(FileNews::PackRenamed(name));
        }
        Ok(offered)
    }

    fn offer_world(
        &self,
        profile: &Profile,
        tree: &Tree,
        folder: &str,
    ) -> Result<OfferedFile, LauncherError> {
        let mut offered = OfferedFile::new(tree.path());
        let world = match worlds::read(tree, folder) {
            Ok(world) => world,
            Err(e) => return Ok(offered.told(FileNews::Unreadable(e.to_string()))),
        };
        let game_dir = self.game_dir_of(profile)?;
        offered.title = world.name.clone();
        offered.version = world.version.clone();
        offered.icon = world.icon.clone();
        if world.is_in(&game_dir) {
            return Ok(offered.told(FileNews::WorldHere));
        }
        if world.is_open() {
            return Ok(offered.told(FileNews::WorldOpen));
        }
        let on_disk = game_dir.ancestors().find(|d| d.is_dir());
        let needed = world.bytes.saturating_add(RESERVE_BYTES);
        if let Some(free) = on_disk.and_then(free_space).filter(|free| *free < needed) {
            let needed = world.bytes;
            return Ok(offered.told(FileNews::NoSpace { needed, free }));
        }
        offered.ways = vec![FileWay::World, FileWay::Leave];
        if !world.like(&game_dir)?.is_empty() {
            offered.news.push(FileNews::WorldBeside);
        }
        if world.bytes > LARGE_WORLD_BYTES {
            offered.news.push(FileNews::WorldLarge(world.bytes));
        }
        if let (Some(played), Ok(ours)) = (&world.version, self.minecraft_version(profile)) {
            if is_release(played) && is_release(&ours) && is_newer(played, &ours) {
                offered.news.push(FileNews::WorldNewer {
                    world: played.clone(),
                    profile: ours,
                });
                offered.ways = vec![FileWay::Leave, FileWay::World];
            }
        }
        offered.world = Some(world);
        Ok(offered)
    }

    /// Put the packs and worlds of `files` where the ways chosen for them say,
    /// and switch the packs on. Modpacks are left to the caller.
    pub fn add_files(
        &self,
        profile: &Profile,
        files: &[(OfferedFile, FileWay)],
        step: Step<'_>,
    ) -> AddedFiles {
        let mut out = AddedFiles::default();
        for (file, way) in files {
            let added = match way {
                FileWay::Pack(kind) => self.add_found_pack(profile, file, *kind, step),
                FileWay::World => self.add_new_world(profile, file, step),
                _ => continue,
            };
            match added {
                Ok(Some(added)) => out.added.push(added),
                Ok(None) => {}
                Err(e) => {
                    let is_ended = is_cancelled(&e);
                    out.failed.push((file.title.clone(), e));
                    if is_ended {
                        break;
                    }
                }
            }
        }
        out
    }

    fn add_found_pack(
        &self,
        profile: &Profile,
        file: &OfferedFile,
        kind: PackKind,
        step: Step<'_>,
    ) -> Result<Option<AddedFile>, LauncherError> {
        let Some(pack) = &file.pack else {
            return Ok(None);
        };
        let name = self.packs(profile)?.add_found(kind, pack, step)?;
        self.enable_pack(profile, kind, &name)?;
        Ok(Some(AddedFile::Pack(kind, name)))
    }

    fn add_new_world(
        &self,
        profile: &Profile,
        file: &OfferedFile,
        step: Step<'_>,
    ) -> Result<Option<AddedFile>, LauncherError> {
        let Some(world) = &file.world else {
            return Ok(None);
        };
        let game_dir = self.game_dir_of(profile)?;
        fs::create_dir_all(&game_dir).map_err(|error| {
            LauncherError::Worlds(ferrite_worlds::WorldsError::Io {
                path: game_dir.clone(),
                error,
            })
        })?;
        Ok(Some(AddedFile::World(worlds::add(&game_dir, world, step)?)))
    }
}

/// Whether the user ended the copy.
pub fn is_cancelled(e: &LauncherError) -> bool {
    use ferrite_packs::PacksError;
    use ferrite_worlds::WorldsError;
    matches!(
        e,
        LauncherError::Packs(PacksError::NotAdded { error, .. })
            | LauncherError::Worlds(WorldsError::NotAdded { error, .. })
            if matches!(error, TreeError::Cancelled)
    )
}

/// Whether `version` is a number like 1.21.4, and no snapshot, of which it
/// cannot be told what came before.
fn is_release(version: &str) -> bool {
    version.contains('.') && version.chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
mod tests;
