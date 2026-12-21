//! The Minecraft EULA. A server only starts once `eula.txt` says
//! `eula=true`, and that line is the user's agreement, not Ferrite's:
//! [`accept`] is only called when the user agreed in the launcher.

use std::fs;
use std::io;

use crate::{Result, ServerDir, io_err, refuse_symlink};

/// File the server reads the agreement from.
pub const EULA_FILE: &str = "eula.txt";
/// Where the Minecraft EULA can be read.
pub const EULA_URL: &str = "https://aka.ms/MinecraftEULA";

/// Whether `eula.txt` in the server directory says `eula=true`.
pub fn accepted(dir: &ServerDir) -> Result<bool> {
    let path = dir.path().join(EULA_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(io_err(&path)(e)),
    };
    Ok(text.lines().any(|line| {
        line.split_once('=')
            .is_some_and(|(k, v)| k.trim() == "eula" && v.trim().eq_ignore_ascii_case("true"))
    }))
}

/// Record that the user agreed to the Minecraft EULA: write `eula=true`
/// into `eula.txt`, keeping its comments. Only call this after the user
/// agreed, in their own action.
pub fn accept(dir: &ServerDir) -> Result<()> {
    dir.create()?;
    let path = dir.path().join(EULA_FILE);
    refuse_symlink(&path)?;
    let old = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io_err(&path)(e)),
    };
    let mut out: Vec<String> = old
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != "eula"))
        .map(str::to_owned)
        .collect();
    if out.is_empty() {
        out.push(format!(
            "#By changing the setting below to TRUE you are indicating your agreement to the EULA ({EULA_URL})."
        ));
        out.push(format!(
            "#Agreed by the user in Ferrite at Unix time {}",
            crate::now()
        ));
    }
    out.push("eula=true".to_owned());
    let mut text = out.join("\n");
    text.push('\n');
    fs::write(&path, text).map_err(io_err(&path))
}
