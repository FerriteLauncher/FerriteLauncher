//! TEMPORARY: the real game, with the token and with a stand-in.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ferrite_accounts::MemoryStore;
use ferrite_accounts::auth::{Session, UserType, microsoft::{MicrosoftLogin, SERVICES_URL}};
use ferrite_launcher::{Launcher, LauncherConfig};
use ferrite_net::download::CancelToken;

const SECONDS: u64 = 30;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().unwrap());
    let minecraft = args.next().unwrap();
    let loader = args.next().filter(|l| !l.is_empty());
    std::fs::create_dir_all(&root).unwrap();
    for (round, given) in [true, false, false, true].into_iter().enumerate() {
        let services = format!("http://127.0.0.1:{}", 21000 + round);
        let port = 22000 + round;
        let python = |script: &str, args: &[String], out: &Path| {
            Command::new("python")
                .arg(format!("probe/{script}"))
                .args(args)
                .stdout(std::fs::File::create(out).unwrap())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap()
        };
        let name = format!("{round}-{}", if given { "given" } else { "withheld" });
        let asked = root.join(format!("{name}.asked"));
        let pings = root.join(format!("{name}.ping"));
        let mut s1 = python("services.py", &[(21000 + round).to_string()], &asked);
        let mut s2 = python(
            "ping_server.py",
            &[port.to_string(), SECONDS.to_string()],
            &pings,
        );
        let game_dir = root.join("instances").join(&name);
        let mods = game_dir.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(
            game_dir.join("options.txt"),
            "onboardAccessibility:false\nskipMultiplayerWarning:true\njoinedFirstServer:true\ntutorialStep:none\nsoundCategory_master:0.0\n",
        )
        .unwrap();
        for f in std::fs::read_dir("mods").unwrap() {
            let f = f.unwrap();
            std::fs::copy(f.path(), mods.join(f.file_name())).unwrap();
        }
        let mut config = LauncherConfig::new(&root);
        config.game_dir = Some(game_dir);
        config.services_url = services.clone();
        config.sandbox.files = false;
        config.sandbox.real_token = given;
        if given {
            config.extra_jvm_args = vec![format!(
                "-Dminecraft.api.discovery.host={services}/minecraft/client"
            )];
        }
        config.quick_play = Some(ferrite_launcher::QuickPlay::Multiplayer(format!(
            "127.0.0.1:{port}"
        )));
        let launcher = Launcher::new(config).with_token_store(Arc::new(MemoryStore::new()));
        let mut accounts = launcher.load_accounts().unwrap();
        let session = Session {
            name: "Alex".into(),
            uuid: "069a79f444e94726a5befca90e38aaf5".into(),
            access_token: "not-a-token".into(),
            user_type: UserType::Msa,
            xuid: None,
            expires_at: Some(99_999_999_999),
        };
        let login = MicrosoftLogin {
            session: session.clone(),
            refresh_token: None,
            ownership_service: SERVICES_URL.into(),
        };
        launcher
            .add_microsoft_account(&mut accounts, login, "probe")
            .unwrap();
        launcher.save_accounts(&accounts).unwrap();
        let quiet = |e: ferrite_launcher::LaunchEvent| {
            let text = format!("{e:?}");
            if text.starts_with("Warning") || text.starts_with("Launching") {
                println!("{}", text.chars().take(600).collect::<String>());
            }
        };
        let prepared = launcher
            .prepare_with_loader(
                &minecraft,
                loader.as_ref().map(|l| (l.parse().unwrap(), None)),
                &CancelToken::default(),
                &quiet,
            )
            .unwrap();
        // A software OpenGL beside java.exe, as the runner has no graphics.
        if let Some(gl) = std::env::var_os("FERRITE_PROBE_GL") {
            for f in [
                "opengl32.dll",
                "libgallium_wgl.dll",
                "libglapi.dll",
                "dxil.dll",
            ] {
                let from = Path::new(&gl).join(f);
                if from.is_file() {
                    std::fs::copy(&from, prepared.java.executable.with_file_name(f)).unwrap();
                }
            }
        }
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let mut game = launcher
            .launch(
                &prepared,
                &session,
                &quiet,
                Arc::new(move |_, l: &str| sink.lock().unwrap().push(l.to_owned())),
            )
            .unwrap();
        let start = Instant::now();
        let told = || std::fs::read_to_string(&pings).unwrap_or_default();
        while !told().contains("RTT")
            && start.elapsed() < Duration::from_secs(200)
            && game.try_wait().unwrap().is_none()
        {
            std::thread::sleep(Duration::from_millis(300));
        }
        println!(
            "== {minecraft} {name}: {} ({:?})",
            told().replace(['\r', '\n'], " "),
            start.elapsed()
        );
        let _ = game.kill();
        let _ = s1.kill();
        let _ = s2.kill();
        for l in std::fs::read_to_string(&asked).unwrap_or_default().lines() {
            println!("   asked {l}");
        }
        let lines = lines.lock().unwrap();
        println!("   {} lines in the log", lines.len());
        for l in lines
            .iter()
            .filter(|l| l.contains("WARN") || l.contains("ERROR") || l.contains("xception"))
            .take(40)
        {
            println!("   | {}", l.chars().take(220).collect::<String>());
        }
        if !told().contains("RTT") {
            for l in lines.iter().rev().take(60).rev() {
                println!("   ! {}", l.chars().take(300).collect::<String>());
            }
        }
    }
}
