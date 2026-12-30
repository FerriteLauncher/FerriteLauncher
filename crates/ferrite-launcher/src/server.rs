//! The dedicated server of a profile: installing its files, the profile
//! mods it shares and the mods it has alone, its mods check, and the
//! command that starts it (see `ferrite-server`).

use std::sync::Arc;

use ferrite_java::JavaInstall;
use ferrite_loaders::{fml_version_in_args, javafml_version};
use ferrite_modpack::installed::PackRecords;
use ferrite_mods::check::{Environment, Report};
use ferrite_mods::scan::Side;
use ferrite_mods::{ModManager, ModSource, ServerSupport};
use ferrite_net::download::{CancelToken, Downloader, Progress};
use ferrite_process::Stream;
use ferrite_profile::{ModLoader, Profile, ServerSetting};
use ferrite_sandbox::{GameFiles, Host, SandboxLevel};
use ferrite_server::mods::{SharedMod, SyncReport};
use ferrite_server::properties::Properties;
use ferrite_server::{
    InstalledLoader, Launch, ServerDir, ServerRecord, StartOptions, eula, install,
};
use ferrite_sources::modrinth::Modrinth;

use crate::{GameCommand, JavaChoice, LaunchEvent, Launcher, LauncherError, Sandbox};

/// A step of a server install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStep {
    /// Reading the Minecraft version's metadata.
    Version,
    /// Picking the mod loader version.
    Loader,
    /// Downloading the server jar (and Fabric's libraries).
    Files,
    /// Downloading the NeoForge installer.
    Installer,
    /// Running the NeoForge installer.
    RunInstaller,
}

/// What happens during a server install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerEvent {
    Step(ServerStep),
    Download(Progress),
    /// Java runtime download and choice, warnings.
    Launch(LaunchEvent),
    /// A line of the NeoForge installer's output.
    InstallerOutput(String),
}

/// Where a profile's server stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerState {
    /// What is installed, if anything.
    pub record: Option<ServerRecord>,
    /// Whether the install still fits the profile's Minecraft version and
    /// loader (false when nothing is installed).
    pub fits: bool,
    /// Whether the user agreed to the Minecraft EULA for this server.
    pub eula: bool,
    pub port: u16,
    pub motd: Option<String>,
}

impl Launcher {
    /// The server directory of `profile` (whether it has a server or not).
    pub fn server_dir(&self, profile: &Profile) -> ServerDir {
        ServerDir::new(self.layout.server_dir(&profile.id))
    }

