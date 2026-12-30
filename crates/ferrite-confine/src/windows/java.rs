//! Lets Java use the game's own files inside the AppContainer.
//!
//! Some of Java's methods look at every folder above a file, or at its drive.
//! The container may not look at `C:\` and `C:\Users`, and only an
//! administrator could allow that, so these methods fail, also for the files
//! that the game may use. Fabric asks for the real path of each of its
//! libraries and stops; NeoForge finds no library at all; Minecraft 26.4
//! cannot make a temporary file.
//!
//! A small Java agent in the game's Java goes on without what it may not look
//! at. It opens nothing to the game: it runs in the sandbox like the game
//! itself. Its source is `java/ferrite/SandboxedFiles.java`.

use std::io;
use std::path::Path;

use ferrite_sandbox::{Access, Policy, PrivateDirs};

const AGENT: &[u8] = include_bytes!("../../java/sandboxed-files.jar");
const NAME: &str = "sandboxed-files.jar";

/// Put the agent where the game of `policy` can read it. Gives the Java
/// argument that loads it, or `None` if this Java cannot load any.
pub fn prepare(policy: &Policy) -> io::Result<Option<String>> {
    if !takes_agents(policy) {
        return Ok(None);
    }
    let path = PrivateDirs::new(&policy.game_dir).root.join(NAME);
    // Another game of this profile may be using it, and then Windows keeps it
    // from being replaced.
    let is_there = path.symlink_metadata().is_ok_and(|m| m.is_file())
        && std::fs::read(&path).is_ok_and(|bytes| bytes == AGENT);
    if !is_there {
        write_new(&path)?;
    }
    Ok(argument(&policy.game_dir, &path))
}

/// The game starts in its game directory, and the path from there has only
/// plain letters. Java reads this argument in the code page of Windows, and
/// takes what follows a `=` for something else.
fn argument(game_dir: &Path, agent: &Path) -> Option<String> {
    let path = agent.strip_prefix(game_dir).ok()?;
    Some(format!("-javaagent:{}", path.display()))
}

/// Whether the Java of `policy` has the part that loads agents. One that was
/// put together with `jlink` may lack it, and would not start.
fn takes_agents(policy: &Policy) -> bool {
    (policy.paths(Access::ReadExec)).any(|java| {
        ["bin", "jre/bin"]
            .iter()
            .any(|bin| java.path.join(bin).join("instrument.dll").is_file())
    })
}

/// A link that the game left there is replaced, not followed.
fn write_new(path: &Path) -> io::Result<()> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = std::fs::File::create_new(path)?;
    file.write_all(AGENT)
}

#[cfg(test)]
mod tests {
    use ferrite_sandbox::{GameFiles, Host, HostOs, SandboxLevel};

    use super::*;

    #[test]
    fn the_agent_is_put_in_place() {
        let dir = tempfile::tempdir().unwrap();
        // Letters that not every code page has, and a `=`.
        let game_dir = dir.path().join("ゲーム=1");
        let files = GameFiles {
            java_executable: dir.path().join("java/bin/javaw.exe"),
            game_dir: game_dir.clone(),
            ..GameFiles::default()
        };
        let host = Host {
            os: HostOs::Windows,
            home: None,
            env: vec![],
            dev_entries: vec![],
            controllers: None,
            headless: false,
            xauthority: None,
        };
        let policy = ferrite_sandbox::policy(SandboxLevel::Filesystem, &files, &host).unwrap();
        let folder = game_dir.join(".ferrite/sandbox");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(prepare(&policy).unwrap(), None);
        assert!(!folder.join(NAME).exists());

        std::fs::create_dir_all(dir.path().join("java/bin")).unwrap();
        std::fs::write(dir.path().join("java/bin/instrument.dll"), "").unwrap();
        for before in [None, Some("changed"), None] {
            if let Some(text) = before {
                std::fs::write(folder.join(NAME), text).unwrap();
            }
            let argument = prepare(&policy).unwrap().unwrap();
            let path = argument.strip_prefix("-javaagent:").unwrap();
            assert!(path.is_ascii() && !path.contains('='), "{path}");
            assert_eq!(std::fs::read(game_dir.join(path)).unwrap(), AGENT);
        }
    }
}
