//! TEMPORARY: installs real versions and starts them with and without the sandbox.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ferrite_accounts::MemoryStore;
use ferrite_accounts::auth::{
    Session, UserType,
    microsoft::{MicrosoftLogin, SERVICES_URL},
};
use ferrite_launcher::{Launcher, LauncherConfig, SandboxLevel};
use ferrite_net::download::CancelToken;

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).unwrap());
    let mut bad = 0;
    for what in std::env::args().skip(2) {
        // <minecraft>[:<loader>[:<jvm arg>]...]
        let mut parts = what.split(';');
        let minecraft = parts.next().unwrap().to_owned();
        let loader = parts.next().filter(|l| !l.is_empty());
        let jvm: Vec<String> = parts.map(str::to_owned).collect();
        for level in [SandboxLevel::Off, SandboxLevel::Filesystem] {
            println!("\n######## {what} {level}");
            let mut config = LauncherConfig::new(&root);
            config.game_dir = Some(root.join("instances").join(format!(
                    "{}-{level}",
                    what.replace([';', ':', '\\', '/', '='], "_")
                        .chars()
                        .take(40)
                        .collect::<String>()
                )));
            std::fs::create_dir_all(config.game_dir.as_ref().unwrap()).unwrap();
            if let Some(mods) = std::env::var_os("FERRITE_PROBE_MODS") {
                let to = config.game_dir.as_ref().unwrap().join("mods");
                std::fs::create_dir_all(&to).unwrap();
                for f in std::fs::read_dir(mods).unwrap() {
                    let f = f.unwrap();
                    std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
                }
            }
            config.sandbox = level;
            config.real_token = true;
            config.extra_jvm_args = jvm.clone();
            let launcher = Launcher::new(config).with_token_store(Arc::new(MemoryStore::new()));
            let mut accounts = launcher.load_accounts().unwrap();
            let session = Session {
                name: "Probe".into(),
                uuid: "00000000000000000000000000000001".into(),
                access_token: "not-a-token".into(),
                user_type: UserType::Msa,
                xuid: None,
                expires_at: Some(99_999_999_999),
            };
            launcher
                .add_microsoft_account(
                    &mut accounts,
                    MicrosoftLogin {
                        session: session.clone(),
                        refresh_token: None,
                        ownership_service: SERVICES_URL.into(),
                    },
                    "probe",
                )
                .unwrap();
            launcher.save_accounts(&accounts).unwrap();
            let cancel = CancelToken::default();
            let quiet = |e: ferrite_launcher::LaunchEvent| {
                let text = format!("{e:?}");
                if text.starts_with("Warning")
                    || text.starts_with("Sandboxed")
                    || text.starts_with("JavaSel")
                {
                    println!("{text}");
                }
            };
            let prepared = match launcher.prepare_with_loader(
                &minecraft,
                loader.map(|l| (l.parse().unwrap(), None)),
                &cancel,
                &quiet,
            ) {
                Ok(p) => p,
                Err(e) => {
                    println!("prepare failed: {e:?}");
                    bad += 1;
                    continue;
                }
            };
            // A software OpenGL beside java.exe, as the runner has no graphics.
            if let Some(gl) = std::env::var_os("FERRITE_PROBE_GL") {
                for f in [
                    "opengl32.dll",
                    "libgallium_wgl.dll",
                    "libglapi.dll",
                    "dxil.dll",
                ] {
                    let from = std::path::Path::new(&gl).join(f);
                    if from.is_file() {
                        std::fs::copy(&from, prepared.java.executable.with_file_name(f)).unwrap();
                    }
                }
            }
            let lines = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = lines.clone();
            let mut game = match launcher.launch(
                &prepared,
                &session,
                &quiet,
                Arc::new(move |_, l: &str| sink.lock().unwrap().push(l.to_owned())),
            ) {
                Ok(g) => g,
                Err(e) => {
                    println!("launch failed: {e:?}");
                    bad += 1;
                    continue;
                }
            };
            let start = Instant::now();
            let status = loop {
                if let Some(s) = game.try_wait().unwrap() {
                    break format!("{s}");
                }
                if start.elapsed() > Duration::from_secs(45) {
                    let _ = game.kill();
                    break "still running, stopped".into();
                }
                std::thread::sleep(Duration::from_millis(200));
            };
            std::thread::sleep(Duration::from_millis(500));
            let lines = lines.lock().unwrap();
            println!(
                "== {status} after {:?}, {} lines",
                start.elapsed(),
                lines.len()
            );
            let n = lines.len();
            for (i, l) in lines.iter().enumerate() {
                if i < 60 || i + 60 > n || (level.is_enabled() && i < 700) {
                    println!("  {}", l.chars().take(400).collect::<String>());
                }
            }
        }
    }
    println!("{bad} could not be started");
}