    fn server_setting<'a>(&self, profile: &'a Profile) -> Result<&'a ServerSetting, LauncherError> {
        profile
            .server
            .as_ref()
            .ok_or_else(|| LauncherError::NoServer(profile.name.clone()))
    }

    /// Where the server of `profile` stands, from the files on disk.
    pub fn server_state(&self, profile: &Profile) -> Result<ServerState, LauncherError> {
        let dir = self.server_dir(profile);
        let record = dir.record()?;
        let fits = match (&record, self.minecraft_version(profile)) {
            (Some(r), Ok(mc)) => r.fits(
                &mc,
                profile
                    .loader
                    .as_ref()
                    .map(|l| (l.kind, l.version.as_deref())),
            ),
            _ => false,
        };
        let props = Properties::load(&dir)?;
        Ok(ServerState {
            fits,
            eula: eula::accepted(&dir)?,
            port: props.port(),
            motd: props.get(ferrite_server::properties::MOTD),
            record,
        })
    }

    /// Install the server files for the profile's Minecraft version and
    /// loader (replacing an earlier install that no longer fits), and
    /// pick a Java for it. The world, `server.properties`, `eula.txt` and
    /// the mods are kept.
    pub fn install_server(
        &self,
        profile: &Profile,
        cancel: &CancelToken,
        on_event: &(dyn Fn(ServerEvent) + Sync),
    ) -> Result<ServerRecord, LauncherError> {
        let setting = self.server_setting(profile)?;
        let dir = self.server_dir(profile);
        dir.create()?;
        on_event(ServerEvent::Step(ServerStep::Version));
        let minecraft = self.minecraft_version(profile)?;
        let version = self.installer().version_json(&minecraft)?;
        let required = version.java_version.as_ref().map_or(8, |j| j.major_version);
        let component = version
            .java_version
            .as_ref()
            .map_or_else(|| "jre-legacy".to_owned(), |j| j.component.clone());
        let java = self.resolve_java_with(
            &JavaChoice::from(&setting.java),
            required,
            &component,
            cancel,
            &|e| on_event(ServerEvent::Launch(e)),
        )?;
        on_event(ServerEvent::Launch(LaunchEvent::JavaSelected(java.clone())));
        if cancel.is_cancelled() {
            return Err(LauncherError::Cancelled);
        }

        let downloader = Downloader::new(self.client.clone()).concurrency(self.config.concurrency);
        let download = |tasks| -> Result<(), LauncherError> {
            downloader
                .run(tasks, cancel, &|p| {
                    on_event(ServerEvent::Download(p.clone()))
                })
                .map_err(LauncherError::ServerDownload)?;
            if cancel.is_cancelled() {
                return Err(LauncherError::Cancelled);
            }
            Ok(())
        };
        let old = dir.record().ok().flatten();
        let pinned = profile.loader.as_ref().and_then(|l| l.version.clone());
        let mut record = match profile.loader.as_ref().map(|l| l.kind) {
            None => {
                on_event(ServerEvent::Step(ServerStep::Files));
                download(vec![install::vanilla_task(&version, &dir)?])?;
                ServerRecord::new(&minecraft, install::vanilla_launch(), required)
            }
            Some(ModLoader::Fabric) => {
                on_event(ServerEvent::Step(ServerStep::Loader));
                let meta = self.loaders().fabric();
                let loader = meta
                    .pick_loader(&minecraft, pinned.as_deref())
                    .map_err(|e| LauncherError::ListLoader {
                        loader: "Fabric",
                        minecraft: minecraft.clone(),
                        message: e.to_string(),
                    })?;
                let json = meta
                    .server_profile(&minecraft, &loader)
                    .map_err(ferrite_loaders::LoaderError::from)?;
                install::check_fabric_profile(&json, &minecraft)?;
                let (launch, mut tasks) = install::fabric_plan(
                    &json,
                    &self.layout,
                    self.installer().environment(),
                    &dir,
                )?;
                tasks.push(install::vanilla_task(&version, &dir)?);
                on_event(ServerEvent::Step(ServerStep::Files));
                download(tasks)?;
                let mut r = ServerRecord::new(&minecraft, launch, required);
                r.loader = Some(InstalledLoader {
                    kind: ModLoader::Fabric,
                    version: loader,
                });
                r
            }
            Some(ModLoader::NeoForge) => {
                on_event(ServerEvent::Step(ServerStep::Loader));
                let repo = self.loaders().neoforge();
                let picked = repo
                    .pick(Some(&minecraft), pinned.as_deref())
                    .map_err(ferrite_loaders::LoaderError::from)?;
                on_event(ServerEvent::Step(ServerStep::Installer));
                let task = repo.installer_task(&self.layout, &picked.version);
                let installer = task.dest.clone();
                download(vec![task])?;
                on_event(ServerEvent::Step(ServerStep::RunInstaller));
                let sink = |_: Stream, line: &str| {
                    on_event(ServerEvent::InstallerOutput(line.to_owned()));
                };
                // The installer's output arrives on its own threads; the
                // lines are collected and passed on from this one.
                let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
                let collect = lines.clone();
                let result = std::thread::scope(|scope| {
                    let worker = scope.spawn(|| {
                        install::run_neoforge_installer(
                            &java.executable,
                            &installer,
                            &dir,
                            cancel,
                            Arc::new(move |_, l: &str| {
                                collect.lock().unwrap().push(l.to_owned());
                            }),
                        )
                    });
                    while !worker.is_finished() {
                        for l in std::mem::take(&mut *lines.lock().unwrap()) {
                            sink(Stream::Stdout, &l);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    let result = worker.join().expect("installer thread");
                    for l in std::mem::take(&mut *lines.lock().unwrap()) {
                        sink(Stream::Stdout, &l);
                    }
                    result
                });
                if cancel.is_cancelled() {
                    return Err(LauncherError::Cancelled);
                }
                result?;
                let launch = install::neoforge_launch(&dir, &picked.version)?;
                let mut r = ServerRecord::new(&minecraft, launch, required);
                r.loader = Some(InstalledLoader {
                    kind: ModLoader::NeoForge,
                    version: picked.version,
                });
                r
            }
        };
        record.java_component = Some(component);
        record.installed_at = now();
        if let Some(old) = old {
            record.synced = old.synced;
        }
        dir.save_record(&record)?;
        Ok(record)
    }

    /// The Java that runs the installed server of `profile`.
    pub fn server_java(
        &self,
        profile: &Profile,
        record: &ServerRecord,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<JavaInstall, LauncherError> {
        let setting = self.server_setting(profile)?;
        let component = record.java_component.as_deref().unwrap_or("jre-legacy");
        self.resolve_java_with(
            &JavaChoice::from(&setting.java),
            record.java_major,
            component,
            cancel,
            on_event,
        )
    }

    /// The command that starts the installed server of `profile` with
    /// `java`. A profile with a sandbox runs the same mods in its server, so
    /// the server is confined too.
    pub fn server_command(
        &self,
        profile: &Profile,
        record: &ServerRecord,
        java: &JavaInstall,
    ) -> Result<GameCommand, LauncherError> {
        let dir = self.server_dir(profile);
        let mut options = StartOptions::from(self.server_setting(profile)?);
        let sandbox = self.server_sandbox(profile, &dir, record, java)?;
        if let Some(sandbox) = &sandbox {
            options.jvm_args.extend(sandbox.jvm_args().iter().cloned());
        }
        let mut spec = ferrite_server::command(&dir, record, &java.executable, &options);
        if let Some(sandbox) = &sandbox {
            sandbox.apply(&mut spec);
        }
        Ok(GameCommand {
            spec,
            sandbox,
            warnings: Vec::new(),
        })
    }

    /// What `profile` should know about the sandbox of its server before it
    /// starts.
    pub fn server_sandbox_note(&self, profile: &Profile) -> Option<&'static str> {
        if !profile.sandbox.is_enabled() {
            None
        } else if cfg!(windows) {
            Some(
                "the server runs without a sandbox: Windows would not let the game on this computer join it",
            )
        } else if profile.sandbox.blocks_network() {
            Some(
                "the server has the network, because nobody could join it otherwise; its files are limited as with filesystem",
            )
        } else {
            None
        }
    }

    fn server_sandbox(
        &self,
        profile: &Profile,
        dir: &ServerDir,
        record: &ServerRecord,
        java: &JavaInstall,
    ) -> Result<Option<Sandbox>, LauncherError> {
        // Programs in an AppContainer cannot be reached from this computer.
        if !profile.sandbox.is_enabled() || cfg!(windows) {
            return Ok(None);
        }
        let read_only = match &record.launch {
            Launch::Classpath { classpath, .. } => classpath.clone(),
            Launch::Jar { .. } | Launch::ArgsFile { .. } => Vec::new(),
        };
        let exe = &java.executable;
        let files = GameFiles {
            java_executable: std::fs::canonicalize(exe).unwrap_or_else(|_| exe.clone()),
            game_dir: dir.path().to_owned(),
            read_only,
            writable: Vec::new(),
            chosen: Vec::new(),
        };
        let host = Host::current().without_a_window();
        let policy = ferrite_sandbox::policy(SandboxLevel::Filesystem, &files, &host)
            .expect("an enabled level has a policy");
        Ok(Some(ferrite_confine::prepare(&policy)?))
    }

    /// The profile's mods and whether its server gets each. Empty for a
    /// profile without a mod loader.
    pub fn server_shared_mods(&self, profile: &Profile) -> Result<Vec<SharedMod>, LauncherError> {
        let setting = self.server_setting(profile)?;
        let Some(loader) = profile.loader.as_ref() else {
            return Ok(Vec::new());
        };
        let client = self.mods(profile)?;
        let mut manifest = client.manifest()?;
        // What the player does not use, the server goes without too.
        manifest.mods.retain(|m| !m.off);
        let untracked = client.untracked_files()?;
        Ok(ferrite_server::mods::shared_mods(
            &client.mods_dir(),
            &manifest,
            &untracked,
            loader.kind,
            setting,
        ))
    }

    /// Ask Modrinth whether the profile's Modrinth mods run on a server,
    /// for the ones whose record does not say yet. Returns how many
    /// records changed.
    pub fn look_up_server_support(&self, profile: &Profile) -> Result<usize, LauncherError> {
        let client = self.mods(profile)?;
        let ids: Vec<String> = client
            .manifest()?
            .mods
            .iter()
            .filter(|m| m.source == ModSource::Modrinth && m.server.is_none())
            .map(|m| m.project_id.clone())
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let modrinth =
            Modrinth::with_url(self.client.clone(), &self.config.mod_endpoints.modrinth_url);
        let found: Vec<(ModSource, String, ServerSupport)> = modrinth
            .projects(&ids)
            .map_err(|error| {
                LauncherError::Mods(ferrite_mods::ModsError::Provider {
                    source_name: "Modrinth",
                    error,
                })
            })?
            .into_iter()
            .filter_map(|p| p.server.map(|s| (ModSource::Modrinth, p.id, s)))
            .collect();
        Ok(client.record_server_support(&found)?)
    }

    /// Copy the shared mods into the server's `mods` folder and take out
    /// the ones no longer shared. Needs an installed server.
    pub fn sync_server_mods(&self, profile: &Profile) -> Result<SyncReport, LauncherError> {
        let dir = self.server_dir(profile);
        let mut record = dir
            .record()?
            .ok_or(ferrite_server::ServerError::NotInstalled)?;
        let shared = self.server_shared_mods(profile)?;
        let client_mods = self.game_dir_of(profile)?.join("mods");
        let report = ferrite_server::mods::sync(&dir, &client_mods, &shared, &mut record)?;
        dir.save_record(&record)?;
        Ok(report)
    }

    /// Mods the server of `profile` has alone: a manager for the server
    /// directory, for the profile's Minecraft version and loader. The
    /// jars copied from the profile count as files of the user's there,
    /// so their mods are not installed twice.
    pub fn server_mods(&self, profile: &Profile) -> Result<ModManager, LauncherError> {
        self.server_setting(profile)?;
        let target = self.mod_target(profile)?;
        let dir = self.layout.server_dir(&profile.id);
        let packs = PackRecords::read(&dir)?;
        Ok(ModManager::new(
            dir,
            target,
            self.mod_providers(),
            Downloader::new(self.client.clone()).concurrency(self.config.concurrency),
        )
        .with_pack_files(packs.jars())
        .with_shown(self.config.shown_versions)
        .with_cache_dir(self.layout.mod_cache_dir()))
    }

    /// Check the server's `mods` folder as the server loads it: relations
    /// declared for the client only are not checked.
    pub fn check_server_mods(
        &self,
        profile: &Profile,
        record: &ServerRecord,
        java_major: Option<u32>,
    ) -> Result<Option<Report>, LauncherError> {
        let Some(env) = self.server_mod_environment(profile, record, java_major) else {
            return Ok(None);
        };
        let mods = self.server_dir(profile).mods_dir();
        let (index, unreadable) = ferrite_mods::scan::scan_dir(&mods, env.loader)
            .map_err(|source| LauncherError::ModsFolder { path: mods, source })?;
        Ok(Some(ferrite_mods::check::check_with(
            &index,
            &unreadable,
            &env,
            &profile.overrides(),
        )))
    }

    /// The server that is installed as `record` says, as far as mods care.
    /// `None` without a loader.
    pub(crate) fn server_mod_environment(
        &self,
        profile: &Profile,
        record: &ServerRecord,
        java_major: Option<u32>,
    ) -> Option<Environment> {
        let loader = record.loader.as_ref()?;
        let dir = self.server_dir(profile);
        // The arguments the installer wrote say which FancyModLoader runs.
        let fml_version = match &record.launch {
            Launch::ArgsFile { file } => {
                let args = std::fs::read_to_string(ferrite_paths::join_relative(dir.path(), file));
                let fml = args.ok().as_deref().and_then(fml_version_in_args);
                fml.map(|fml| javafml_version(&dir.path().join("libraries"), &fml))
            }
            _ => None,
        };
        // Fabric's libraries are shared with the client.
        let libraries = match loader.kind {
            ModLoader::Fabric => self.layout.libraries_dir(),
            ModLoader::NeoForge => dir.path().join("libraries"),
        };
        let mixin_extras = crate::mod_check::mixin_extras(&libraries, loader.kind, &loader.version);
        Some(Environment {
            loader: loader.kind,
            minecraft: Some(record.minecraft.clone()),
            loader_version: Some(loader.version.clone()),
            fml_version,
            mixin_extras,
            java: java_major,
            side: Side::Server,
        })
    }

    /// Delete the server directory of `profile`, world included.
    pub fn delete_server(&self, profile: &Profile) -> Result<(), LauncherError> {
        Ok(self.server_dir(profile).delete()?)
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
