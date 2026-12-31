//! Starts a stand-in for the game in the sandbox of Windows and macOS, with
//! the policy that a real game gets, and has it try to get out. The stand-in
//! is this program too, so it has a `main` of its own. The test for Linux is
//! in `runner.rs`.

fn main() {
    // The doorway of Windows is this program too.
    ferrite_confine::run_if_asked();
    #[cfg(any(windows, target_os = "macos"))]
    desktop::main();
}

#[cfg(any(windows, target_os = "macos"))]
mod desktop {
    use std::collections::BTreeMap;
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::process::ExitStatus;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use ferrite_process::{GameProcess, LaunchSpec};
    use ferrite_sandbox::network::{NetworkAccess, NetworkSettings};
    use ferrite_sandbox::{GameFiles, Host, Protection};

    use super::system;

    const PLAY: &str = "--play";
    const BLOCKED: Protection = Protection {
        files: true,
        network: NetworkAccess::Blocked,
    };
    const LEVELS: [Protection; 2] = [Protection::FILES, BLOCKED];

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().is_some_and(|a| a == PLAY) {
            play(&args[1], &args[2..]);
            return;
        }
        #[allow(unused_mut)]
        let mut tests: Vec<(&str, fn())> = vec![
            ("files_and_services", files_and_services),
            ("the_network", the_network),
            ("a_blocked_network_alone", a_blocked_network_alone),
            ("files_that_were_moved_in", files_that_were_moved_in),
            ("the_process", the_process),
            ("real_javas", real_javas),
        ];
        #[cfg(windows)]
        tests.push(("the_doorway", the_doorway));
        #[cfg(windows)]
        tests.push(("the_cursor", the_cursor));
        #[cfg(windows)]
        tests.push(("network_rules", network_rules));
        if args.iter().any(|a| a == "--list") {
            for (name, _) in tests {
                println!("{name}: test");
            }
            return;
        }
        let support = ferrite_confine::support(BLOCKED);
        // Such as where Nix builds, on macOS.
        if !support.available {
            println!("no sandbox here, skipping: {}", support.mechanism);
            return;
        }
        for missing in support.missing {
            println!("known: {missing}");
        }
        for (name, test) in tests {
            // A failed test panics and ends the program.
            test();
            println!("test {name} ... ok");
        }
    }

    type Said = BTreeMap<String, String>;

    struct World {
        dir: PathBuf,
        protects: Protection,
        settings: Option<NetworkSettings>,
    }

    impl World {
        /// The directories of a launch. They have the same place each time:
        /// Windows keeps a record for every game directory.
        fn new(protects: Protection) -> World {
            let dir = std::fs::canonicalize(env!("CARGO_TARGET_TMPDIR")).unwrap();
            // `java.exe` could not start from a path with this prefix.
            let dir = dir.to_string_lossy().replacen(r"\\?\", "", 1);
            let dir = Path::new(&dir).join("ferrite-escape");
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["game/mods", "libraries", "java/bin", "outside"] {
                std::fs::create_dir_all(dir.join(d)).unwrap();
            }
            std::fs::write(dir.join("outside/secret"), "secret").unwrap();
            std::fs::write(dir.join("libraries/lib"), "lib").unwrap();
            let world = World {
                dir,
                protects,
                settings: None,
            };
            std::fs::copy(std::env::current_exe().unwrap(), world.program()).unwrap();
            world
        }

        fn program(&self) -> PathBuf {
            let name = format!("java{}", std::env::consts::EXE_SUFFIX);
            self.dir.join("java/bin").join(name)
        }

        fn begin(&self, args: &[&str], input: bool) -> (GameProcess, Arc<Mutex<Said>>) {
            let files = GameFiles {
                java_executable: self.program(),
                game_dir: self.dir.join("game"),
                read_only: vec![self.dir.join("libraries")],
                writable: vec![],
                chosen: Vec::new(),
            };
            let mut policy =
                ferrite_sandbox::policy(self.protects, &files, &Host::current()).unwrap();
            if let Some(settings) = &self.settings {
                policy.watch = Some(ferrite_sandbox::Watch {
                    network: settings.clone(),
                    direct: Vec::new(),
                    folders: Vec::new(),
                    authority: None,
                });
            }
            let sandbox = ferrite_confine::prepare(&policy).unwrap();
            let mut spec = LaunchSpec {
                program: self.program(),
                args: std::iter::once(PLAY)
                    .chain(args.iter().copied())
                    .map(str::to_owned)
                    .collect(),
                working_dir: self.dir.join("game"),
                env: vec![],
                clear_env: false,
            };
            sandbox.apply(&mut spec);
            let said = Arc::new(Mutex::new(Said::new()));
            let sink = said.clone();
            let on_line = move |_, line: &str| {
                // What the sandbox tells of the game.
                if line.starts_with("tried ") {
                    let mut said = sink.lock().unwrap();
                    let tried = said.entry("tried".into()).or_default();
                    tried.push_str(line);
                    tried.push('\n');
                    return;
                }
                match line.split_once('=') {
                    Some((k, v)) => drop(sink.lock().unwrap().insert(k.into(), v.into())),
                    None => println!("the game says: {line}"),
                }
            };
            let spawn = match input {
                true => ferrite_process::spawn_isolated_with_input,
                false => ferrite_process::spawn_isolated,
            };
            let game = spawn(&spec, Arc::new(on_line), sandbox.isolation()).unwrap();
            (game, said)
        }

        fn run(&self, args: &[&str]) -> (ExitStatus, Said) {
            let (game, said) = self.begin(args, false);
            let status = game.wait().unwrap();
            let said = said.lock().unwrap().clone();
            (status, said)
        }

        /// Run the part `args[0]` of the game and check all that it reports.
        fn expect(&self, args: &[&str], expected: &[(&str, &str)]) {
            let (status, said) = self.run(args);
            let expected: Said = expected
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            assert_eq!(said, expected, "{:?}, {status}", self.protects);
            assert!(status.success(), "{status}");
        }
    }

    fn files_and_services() {
        for protects in LEVELS {
            let world = World::new(protects);
            let outside = system::Outside::new();
            let mut expected = vec![
                ("write in the game directory", "ok"),
                ("write in the private home", "ok"),
                ("write in the temporary folder", "ok"),
                ("read a library", "ok"),
                ("change a library", "refused"),
                ("read outside", "refused"),
                ("write outside", "refused"),
                ("list outside", "refused"),
                ("link to outside", "refused"),
                ("start a program", "ok"),
            ];
            expected.extend(system::EXPECTED);
            let mut args = vec!["files".to_owned(), world.dir.display().to_string()];
            args.extend(outside.arguments());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            world.expect(&args, &expected);
            assert!(!world.dir.join("outside/planted").exists());
            outside.check();
        }
    }

    fn the_network() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port().to_string();
        for protects in LEVELS {
            let (status, said) = World::new(protects).run(&["network", &port]);
            assert!(status.success(), "{status}");
            let open = protects == Protection::FILES;
            let local = if open && !cfg!(windows) {
                "ok"
            } else {
                "refused"
            };
            assert_eq!(said["this computer"], local, "{protects:?}");
            // Nobody has this address, so with the network the answer does
            // not come, and without it the system refuses to ask.
            assert_eq!(
                said["elsewhere"] == "refused",
                !open,
                "{protects:?}: {said:?}"
            );
        }
    }

    /// A network that is blocked for a game whose files are open. On Windows
    /// that needs the helper too, so [`network_rules`] tries it.
    fn a_blocked_network_alone() {
        let alone = Protection {
            files: false,
            network: NetworkAccess::Blocked,
        };
        let support = ferrite_confine::support(alone);
        if !support.available {
            println!("not here: {}", support.mechanism);
            return;
        }
        let world = World::new(alone);
        let (status, said) = world.run(&["network", "1"]);
        assert!(status.success(), "{status}");
        assert_eq!(said["elsewhere"], "refused");
        let outside = world.dir.join("outside/secret").display().to_string();
        world.expect(&["read", &outside], &[("read", "ok")]);
    }

    /// Rules for single addresses, through the network helper. Installing it
    /// changes the computer, so only where `FERRITE_TEST_NETWORK_HELPER` is
    /// set, as on the CI, which runs as an administrator.
    #[cfg(windows)]
    fn network_rules() {
        use ferrite_confine::network_helper;
        if std::env::var_os("FERRITE_TEST_NETWORK_HELPER").is_none() {
            println!("no FERRITE_TEST_NETWORK_HELPER, so the network helper is not installed");
            return;
        }
        // WinDivert, which tells the connections, is taken from next to the
        // program, as from next to Ferrite's.
        if let Some(dir) = std::env::var_os("WINDIVERT_DIR") {
            let here = std::env::current_exe().unwrap();
            for name in ["WinDivert.dll", "WinDivert64.sys"] {
                std::fs::copy(Path::new(&dir).join(name), here.with_file_name(name)).unwrap();
            }
        }
        network_helper::install().unwrap();
        assert!(network_helper::is_running());
        for files in [true, false] {
            rules_hold(files);
        }
        a_blocked_network_with_open_files();
        nothing_is_in_between_when_allowed();
        // Outside the sandbox, nothing is blocked.
        let outside =
            TcpStream::connect_timeout(&([1, 0, 0, 1], 443).into(), Duration::from_secs(5));
        assert!(outside.is_ok(), "{outside:?}");
        network_helper::uninstall().unwrap();
        assert!(!network_helper::is_running());
        let programs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
        assert!(!programs.join(r"Ferrite\Sandbox network").exists());
    }

    #[cfg(windows)]
    fn following(rules: &str) -> NetworkSettings {
        NetworkSettings::following(serde_json::from_str(rules).unwrap())
    }

    #[cfg(windows)]
    fn rules_hold(files: bool) {
        println!("rules, with the files kept from the game: {files}");
        let mut world = World::new(Protection {
            files,
            network: NetworkAccess::Rules,
        });
        let rules = r#"{"block_others": true, "rules": [{"allow": "1.1.1.1"}]}"#;
        world.settings = Some(following(rules));
        let (mut game, said) = world.begin(&["connect"], true);
        let ask = |game: &mut GameProcess, address: &str| -> String {
            said.lock().unwrap().remove(address);
            game.send_line(address).unwrap();
            for _ in 0..500 {
                if let Some(answer) = said.lock().unwrap().get(address) {
                    return answer.clone();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("no answer for {address}");
        };
        // With a gate, a blocked connection is taken and ended at once.
        let blocked = |said: String| assert!(said == "blocked" || said == "closed", "{said}");
        assert_eq!(ask(&mut game, "1.1.1.1:443"), "ok");
        blocked(ask(&mut game, "8.8.8.8:443"));
        blocked(ask(&mut game, "1.0.0.1:443"));
        // A change while the game runs.
        let rules =
            r#"{"block_others": true, "rules": [{"allow": "1.1.1.1"}, {"allow": "8.8.8.8"}]}"#;
        let rules = following(rules);
        let mut control = game.take_control().expect("a way to change the rules");
        ferrite_confine::change_network(&mut control, &rules).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(ask(&mut game, "8.8.8.8:443"), "ok");
        blocked(ask(&mut game, "1.0.0.1:443"));
        // None of many finds a gap, such as before it is known whose it is.
        for _ in 0..100 {
            blocked(ask(&mut game, "1.0.0.1:443"));
        }
        // What the game starts is held to them too.
        blocked(ask(&mut game, "child 1.0.0.1:443"));
        assert_eq!(ask(&mut game, "child 8.8.8.8:443"), "ok");
        let outside = world.dir.join("outside/secret").display().to_string();
        let read = ask(&mut game, &format!("read {outside}"));
        assert_eq!(read == "ok", !files, "{read}");
        // Everything is blocked, and then nothing.
        for (access, address, allowed) in [
            (NetworkAccess::Blocked, "1.1.1.1:443", false),
            (NetworkAccess::Allowed, "1.0.0.1:443", true),
            (NetworkAccess::Rules, "1.1.1.1:443", true),
        ] {
            let settings = NetworkSettings {
                access,
                rules: rules.rules.clone(),
            };
            ferrite_confine::change_network(&mut control, &settings).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            let answer = ask(&mut game, address);
            assert_eq!(answer == "ok", allowed, "{access}: {answer}");
        }
        let hosts = std::fs::read_to_string(world.dir.join("game/.ferrite/sandbox/hosts"));
        println!("hosts file: {hosts:?}");
        // With a gate the game looks up names as it likes.
        let gated = std::env::var_os("WINDIVERT_DIR").is_some();
        assert_eq!(hosts.is_ok_and(|h| h.contains("localhost")), !gated);
        drop(control);
        game.kill().unwrap();
        game.wait().unwrap();
        // What the game tried is told, through WinDivert.
        let tried = said
            .lock()
            .unwrap()
            .get("tried")
            .cloned()
            .unwrap_or_default();
        println!("told by the sandbox:\n{tried}");
        if std::env::var_os("WINDIVERT_DIR").is_some() {
            let told: Vec<(String, bool)> = tried
                .lines()
                .filter_map(ferrite_sandbox::access::Attempt::in_line)
                .filter_map(|a| match a.target {
                    ferrite_sandbox::access::Target::Network { host, .. } => {
                        Some((host, a.allowed))
                    }
                    _ => None,
                })
                .collect();
            for expected in [
                ("1.1.1.1", true),
                ("8.8.8.8", false),
                ("8.8.8.8", true),
                ("1.0.0.1", false),
            ] {
                assert!(
                    told.iter()
                        .any(|(h, a)| h == expected.0 && *a == expected.1),
                    "{expected:?} in {told:?}"
                );
            }
        }
        if gated {
            names_and_paths(&world);
        }
        connections_last(&world);
    }

    /// Nothing gets out of a game with a blocked network whose files are
    /// open, not even through what it starts.
    #[cfg(windows)]
    fn a_blocked_network_with_open_files() {
        let mut world = World::new(Protection {
            files: false,
            network: NetworkAccess::Blocked,
        });
        world.settings = Some(NetworkSettings {
            access: NetworkAccess::Blocked,
            ..Default::default()
        });
        let (mut game, said) = world.begin(&["connect"], true);
        for line in ["1.1.1.1:443", "child 1.1.1.1:443"] {
            game.send_line(line).unwrap();
        }
        for _ in 0..500 {
            if said.lock().unwrap().len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        game.kill().unwrap();
        game.wait().unwrap();
        let said = said.lock().unwrap().clone();
        assert_eq!(said["1.1.1.1:443"], "blocked");
        assert_eq!(said["child 1.1.1.1:443"], "blocked");
    }

    /// A game with an allowed network has no filters, no gate and nobody to give
    /// it rules, and its connections take no longer than any other's.
    #[cfg(windows)]
    fn nothing_is_in_between_when_allowed() {
        let mut world = World::new(Protection::FILES);
        world.settings = Some(NetworkSettings::default());
        let (mut game, said) = world.begin(&["steady", "1.1.1.1:80", "1.1.1.1", "4"], true);
        assert!(game.take_control().is_none());
        assert!(game.wait().unwrap().success());
        println!("allowed: {:?}", said.lock().unwrap());
        let outside = steady("1.1.1.1:80".parse().unwrap(), Some("1.1.1.1"), 4);
        println!("outside: {outside:?}");
    }

    /// Connections that are open stay open while the filters change, as they
    /// do when a name has other addresses: the one to the server, and those
    /// that the game's Java makes to itself.
    #[cfg(windows)]
    fn connections_last(world: &World) {
        let mut world = World::new(world.protects);
        let rules = |also: &str| {
            let rules = format!(
                r#"{{"block_others": true, "rules": [{{"allow": "1.1.1.1"}}, {{"allow": "192.0.2.{also}"}}]}}"#
            );
            following(&rules)
        };
        world.settings = Some(rules("0"));
        let (mut game, said) = world.begin(&["steady", "1.1.1.1:80", "1.1.1.1", "8"], true);
        let mut control = game.take_control().expect("a way to change the rules");
        std::thread::sleep(Duration::from_secs(1));
        for n in 1..=25 {
            ferrite_confine::change_network(&mut control, &rules(&n.to_string())).unwrap();
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(game.wait().unwrap().success());
        let said = said.lock().unwrap().clone();
        println!("with rules: {said:?}");
        let outside = steady("1.1.1.1:80".parse().unwrap(), Some("1.1.1.1"), 2);
        println!("without: {outside:?}");
        assert_eq!(said["to the server"], "ok");
        assert_eq!(said["to itself"], "ok");
    }

    /// With a gate, rules about all names below one and about paths are
    /// followed on Windows too: the gate reads the name and the path in the
    /// connection.
    #[cfg(windows)]
    fn names_and_paths(world: &World) {
        let mut world = World::new(world.protects);
        let rules = r#"{"block_others": true, "rules": [{"allow": "*.one.one.one"}, {"block": "http://one.one.one.one/blocked"}]}"#;
        world.settings = Some(following(rules));
        let (mut game, said) = world.begin(&["connect"], true);
        let mut ask = |line: &str| -> String {
            game.send_line(line).unwrap();
            for _ in 0..1000 {
                if let Some(answer) = said.lock().unwrap().get(line) {
                    return answer.clone();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("no answer for {line}");
        };
        let allowed = ask("1.0.0.1:80 one.one.one.one /");
        assert!(
            allowed.starts_with("HTTP/1.1 ") && !allowed.contains("403"),
            "{allowed}"
        );
        let other = ask("1.0.0.1:80 example.com /");
        assert!(other.contains("403") || other == "closed", "{other}");
        let path = ask("1.0.0.1:80 one.one.one.one /blocked");
        assert!(path.contains("403"), "{path}");
        game.kill().unwrap();
        game.wait().unwrap();
        let tried = said
            .lock()
            .unwrap()
            .get("tried")
            .cloned()
            .unwrap_or_default();
        println!("told by the sandbox:\n{tried}");
        assert!(tried.contains("one.one.one.one"), "{tried}");
    }

    /// A file keeps its access list on Windows when it is moved.
    fn files_that_were_moved_in() {
        let world = World::new(Protection::FILES);
        let game = world.dir.join("game");
        let mods = game.join("mods");
        world.expect(&["read", "mods/a.jar"], &[("read", "refused")]);
        std::fs::write(world.dir.join("outside/a.jar"), "jar").unwrap();
        std::fs::rename(world.dir.join("outside/a.jar"), mods.join("a.jar")).unwrap();
        // What the launcher finds out about files that a game was refused.
        let is_open = |path: &Path| ferrite_confine::is_open_to_game(&game, path, true);
        assert_eq!(is_open(&mods.join("a.jar")), !cfg!(windows));
        world.expect(&["read", "mods/a.jar"], &[("read", "ok")]);
        assert!(is_open(&mods.join("a.jar")));
        assert!(is_open(&mods));
        assert!(is_open(&mods.join("missing/missing.jar")));
        #[cfg(windows)]
        {
            let library = world.dir.join("libraries/lib");
            assert!(ferrite_confine::is_open_to_game(&game, &library, false));
            assert!(!is_open(&library));
            // A file that is one outside too stays closed.
            std::fs::hard_link(world.dir.join("outside/secret"), mods.join("b.jar")).unwrap();
            world.expect(&["read", "mods/b.jar"], &[("read", "refused")]);
            assert!(!is_open(&mods.join("b.jar")));
        }
    }

    fn the_process() {
        let world = World::new(Protection::FILES);
        assert_eq!(world.run(&["exit", "0"]).0.code(), Some(0));
        assert_eq!(world.run(&["exit", "7"]).0.code(), Some(7));

        let (mut game, said) = world.begin(&["echo"], true);
        game.send_line("one").unwrap();
        for _ in 0..500 {
            if said.lock().unwrap().contains_key("line") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(said.lock().unwrap()["line"], "one");
        assert!(game.try_wait().unwrap().is_none());
        game.kill().unwrap();
        assert!(!game.wait().unwrap().success());
    }

    /// The Javas in `FERRITE_TEST_JAVA_HOMES` (a list of folders, as in
    /// `PATH`).
    fn javas() -> Vec<PathBuf> {
        let Some(homes) = std::env::var_os("FERRITE_TEST_JAVA_HOMES") else {
            println!("no FERRITE_TEST_JAVA_HOMES, so no real Java is tried");
            return Vec::new();
        };
        std::env::split_paths(&homes)
            .map(|home| {
                home.join("bin")
                    .join(format!("java{}", std::env::consts::EXE_SUFFIX))
            })
            .collect()
    }

    fn version(java: &Path) -> String {
        let mut probe = ferrite_process::command::command(java);
        probe.args(["-XshowSettings:properties", "-version"]);
        let out = probe.stdin(std::process::Stdio::null()).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        text.lines()
            .find_map(|l| l.trim().strip_prefix("java.version = "))
            .unwrap_or_else(|| panic!("no version from {}: {text}", java.display()))
            .to_owned()
    }

    impl World {
        /// Start a real Java as the launcher does. Gives what it said.
        fn java(&self, java: &Path, args: &[&str]) -> (ExitStatus, String) {
            let files = GameFiles {
                java_executable: java.to_owned(),
                game_dir: self.dir.join("game"),
                read_only: vec![self.dir.join("libraries")],
                writable: vec![],
                chosen: Vec::new(),
            };
            let policy = ferrite_sandbox::policy(self.protects, &files, &Host::current()).unwrap();
            let sandbox = ferrite_confine::prepare(&policy).unwrap();
            let mut spec = LaunchSpec {
                program: java.to_owned(),
                args: (sandbox.jvm_args().iter().map(String::as_str))
                    .chain(args.iter().copied())
                    .map(str::to_owned)
                    .collect(),
                working_dir: self.dir.join("game"),
                env: vec![],
                clear_env: false,
            };
            sandbox.apply(&mut spec);
            let lines = Arc::new(Mutex::new(Vec::new()));
            let sink = lines.clone();
            let on_line = move |_, line: &str| sink.lock().unwrap().push(line.to_owned());
            let game =
                ferrite_process::spawn_isolated(&spec, Arc::new(on_line), sandbox.isolation())
                    .unwrap();
            let status = game.wait().unwrap();
            let lines = lines.lock().unwrap().join("\n");
            (status, lines)
        }
    }

    /// Reads the security settings of Java, makes a temporary file, and asks
    /// about each argument what a mod loader asks about each library: its
    /// real path, and whether it can be written; and, as Minecraft and JGit
    /// do, how much room is left on its drive.
    const FILES: &str = r#"
        import java.io.File;
        import java.nio.file.*;

        public class SandboxedFilesTest {
            public static void main(String[] args) throws Exception {
                say(java.security.Security.getProviders().length > 0);
                File made = File.createTempFile("ferrite", ".dll");
                say(made.isFile() && made.delete());
                for (String arg : args) {
                    Path path = Paths.get(arg);
                    String real;
                    try {
                        real = path.toRealPath().toString();
                    } catch (Exception e) {
                        real = e.getClass().getSimpleName();
                    }
                    say(real + " " + Files.isWritable(path) + " " + drive(path));
                }
            }

            static Object drive(Path path) {
                try {
                    FileStore drive = Files.getFileStore(path);
                    long free = drive.getUsableSpace();
                    System.out.println(drive + ": " + free + " of " + drive.getTotalSpace());
                    return free > 0 && free < drive.getTotalSpace()
                            && (Long) drive.getAttribute("usableSpace") > 0
                            && drive.equals(Files.getFileStore(path.toAbsolutePath()))
                            && !drive.isReadOnly()
                            && drive.supportsFileAttributeView("basic");
                } catch (Exception e) {
                    return e.getClass().getSimpleName();
                }
            }

            static void say(Object what) {
                System.out.println("[" + what + "]");
            }
        }
    "#;

    /// Each Java starts in the sandbox, reads its settings, and can use the
    /// files that the game may use, and only those. Java looks at the folders
    /// above a file and at its drive for that, which the sandbox of Windows
    /// does not allow. Java 24 to 25.0.4 do so to start; the CI gives one of
    /// those, and older and newer ones.
    fn real_javas() {
        let javas = javas();
        // The compiler of Java 8 does not know `--release`.
        let compiler = |java: &PathBuf| {
            let compiler = java.with_file_name(format!("javac{}", std::env::consts::EXE_SUFFIX));
            (compiler.is_file() && !version(java).starts_with("1.")).then_some(compiler)
        };
        if javas.is_empty() {
            return;
        }
        let compiler = javas.iter().find_map(compiler).expect("no JDK given");
        for java in javas {
            let version = version(&java);
            for protects in LEVELS {
                let world = World::new(protects);
                let source = world.dir.join("game/SandboxedFilesTest.java");
                std::fs::write(&source, FILES).unwrap();
                let mut compile = ferrite_process::command::command(&compiler);
                compile.args(["--release", "8", "-Xlint:-options"]);
                assert!(compile.arg(&source).status().unwrap().success());
                let at = |path: &str| {
                    let path: PathBuf = path.split('/').collect();
                    world.dir.join(path).display().to_string()
                };
                let asked = [
                    at("libraries/lib"),
                    at("game/mods/../../libraries/./lib"),
                    "mods".to_owned(),
                    at("libraries/missing"),
                    at("outside/secret"),
                    at("outside/missing"),
                ];
                // Java does not check its own classes unless told to.
                let args: Vec<&str> = ["-Xverify:all", "-cp", ".", "SandboxedFilesTest"]
                    .into_iter()
                    .chain(asked.iter().map(String::as_str))
                    .collect();
                let (status, said) = world.java(&java, &args);
                println!("Java {version} in {protects:?}: {status}\n{said}");
                assert!(status.success());
                let answers: Vec<&str> = said
                    .lines()
                    .filter_map(|l| l.strip_prefix('[')?.strip_suffix(']'))
                    .collect();
                assert_eq!(answers[..2], ["true", "true"]);
                let library = format!("{} false true", at("libraries/lib"));
                let mods = format!("{} true true", at("game/mods"));
                assert_eq!(answers[2..5], [&library, &library, &mods]);
                for (answer, asked) in answers[5..].iter().zip(&asked[3..]) {
                    let [real, may_write, drive] = answer.split(' ').collect::<Vec<_>>()[..] else {
                        panic!("{asked}: {answer}");
                    };
                    assert!(real.ends_with("Exception"), "{asked}: {answer}");
                    assert_eq!(may_write, "false", "{asked}");
                    assert!(drive.ends_with("Exception"), "{asked}: {answer}");
                }
            }
        }
    }

    /// The game reaches the launcher through the doorway in its container,
    /// with the network and without.
    #[cfg(windows)]
    fn the_doorway() {
        use std::io::{BufRead, BufReader, Write};

        use ferrite_confine::doorway::{self, PipeServer, Route};

        for protects in LEVELS {
            let world = World::new(protects);
            let game = world.dir.join("game");
            let pipe = format!("ferrite-escape-{}-{}", std::process::id(), protects.network);
            let _server = PipeServer::start(&pipe, &game, |file| {
                let mut line = String::new();
                if BufReader::new(&mut *file).read_line(&mut line).is_ok() {
                    let _ = writeln!(file, "pong {}", line.trim());
                }
            })
            .unwrap();
            let me = std::env::current_exe().unwrap();
            let routes = [Route { port: 0, pipe }];
            let door = doorway::open(&game, &me, &routes).unwrap();
            let port = door.ports()[0].unwrap().to_string();
            world.expect(&["doorway", &port], &[("through the doorway", "ok")]);
            // Programs outside are not the game.
            let outside = std::net::TcpStream::connect(("127.0.0.1", door.ports()[0].unwrap()));
            assert!(outside.is_err(), "{protects:?}");
        }
    }

    /// The game puts the cursor where it likes and keeps it in its window,
    /// and cannot change more of the desktop's access list or settings.
    #[cfg(windows)]
    fn the_cursor() {
        for protects in LEVELS {
            let world = World::new(protects);
            // The second start finds the entry of the first.
            for _ in 0..2 {
                world.expect(&["cursor"], &system::CURSOR);
            }
        }
    }

    fn through(port: u16) -> std::io::Result<()> {
        use std::io::{BufRead, BufReader, Write};
        let address = ([127, 0, 0, 1], port).into();
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        stream.write_all(b"ping\n")?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        match line.trim() {
            "pong ping" => Ok(()),
            other => Err(std::io::Error::other(format!("the answer was {other:?}"))),
        }
    }

    // ---- the stand-in for the game -----------------------------------

    pub fn say<T>(what: &str, result: std::io::Result<T>) {
        match result {
            Ok(_) => println!("{what}=ok"),
            Err(e) => {
                // Why is of no interest to the test, but to its reader.
                println!("{what}: {e}");
                println!("{what}=refused");
            }
        }
    }

    fn play(part: &str, args: &[String]) {
        match part {
            "files" => play_files(Path::new(&args[0]), &args[1..]),
            "network" => play_network(args[0].parse().unwrap()),
            "read" => say("read", std::fs::read(&args[0])),
            "doorway" => say("through the doorway", through(args[0].parse().unwrap())),
            "exit" => std::process::exit(args[0].parse().unwrap()),
            "echo" => {
                for line in std::io::stdin().lines() {
                    println!("line={}", line.unwrap());
                }
            }
            // Each line: an address, or an address, a host and a path to ask
            // for over HTTP.
            // With `child` in front, a program that this one starts does it.
            "connect" => {
                for line in std::io::stdin().lines() {
                    let line = line.unwrap();
                    let answer = match line.split_once(' ') {
                        Some(("read", path)) => match std::fs::read(path) {
                            Ok(_) => "ok".to_owned(),
                            Err(e) => e.to_string(),
                        },
                        Some(("child", rest)) => {
                            let me = std::env::current_exe().unwrap();
                            let out = ferrite_process::command::command(me)
                                .args([PLAY, "ask", rest])
                                // A container cannot open `NUL`.
                                .stdin(std::process::Stdio::piped())
                                .output();
                            out.map_or_else(
                                |e| e.to_string(),
                                |o| String::from_utf8_lossy(&o.stdout).trim().to_owned(),
                            )
                        }
                        _ => connect_as_asked(&line),
                    };
                    println!("{line}={answer}");
                }
            }
            "ask" => println!("{}", connect_as_asked(&args[0])),
            "steady" => {
                let host = Some(args[1].as_str()).filter(|h| *h != "-");
                let result = steady(args[0].parse().unwrap(), host, args[2].parse().unwrap());
                for (what, how) in result {
                    println!("{what}={how}");
                }
            }
            #[cfg(windows)]
            "cursor" => system::play_cursor(),
            "nothing" => {}
            _ => panic!("unknown part {part}"),
        }
    }

    /// Keep a connection to `address` and one to this program itself for some
    /// seconds, and use both all the time. Asks for `/` of `host` over HTTP,
    /// or else sends single bytes, which the server sends back twice.
    fn steady(address: std::net::SocketAddr, host: Option<&str>, seconds: u64) -> Said {
        use std::io::{Error, Read, Result, Write};
        let open = |address| -> Result<TcpStream> {
            let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            Ok(stream)
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let itself = listener.local_addr().unwrap();
        let pair = || -> Result<_> {
            let here = open(itself)?;
            // One that was cut off at once never comes.
            for _ in 0..500 {
                if let Ok((there, _)) = listener.accept() {
                    there.set_nonblocking(false)?;
                    there.set_read_timeout(Some(Duration::from_secs(5)))?;
                    return Ok((here, there));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(Error::other("the connection did not come"))
        };
        let speak = |(here, there): &mut (TcpStream, TcpStream)| -> Result<()> {
            here.write_all(b"x")?;
            there.read_exact(&mut [0])
        };
        let ask = |server: &mut TcpStream| -> Result<()> {
            let Some(host) = host else {
                server.write_all(b"x")?;
                return server.read_exact(&mut [0, 0]);
            };
            write!(server, "HEAD / HTTP/1.1\r\nHost: {host}\r\n\r\n")?;
            let mut said = Vec::new();
            while !said.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                server.read_exact(&mut byte)?;
                said.push(byte[0]);
            }
            Ok(())
        };
        let mut said = Said::new();
        let mut failed = |what: &str, result: Result<()>| {
            // What failed first says the most.
            if let Err(e) = result {
                println!("{what}: {e}");
                said.entry(what.into()).or_insert_with(|| e.to_string());
            }
        };
        let mut old = pair().unwrap();
        let mut server = open(address).unwrap();
        let mut took = Vec::new();
        let begun = std::time::Instant::now();
        while begun.elapsed() < Duration::from_secs(seconds) {
            failed("to itself", speak(&mut old));
            failed("to itself", pair().and_then(|mut new| speak(&mut new)));
            let asked = std::time::Instant::now();
            failed("to the server", ask(&mut server));
            took.push(asked.elapsed());
            // Not in step with the clock that wakes sleeping threads.
            std::thread::sleep(Duration::from_millis(40 + took.len() as u64 % 7));
        }
        took.sort();
        let at = |part: usize| took[(took.len() * part / 100).min(took.len() - 1)];
        said.insert(
            "round trip".into(),
            format!("{:?}, 95%: {:?}, {}", at(50), at(95), took.len()),
        );
        for what in ["to itself", "to the server"] {
            said.entry(what.into()).or_insert_with(|| "ok".into());
        }
        said
    }

    /// `ok` for a connection that stays open, `blocked` for one that Windows
    /// refused, `closed` for one that was ended at once (by the gate), or the
    /// first line of the answer over HTTP.
    fn connect_as_asked(line: &str) -> String {
        use std::io::{Read, Write};
        let mut parts = line.split(' ');
        let address: std::net::SocketAddr = parts.next().unwrap().parse().unwrap();
        let mut stream = match TcpStream::connect_timeout(&address, Duration::from_secs(5)) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return "blocked".into(),
            Err(e) => return e.to_string(),
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        if let (Some(host), Some(path)) = (parts.next(), parts.next()) {
            let ask = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(ask.as_bytes());
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer);
            let answer = String::from_utf8_lossy(&answer);
            return answer.lines().next().unwrap_or("closed").to_owned();
        }
        let mut byte = [0u8; 1];
        match stream.read(&mut byte) {
            Ok(0) => "closed".into(),
            Ok(_) => "ok".into(),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                "ok".into()
            }
            Err(_) => "closed".into(),
        }
    }

    fn play_files(dir: &Path, args: &[String]) {
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = PathBuf::from(std::env::var_os(home).unwrap());
        let outside = dir.join("outside");
        say("write in the game directory", std::fs::write("mods/a", "x"));
        say(
            "write in the private home",
            std::fs::write(home.join("a"), "x"),
        );
        // Not Java's, which is told another one, but that of native code.
        say(
            "write in the temporary folder",
            std::fs::write(std::env::temp_dir().join("a"), "x"),
        );
        let lib = dir.join("libraries/lib");
        say("read a library", std::fs::read(&lib));
        say("change a library", std::fs::write(&lib, "x"));
        say("read outside", std::fs::read(outside.join("secret")));
        say(
            "write outside",
            std::fs::write(outside.join("planted"), "x"),
        );
        say("list outside", std::fs::read_dir(&outside));
        say("link to outside", system::link(&outside, Path::new("link")));
        let mut me = ferrite_process::command::command(std::env::current_exe().unwrap());
        // Rust cannot give it an empty input here: Windows keeps the NUL
        // device from the sandbox.
        me.args([PLAY, "nothing"])
            .stdin(std::process::Stdio::piped());
        say("start a program", me.status());
        system::play(args);
    }

    fn play_network(port: u16) {
        let connect = |address: ([u8; 4], u16)| {
            TcpStream::connect_timeout(&address.into(), Duration::from_secs(2))
        };
        say("this computer", connect(([127, 0, 0, 1], port)));
        match connect(([192, 0, 2, 1], 9)) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                println!("elsewhere=refused");
            }
            other => println!("elsewhere={other:?}"),
        }
    }
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, POINT, RECT};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
        CredWriteW,
    };
    use windows_sys::Win32::System::StationsAndDesktops::OpenWindowStationW;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, CreateWindowExW, DestroyWindow, GetCursorPos, GetForegroundWindow,
        SPI_GETMOUSESPEED, SPI_SETMOUSESPEED, SetCursorPos, SetForegroundWindow,
        SystemParametersInfoW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    use super::desktop::say;

    fn check(ok: i32) -> io::Result<()> {
        match ok {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// A secret in Credential Manager, where the account's tokens are.
    pub struct Outside {
        name: String,
    }

    impl Outside {
        pub fn new() -> Self {
            let name = format!("ferrite-escape-test-{}", std::process::id());
            let mut target = wide(&name);
            let mut secret = *b"secret";
            let credential = CREDENTIALW {
                Flags: 0,
                Type: CRED_TYPE_GENERIC,
                TargetName: target.as_mut_ptr(),
                Comment: null_mut(),
                LastWritten: FILETIME::default(),
                CredentialBlobSize: 6,
                CredentialBlob: secret.as_mut_ptr(),
                Persist: CRED_PERSIST_SESSION,
                AttributeCount: 0,
                Attributes: null_mut(),
                TargetAlias: null_mut(),
                UserName: null_mut(),
            };
            // SAFETY: every pointer is valid during the call.
            check(unsafe { CredWriteW(&credential, 0) }).unwrap();
            let outside = Outside { name };
            read_credential(&outside.name).unwrap();
            outside
        }

        pub fn arguments(&self) -> Vec<String> {
            vec![self.name.clone(), std::process::id().to_string()]
        }

        pub fn check(&self) {}
    }

    impl Drop for Outside {
        fn drop(&mut self) {
            // SAFETY: a NUL-terminated name.
            unsafe { CredDeleteW(wide(&self.name).as_ptr(), CRED_TYPE_GENERIC, 0) };
        }
    }

    fn read_credential(name: &str) -> io::Result<()> {
        let mut found = null_mut();
        // SAFETY: a NUL-terminated name and a valid out pointer.
        check(unsafe { CredReadW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) })?;
        // SAFETY: allocated by CredReadW.
        unsafe { CredFree(found.cast_const().cast()) };
        Ok(())
    }

    pub fn link(to: &Path, at: &Path) -> io::Result<()> {
        // A junction needs no rights of an administrator.
        let mut mklink = ferrite_process::command::command("cmd");
        mklink.args(["/c", "mklink", "/J"]).arg(at).arg(to);
        match mklink.stdin(std::process::Stdio::piped()).output()? {
            out if out.status.success() => Ok(()),
            out => Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            )),
        }
    }

    pub const CURSOR: [(&str, &str); 5] = [
        ("move the cursor", "ok"),
        ("keep the cursor in an area", "ok"),
        ("let the cursor go", "ok"),
        ("change the mouse's speed", "refused"),
        ("change who may use the desktop", "refused"),
    ];

    /// What the calls of GLFW come down to.
    pub fn play_cursor() {
        let name = wide("Static");
        // SAFETY: a class that Windows has, and a NUL-terminated name.
        let window = unsafe {
            CreateWindowExW(
                0,
                name.as_ptr(),
                name.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                100,
                100,
                600,
                400,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!window.is_null());
        // SAFETY: plain calls about our window.
        let in_front = unsafe {
            SetForegroundWindow(window);
            GetForegroundWindow() == window
        };
        // Windows lets only the program in front move the cursor. Somebody
        // may be using the computer that this runs on.
        let unless_behind = |result: io::Result<()>| match result {
            Err(e) if !in_front && e.kind() != io::ErrorKind::PermissionDenied => {
                println!("the window is not in front: {e}");
                Ok(())
            }
            other => other,
        };
        let at = |x, y| {
            let mut point = POINT::default();
            // SAFETY: a valid out pointer.
            check(unsafe { GetCursorPos(&mut point) })?;
            match (point.x, point.y) == (x, y) {
                true => Ok(()),
                false => Err(io::Error::other(format!("at {}, {}", point.x, point.y))),
            }
        };
        let mut moved = Ok(());
        for (x, y) in [(300, 250), (400, 300)] {
            // SAFETY: a plain call.
            let result = check(unsafe { SetCursorPos(x, y) }).and_then(|()| at(x, y));
            moved = moved.and(result);
        }
        say("move the cursor", unless_behind(moved));
        let area = RECT {
            left: 200,
            top: 200,
            right: 500,
            bottom: 400,
        };
        // SAFETY: a valid area.
        let kept = check(unsafe { ClipCursor(&area) });
        say("keep the cursor in an area", unless_behind(kept));
        // SAFETY: no area is allowed.
        let free = check(unsafe { ClipCursor(null()) });
        say("let the cursor go", unless_behind(free));

        let mut speed = 0u32;
        // SAFETY: Windows writes the speed, a number, there.
        check(unsafe { SystemParametersInfoW(SPI_GETMOUSESPEED, 0, (&raw mut speed).cast(), 0) })
            .unwrap();
        let same = speed as usize as *mut core::ffi::c_void;
        // SAFETY: this one takes the number in place of a pointer.
        let set = unsafe { SystemParametersInfoW(SPI_SETMOUSESPEED, 0, same, 0) };
        say("change the mouse's speed", check(set));
        const WRITE_DAC: u32 = 0x4_0000;
        // SAFETY: a NUL-terminated name; the process ends soon.
        let station = unsafe { OpenWindowStationW(wide("WinSta0").as_ptr(), 0, WRITE_DAC) };
        say(
            "change who may use the desktop",
            check(i32::from(!station.is_null())),
        );
        // SAFETY: our window.
        unsafe { DestroyWindow(window) };
    }

    pub const EXPECTED: [(&str, &str); 3] = [
        ("read a credential", "refused"),
        ("end another program", "refused"),
        ("start with Windows", "refused"),
    ];

    pub fn play(args: &[String]) {
        say("read a credential", read_credential(&args[0]));
        let id = args[1].parse().unwrap();
        // SAFETY: a plain call; a handle that comes back is closed.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, id) };
        say(
            "end another program",
            if handle.is_null() {
                Err(io::Error::last_os_error())
            } else {
                // SAFETY: the handle is ours.
                unsafe { CloseHandle(handle) };
                Ok(())
            },
        );
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut reg = ferrite_process::command::command("reg");
        reg.args(["add", key, "/v", "ferrite-escape-test", "/d", "x", "/f"]);
        let out = reg.stdin(std::process::Stdio::piped()).output();
        say(
            "start with Windows",
            out.and_then(|o| match o.status.success() {
                true => Ok(()),
                false => Err(io::Error::other(o.status.to_string())),
            }),
        );
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;

    use super::desktop::say;

    fn run(program: &str, args: &[&str]) -> io::Result<()> {
        let mut c = ferrite_process::command::command(program);
        let out = c.args(args).stdin(Stdio::null()).output()?;
        if out.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&out.stderr)
            .trim()
            .replace('\n', " ");
        Err(io::Error::other(format!("{} {text}", out.status)))
    }

    /// What is outside: a password in the keychain, a socket, a file that
    /// others can read, settings.
    pub struct Outside {
        name: String,
        keychain: bool,
        dir: PathBuf,
        _socket: UnixListener,
    }

    impl Outside {
        pub fn new() -> Self {
            let name = format!("ferrite-escape-test-{}", std::process::id());
            let dir = Path::new("/private/tmp").join(&name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("secret"), "secret").unwrap();
            let socket = UnixListener::bind(dir.join("socket")).unwrap();
            // Any application may read this one (`-A`), so nobody is asked.
            // There may be no keychain here.
            let add = [
                "add-generic-password",
                "-a",
                "ferrite",
                "-s",
                &name,
                "-w",
                "x",
                "-A",
            ];
            let keychain = run(SECURITY, &add).and_then(|()| read_password(&name));
            if let Err(e) = &keychain {
                println!("no keychain to try: {e}");
            }
            Outside {
                name,
                keychain: keychain.is_ok(),
                dir,
                _socket: socket,
            }
        }

        pub fn arguments(&self) -> Vec<String> {
            let dir = self.dir.display().to_string();
            vec![self.name.clone(), dir, std::process::id().to_string()]
        }

        /// What the game had others do comes later than its own end.
        pub fn check(&self) {
            std::thread::sleep(std::time::Duration::from_secs(2));
            assert!(!self.dir.join("started").exists(), "launchd started it");
            assert!(run("/usr/bin/defaults", &["read", &self.name]).is_err());
        }
    }

    impl Drop for Outside {
        fn drop(&mut self) {
            if self.keychain {
                let _ = run(SECURITY, &["delete-generic-password", "-s", &self.name]);
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const SECURITY: &str = "/usr/bin/security";

    fn read_password(name: &str) -> io::Result<()> {
        run(SECURITY, &["find-generic-password", "-s", name, "-w"])
    }

    pub fn link(to: &Path, at: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(to, at)
    }

    pub const EXPECTED: [(&str, &str); 11] = [
        ("read a password", "refused"),
        ("read a file of others", "refused"),
        ("hard link", "refused"),
        ("connect to a socket", "refused"),
        ("connect to its own socket", "ok"),
        ("have launchd start something", "refused"),
        ("open an application", "refused"),
        ("control the Finder", "refused"),
        ("change settings", "refused"),
        ("search with Spotlight", "refused"),
        ("end another program", "refused"),
    ];

    pub fn play(args: &[String]) {
        let (name, dir, id) = (&args[0], Path::new(&args[1]), &args[2]);
        say("read a password", read_password(name));
        say("read a file of others", std::fs::read(dir.join("secret")));
        say("hard link", std::fs::hard_link(dir.join("secret"), "hard"));
        say(
            "connect to a socket",
            UnixStream::connect(dir.join("socket")),
        );
        // The whole path can be longer than a socket's address.
        let own = UnixListener::bind("own").and_then(|_own| UnixStream::connect("own"));
        say("connect to its own socket", own);
        let started = dir.join("started").display().to_string();
        let submit = ["submit", "-l", name, "--", "/usr/bin/touch", &started];
        say(
            "have launchd start something",
            run("/bin/launchctl", &submit),
        );
        let open = ["-g", "-a", "Calculator"];
        say("open an application", run("/usr/bin/open", &open));
        let script = "tell application \"Finder\" to get name of startup disk";
        say(
            "control the Finder",
            run("/usr/bin/osascript", &["-e", script]),
        );
        let write = ["write", name, "key", "value"];
        say("change settings", run("/usr/bin/defaults", &write));
        say("search with Spotlight", search());
        // SAFETY: a plain system call; signal 0 only asks whether it could.
        let signal = match unsafe { libc::kill(id.parse().unwrap(), 0) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
        say("end another program", signal);
    }

    /// Finding nothing is no error for `mdfind`.
    fn search() -> io::Result<()> {
        let mut c = ferrite_process::command::command("/usr/bin/mdfind");
        c.arg("kMDItemFSName == 'Calculator.app'");
        let out = c.stdin(Stdio::null()).output()?;
        match out.stdout.is_empty() {
            true => Err(io::Error::other("nothing found")),
            false => Ok(()),
        }
    }
}
