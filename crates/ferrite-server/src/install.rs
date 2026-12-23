//! What installing a server takes, per loader. The caller downloads the
//! tasks these functions plan and runs the NeoForge installer through
//! [`run_neoforge_installer`].
//!
//! - Vanilla: Mojang's server jar (`downloads.server` of the version
//!   JSON) as `server.jar`, started with `-jar`.
//! - Fabric: the vanilla jar, and the libraries of Fabric's server
//!   profile (`/v2/versions/loader/<game>/<loader>/server/json`) in the
//!   launcher's libraries folder. The loader's `KnotServer` starts with
//!   those on the classpath and finds the game through
//!   `fabric.gameJarPath`.
//! - NeoForge: its installer run with `--installServer <dir>`, which
//!   downloads the vanilla jar and the libraries into the server
//!   directory and writes the argument files the server starts with.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ferrite_meta::VersionJson;
use ferrite_meta::rules::Environment;
use ferrite_net::download::{CancelToken, DownloadTask};
use ferrite_paths::Layout;
use ferrite_process::{LaunchSpec, LineHandler};

use crate::{Launch, Result, SERVER_JAR, ServerDir, ServerError};

/// The JVM arguments file NeoForge's run scripts read first.
pub const USER_JVM_ARGS: &str = "user_jvm_args.txt";
/// The repository Fabric libraries come from when an entry names none.
pub const FABRIC_MAVEN: &str = "https://maven.fabricmc.net/";
/// The class Fabric's server starts with.
pub const FABRIC_SERVER_MAIN: &str = "net.fabricmc.loader.impl.launch.knot.KnotServer";

/// The download of Mojang's server jar for `version` into the server
/// directory.
pub fn vanilla_task(version: &VersionJson, dir: &ServerDir) -> Result<DownloadTask> {
    let d = version
        .downloads
        .get("server")
        .ok_or_else(|| ServerError::NoServerDownload(version.id.clone()))?;
    Ok(
        DownloadTask::new(d.url.clone(), dir.path().join(SERVER_JAR))
            .sha1(d.sha1.clone())
            .size(d.size),
    )
}

/// How a vanilla server starts.
pub fn vanilla_launch() -> Launch {
    Launch::Jar {
        jar: SERVER_JAR.to_owned(),
    }
}

/// Check a Fabric server profile fetched for `game`.
pub fn check_fabric_profile(json: &VersionJson, game: &str) -> Result<()> {
    if json.inherits_from.as_deref() != Some(game) {
        return Err(ServerError::FabricProfile(format!(
            "{} is for {:?}, not {game}",
            json.id, json.inherits_from
        )));
    }
    if json.main_class.is_none() {
        return Err(ServerError::FabricProfile(format!(
            "{} has no main class",
            json.id
        )));
    }
    if json.libraries.is_empty() {
        return Err(ServerError::FabricProfile(format!(
            "{} lists no libraries",
            json.id
        )));
    }
    Ok(())
}

/// How a Fabric server starts, and the library downloads it needs (into
/// the launcher's libraries folder).
pub fn fabric_plan(
    json: &VersionJson,
    layout: &Layout,
    env: &Environment,
    dir: &ServerDir,
) -> Result<(Launch, Vec<DownloadTask>)> {
    let plan = ferrite_install::libraries::plan(&json.libraries, env, layout, FABRIC_MAVEN)?;
    let main_class = json
        .main_class
        .clone()
        .unwrap_or_else(|| FABRIC_SERVER_MAIN.to_owned());
    let game_jar = dir.path().join(SERVER_JAR);
    Ok((
        Launch::Classpath {
            main_class,
            classpath: plan.classpath,
            jvm_args: vec![format!("-Dfabric.gameJarPath={}", game_jar.display())],
        },
        plan.downloads,
    ))
}

/// The arguments that run the NeoForge `installer` for the server in
/// `dir`.
pub fn neoforge_installer_args(installer: &Path, dir: &ServerDir) -> Vec<String> {
    vec![
        "-jar".to_owned(),
        installer.display().to_string(),
        "--installServer".to_owned(),
        dir.path().display().to_string(),
    ]
}

/// The argument file NeoForge `version`'s installer writes, relative to
/// the server directory.
pub fn neoforge_args_file(version: &str) -> String {
    let name = if cfg!(windows) {
        "win_args.txt"
    } else {
        "unix_args.txt"
    };
    format!("libraries/net/neoforged/neoforge/{version}/{name}")
}

/// How a NeoForge server installed in `dir` starts.
pub fn neoforge_launch(dir: &ServerDir, version: &str) -> Result<Launch> {
    let file = neoforge_args_file(version);
    if !ferrite_paths::join_relative(dir.path(), &file).is_file() {
        return Err(ServerError::NoArgsFile(file));
    }
    Ok(Launch::ArgsFile { file })
}

/// Run the NeoForge installer with `java` for the server in `dir`,
/// passing each output line to `on_line`. Stops the installer when
/// `cancel` is set.
pub fn run_neoforge_installer(
    java: &Path,
    installer: &Path,
    dir: &ServerDir,
    cancel: &CancelToken,
    on_line: Arc<LineHandler>,
) -> Result<()> {
    dir.create()?;
    let spec = LaunchSpec {
        program: java.to_owned(),
        args: neoforge_installer_args(installer, dir),
        working_dir: dir.path().to_owned(),
        env: Vec::new(),
        clear_env: false,
    };
    let mut process = ferrite_process::spawn(&spec, on_line)
        .map_err(|e| ServerError::InstallerFailed(e.to_string()))?;
    loop {
        if cancel.is_cancelled() {
            let _ = process.kill();
            let _ = process.wait();
            return Err(ServerError::InstallerFailed("stopped".into()));
        }
        match process.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(ServerError::InstallerFailed(e.to_string())),
        }
    }
    let status = process
        .wait()
        .map_err(|e| ServerError::InstallerFailed(e.to_string()))?;
    if !status.success() {
        return Err(ServerError::InstallerFailed(match status.code() {
            Some(c) => format!("it exited with code {c}"),
            None => "it was stopped".to_owned(),
        }));
    }
    Ok(())
}

/// Where Fabric's server libraries end up (for tests and front ends).
pub fn library_paths(launch: &Launch) -> Vec<PathBuf> {
    match launch {
        Launch::Classpath { classpath, .. } => classpath.clone(),
        _ => Vec::new(),
    }
}
