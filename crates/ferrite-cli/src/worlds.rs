//! Which world `--world` means, for `ferrite launch` and `ferrite profile
//! launch`.

use anyhow::{Result, bail};
use ferrite_launcher::{Launcher, LauncherError, World, WorldsError};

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
