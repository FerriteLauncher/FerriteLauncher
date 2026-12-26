//! `ferrite world add`, and which world `--world` means, for `ferrite
//! launch` and `ferrite profile launch`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_launcher::{
    AddedFile, FileWay, Launcher, LauncherConfig, LauncherError, World, WorldsError,
};

use crate::progress::Printer;

#[derive(Subcommand)]
pub enum WorldAction {
    /// Copy worlds into a profile, such as a downloaded map or a backup.
    /// What is there stays as it is.
    Add {
        /// Zip files or folders with worlds in them.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
    },
}

pub fn run(cfg: LauncherConfig, action: WorldAction) -> Result<()> {
    let WorldAction::Add { files, profile } = action;
    let launcher = Launcher::new(cfg);
    let profile = launcher
        .profiles()
        .resolve(profile.as_deref())
        .context("pass --profile, or see `ferrite profile list`")?;
    let mut worlds = Vec::new();
    for path in &files {
        let offer = launcher.offer_files(&profile, std::slice::from_ref(path))?;
        // Asked for by name, so what could be a world is one.
        let found = offer.files.into_iter();
        let (found, others): (Vec<_>, Vec<_>) =
            found.partition(|f| f.ways.contains(&FileWay::World));
        if let Some(news) = others.iter().flat_map(|f| &f.news).next() {
            bail!("{}: {}", path.display(), news.message());
        }
        if found.is_empty() {
            bail!("{} has no world in it", path.display());
        }
        worlds.extend(found.into_iter().map(|f| (f, FileWay::World)));
    }
    for (world, way) in &worlds {
        for news in world.news_for(*way) {
            eprintln!("note: {}: {}", world.title, news.message());
        }
    }
    let printer = Printer::new();
    let step = |p| {
        printer.copying(&p);
        true
    };
    let done = launcher.add_files(&profile, &worlds, &step);
    printer.finish();
    for added in &done.added {
        if let AddedFile::World(world) = added {
            println!("Added {} to {}.", label(world), profile.name);
        }
    }
    match done.failed.into_iter().next() {
        Some((_, e)) => Err(e.into()),
        None => Ok(()),
    }
}

/// The folder of the world `text` means (its folder or its name in the
/// game), which is what the game takes.
pub fn to_open(launcher: &Launcher, text: &str) -> Result<String> {
    match launcher.find_world(text) {
        Ok(world) => {
            eprintln!("Opening {}", label(&world));
            Ok(world.folder)
        }
        Err(LauncherError::Worlds(e @ WorldsError::NotFound { .. })) => {
            let worlds = launcher.worlds()?;
            if worlds.is_empty() {
                bail!("{e}; there are no worlds yet");
            }
            let list: Vec<_> = worlds.iter().map(label).collect();
            bail!("{e}; there are: {}", list.join(", "))
        }
        Err(e) => Err(e.into()),
    }
}

/// The name in the game, with the folder when that is another one.
fn label(w: &World) -> String {
    if w.name == w.folder {
        format!("{:?}", w.name)
    } else {
        format!("{:?} (folder {:?})", w.name, w.folder)
    }
}
