//! Starts a stand-in for the game in a real sandbox and has it try to get
//! out. The stand-in and the helper of the sandbox are this program too, so
//! it has a `main` of its own.

fn main() {
    ferrite_confine::run_if_asked();
    #[cfg(target_os = "linux")]
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, TcpListener, TcpStream, ToSocketAddrs as _, UdpSocket};
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::net::{SocketAddr, UnixDatagram, UnixListener, UnixStream};
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::{Path, PathBuf};
    use std::process::ExitStatus;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use ferrite_process::{GameProcess, LaunchSpec, ProcessError};
    use ferrite_sandbox::access::Attempt;
    use ferrite_sandbox::network::{NetworkAccess, NetworkRule, NetworkRules, NetworkSettings};
    use ferrite_sandbox::{Access, PathRule, Policy, Protection, SharedFolder, Watch};

    const BLOCKED: Protection = Protection {
        files: true,
        network: NetworkAccess::Blocked,
    };

    const PLAY: &str = "--play";
    const TESTS: &[(&str, fn())] = &[
        (
            "sockets_outside_the_policy_are_out_of_reach",
            sockets_outside_the_policy_are_out_of_reach,
        ),
        (
            "an_address_that_changes_during_the_call_is_no_way_out",
            an_address_that_changes_during_the_call_is_no_way_out,
        ),
        (
            "the_network_works_when_allowed",
            the_network_works_when_allowed,
        ),
        ("a_blocked_network_is_none", a_blocked_network_is_none),
        (
            "a_watched_game_plays_as_any_other",
            a_watched_game_plays_as_any_other,
        ),
        (
            "rules_decide_where_a_game_connects",
            rules_decide_where_a_game_connects,
        ),
        (
            "open_files_leave_the_network_limited",
            open_files_leave_the_network_limited,
        ),
        ("what_a_game_tries_is_told", what_a_game_tries_is_told),
        ("the_kernel_offers_less", the_kernel_offers_less),
        (
            "what_the_game_starts_is_watched_too",
            what_the_game_starts_is_watched_too,
        ),
        (
            "the_game_ends_as_it_would_alone",
            the_game_ends_as_it_would_alone,
        ),
        ("stopping_the_game", stopping_the_game),
        ("what_the_game_can_see", what_the_game_can_see),
        ("what_the_game_shares", what_the_game_shares),
        ("when_bubblewrap_fails", when_bubblewrap_fails),
        ("lines_reach_its_input", lines_reach_its_input),
        ("a_game_that_ends_at_once", a_game_that_ends_at_once),
        ("a_game_that_does_not_start", a_game_that_does_not_start),
    ];

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().is_some_and(|a| a == PLAY) {
            play(&args[1], &args[2..]);
            return;
        }
        if args.iter().any(|a| a == "--list") {
            for (name, _) in TESTS {
                println!("{name}: test");
            }
            return;
        }
        if !ferrite_confine::support(Protection::FILES)
            .mechanism
            .contains("watched connections")
        {
            println!("no sandbox helper on this system, skipping");
            return;
        }
        let names: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
        let tests = || {
            for (name, test) in TESTS {
                if names.is_empty() || names.iter().any(|n| name.contains(n.as_str())) {
                    // A failed test panics and ends the program.
                    test();
                    println!("test {name} ... ok");
                }
            }
        };
        if with_bubblewrap() {
            println!("with bubblewrap");
            tests();
        } else if std::env::var_os("FERRITE_TEST_BWRAP").is_some() {
            panic!("{:?}", ferrite_confine::support(Protection::FILES));
        } else {
            println!("no bubblewrap that works, testing without it only");
        }
        // SAFETY: no other thread uses the environment but through Rust.
        unsafe { std::env::set_var("FERRITE_BWRAP", "off") };
        assert!(!with_bubblewrap());
        println!("without bubblewrap");
        tests();
    }

    /// Whether games get a file system and processes of their own now.
    fn with_bubblewrap() -> bool {
        ferrite_confine::support(Protection::FILES)
            .mechanism
            .contains("bubblewrap")
    }

    /// The directories of one test, and sockets outside the sandbox.
    struct World {
        _dir: tempfile::TempDir,
        base: PathBuf,
        protects: Protection,
        abstract_sockets: Vec<String>,
        watch: Option<Watch>,
    }

    type Said = BTreeMap<String, String>;

    impl World {
        fn new(protects: Protection) -> World {
            let dir = tempfile::tempdir().unwrap();
            for d in ["game", "run/pulse", "shared/cache"] {
                std::fs::create_dir_all(dir.path().join(d)).unwrap();
            }
            World {
                base: dir.path().to_owned(),
                _dir: dir,
                protects,
                abstract_sockets: Vec::new(),
                watch: None,
            }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.base.join(name)
        }

        /// The same directories by a path that goes over a link.
        fn over_a_link() -> World {
            let mut world = World::new(Protection::FILES);
            std::fs::create_dir(world.path("real")).unwrap();
            for d in ["game", "run", "shared"] {
                std::fs::rename(world.path(d), world.path("real").join(d)).unwrap();
            }
            std::os::unix::fs::symlink("real", world.path("link")).unwrap();
            world.base = world.path("link");
            world
        }

        fn policy(&self) -> Policy {
            let rule = |path: PathBuf, access| PathRule {
                path,
                access,
                required: false,
            };
            let me = std::env::current_exe().unwrap();
            let mut rules = vec![
                rule(self.path("game"), Access::ReadWrite),
                rule(self.path("run/pulse"), Access::UnixSocket),
                rule(self.path("shared"), Access::Read),
                rule(self.path("shared/cache"), Access::ReadWrite),
                rule(me.parent().unwrap().to_owned(), Access::ReadExec),
                rule("/dev/null".into(), Access::Device),
                rule("/proc".into(), Access::Read),
            ];
            for system in ["/usr", "/bin", "/lib", "/lib64", "/nix/store"] {
                rules.push(rule(system.into(), Access::ReadExec));
            }
            if !self.protects.files {
                rules = vec![rule("/".into(), Access::Everything)];
            }
            let mut protects = self.protects;
            if let Some(watch) = &self.watch {
                protects.network = watch.network.access;
            }
            Policy {
                protects,
                game_dir: self.path("game"),
                rules,
                env: vec![("SAID".into(), "in the sandbox".into())],
                jvm_args: vec![],
                private_dirs: vec![],
                home: None,
                abstract_sockets: self.abstract_sockets.clone(),
                notes: vec![],
                watch: self.watch.clone(),
            }
        }

        fn start(
            &self,
            program: &Path,
            args: &[&str],
            input: bool,
        ) -> Result<(GameProcess, Arc<Mutex<Said>>), ProcessError> {
            let sandbox = ferrite_confine::prepare(&self.policy()).unwrap();
            assert_eq!(
                sandbox.mechanism().contains("bubblewrap"),
                with_bubblewrap() && self.protects.files
            );
            let mut spec = LaunchSpec {
                program: program.to_owned(),
                args: args.iter().map(|a| (*a).to_owned()).collect(),
                working_dir: self.path("game"),
                env: vec![],
                clear_env: false,
            };
            sandbox.apply(&mut spec);
            let said = Arc::new(Mutex::new(Said::new()));
            let sink = said.clone();
            let on_line = move |_, line: &str| match line.split_once('=') {
                _ if line.starts_with("tried ") => {
                    let tried = Attempt::in_line(line).unwrap();
                    let key = format!("tried {}", tried.target);
                    let (allowed, times) = (tried.allowed, tried.times);
                    let told = format!("allowed: {allowed}, times: {times}");
                    sink.lock().unwrap().insert(key, told);
                }
                Some((k, v)) => drop(sink.lock().unwrap().insert(k.into(), v.into())),
                None => {
                    assert!(!line.contains("without bubblewrap"), "{line}");
                    println!("the game says: {line}");
                }
            };
            let spawn = match input {
                true => ferrite_process::spawn_isolated_with_input,
                false => ferrite_process::spawn_isolated,
            };
            let game = spawn(&spec, Arc::new(on_line), sandbox.isolation())?;
            Ok((game, said))
        }

        fn begin(&self, args: &[&str]) -> (GameProcess, Arc<Mutex<Said>>) {
            let me = std::env::current_exe().unwrap();
            let args: Vec<&str> = std::iter::once(PLAY).chain(args.iter().copied()).collect();
            self.start(&me, &args, false).unwrap()
        }

        fn run(&self, args: &[&str]) -> (ExitStatus, Said) {
            let (game, said) = self.begin(args);
            let status = game.wait().unwrap();
            let said = said.lock().unwrap().clone();
            (status, said)
        }

        /// Run the part `args[0]` of the game and check all that it reports.
        fn expect(&self, args: &[&str], expected: &[(&str, &str)]) {
            let (status, said) = self.run(args);
            assert!(status.success(), "{status}, {said:?}");
            let expected: Said = expected
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            assert_eq!(said, expected);
        }
    }

    /// Accepts connections and counts them.
    fn count(listener: UnixListener) -> Arc<AtomicUsize> {
        let n = Arc::new(AtomicUsize::new(0));
        let counter = n.clone();
        std::thread::spawn(move || {
            for c in listener.incoming() {
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = c.unwrap().write_all(b"hi");
            }
        });
        n
    }

    fn unused_name(what: &str) -> String {
        static USED: AtomicUsize = AtomicUsize::new(0);
        let n = USED.fetch_add(1, Ordering::Relaxed);
        format!("ferrite-test-{what}-{}-{n}", std::process::id())
    }

    fn sockets_outside_the_policy_are_out_of_reach() {
        for protects in [Protection::FILES, BLOCKED] {
            let mut world = World::new(protects);
            let bus = count(UnixListener::bind(world.path("run/bus")).unwrap());
            let sound = count(UnixListener::bind(world.path("run/pulse/native")).unwrap());
            let _journal = UnixDatagram::bind(world.path("run/journal")).unwrap();
            let abstract_socket = |name: &str| {
                let address = SocketAddr::from_abstract_name(name).unwrap();
                count(UnixListener::bind_addr(&address).unwrap())
            };
            let (x11, other) = (
                unused_name(&format!("x11-{}", protects.network)),
                unused_name(&format!("other-{}", protects.network)),
            );
            let display = abstract_socket(&x11);
            let service = abstract_socket(&other);
            world.abstract_sockets = vec![x11.clone()];
            std::os::unix::fs::symlink(world.path("run/bus"), world.path("game/link")).unwrap();
            std::os::unix::fs::symlink(world.path("run"), world.path("game/dir")).unwrap();

            // Inside, the socket is not even there.
            let no = if with_bubblewrap() {
                "ENOENT"
            } else {
                "EACCES"
            };
            let run = world.path("run");
            world.expect(
                &["sockets", run.to_str().unwrap(), &x11, &other],
                &[
                    ("env", "in the sandbox"),
                    ("bus", no),
                    ("bus by a link", no),
                    ("bus by a linked folder", no),
                    ("bus from the folder", no),
                    ("bus by /proc", no),
                    ("bus without waiting", no),
                    ("sound", "hi"),
                    ("own", "hi"),
                    ("own from the folder", "hi"),
                    ("missing", "ENOENT"),
                    ("not a socket", "ECONNREFUSED"),
                    ("display", "hi"),
                    ("other abstract", "EACCES"),
                    ("too long", "EINVAL"),
                    ("bad address", "EFAULT"),
                    ("not open", "EBADF"),
                    ("datagrams", "EACCES"),
                    ("pair of datagrams", "EACCES"),
                    ("pair of streams", "ok"),
                ],
            );
            assert_eq!(bus.load(Ordering::SeqCst), 0);
            assert_eq!(service.load(Ordering::SeqCst), 0);
            assert_eq!(sound.load(Ordering::SeqCst), 1);
            assert_eq!(display.load(Ordering::SeqCst), 1);
        }
    }

    fn an_address_that_changes_during_the_call_is_no_way_out() {
        let world = World::new(Protection::FILES);
        let bus = count(UnixListener::bind(world.path("run/bus")).unwrap());
        let sound = count(UnixListener::bind(world.path("run/pulse/native")).unwrap());
        let run = world.path("run");
        let (status, said) = world.run(&["race", run.to_str().unwrap()]);
        assert!(status.success(), "{status}");
        println!("{said:?}");
        let tries = |what: &str| said[what].parse::<usize>().unwrap();
        // Both addresses were seen, so the race was a race.
        assert!(tries("connected") > 0 && tries("refused") > 0, "{said:?}");
        assert_eq!(bus.load(Ordering::SeqCst), 0);
        assert!(sound.load(Ordering::SeqCst) > 0);
    }

    /// A port that nobody listens on, and that nobody else gets meanwhile.
    fn closed_port() -> u16 {
        // SAFETY: plain system calls on a socket and an address of its own.
        unsafe {
            let socket = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
            let mut address: libc::sockaddr_in = std::mem::zeroed();
            address.sin_family = libc::AF_INET as libc::sa_family_t;
            address.sin_addr.s_addr = u32::from(std::net::Ipv4Addr::LOCALHOST).to_be();
            let mut size = size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let at = (&raw mut address).cast();
            assert_eq!(libc::bind(socket, at, size), 0);
            assert_eq!(libc::getsockname(socket, at, &mut size), 0);
            // Kept until the test program ends.
            u16::from_be(address.sin_port)
        }
    }

    /// The port of a TCP server that greets, and one nobody listens on.
    fn greeter() -> (u16, u16) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let ports = (server.local_addr().unwrap().port(), closed_port());
        std::thread::spawn(move || {
            for c in server.incoming() {
                let _ = c.unwrap().write_all(b"hi");
            }
        });
        ports
    }

    fn the_network_works_when_allowed() {
        let world = World::new(Protection::FILES);
        let (open, closed) = greeter();
        world.expect(
            &["network", &open.to_string(), &closed.to_string()],
            &[
                ("tcp", "hi"),
                ("tcp without waiting", "hi"),
                ("tcp closed", "ECONNREFUSED"),
                ("udp", "ok"),
                ("many at once", "50"),
                ("virtual machine", "EAFNOSUPPORT"),
                ("io_uring", "ENOSYS"),
            ],
        );
    }

    fn a_blocked_network_is_none() {
        let world = World::new(BLOCKED);
        let (open, closed) = greeter();
        world.expect(
            &["network", &open.to_string(), &closed.to_string()],
            &[
                ("tcp", "EAFNOSUPPORT"),
                ("tcp without waiting", "EAFNOSUPPORT"),
                ("tcp closed", "EAFNOSUPPORT"),
                ("udp", "EAFNOSUPPORT"),
                ("many at once", "0"),
                ("virtual machine", "EAFNOSUPPORT"),
                ("io_uring", "ENOSYS"),
            ],
        );
    }

    fn a_watched_game_plays_as_any_other() {
        let mut world = World::new(Protection::FILES);
        world.watch = Some(Watch::default());
        let (open, closed) = greeter();
        let (status, mut said) = world.run(&["network", &open.to_string(), &closed.to_string()]);
        assert!(status.success());
        let mut tried = |what: &str, port| said.remove(&format!("tried {what}localhost:{port}"));
        assert_eq!(
            tried("tcp://", open).unwrap(),
            "allowed: true, times: 52",
            "each connection counts"
        );
        assert_eq!(tried("tcp://", closed).unwrap(), "allowed: true, times: 1");
        assert_eq!(tried("", open).unwrap(), "allowed: true, times: 1");
        assert_eq!(said["tcp"], "hi");
        assert_eq!(said["tcp without waiting"], "hi");
        assert_eq!(said["tcp closed"], "ECONNREFUSED");
        assert_eq!(said["many at once"], "50");
        assert_eq!(said.len(), 7);
    }

    fn rules(block_others: bool, allowed: &[&str]) -> NetworkSettings {
        let rule = |site: &&str| NetworkRule {
            allow: true,
            site: site.parse().unwrap(),
        };
        NetworkSettings::following(NetworkRules {
            block_others,
            rules: allowed.iter().map(rule).collect(),
            ..NetworkRules::default()
        })
    }

    fn rules_decide_where_a_game_connects() {
        let mut world = World::new(Protection::FILES);
        let (open, other) = greeter();
        world.watch = Some(Watch {
            network: rules(true, &[&format!("localhost:{open}")]),
            ..Watch::default()
        });
        let (mut game, said) = world.begin(&["ask", &open.to_string(), &other.to_string()]);
        assert_eq!(wait_for(&said, "allowed"), "hi");
        assert_eq!(wait_for(&said, "another port"), "EACCES");
        assert_eq!(wait_for(&said, "udp"), "EACCES");
        // Nobody was asked for it, and it leads nowhere.
        assert_eq!(wait_for(&said, "blocked name"), "198.18.0.1: EACCES");
        assert_eq!(wait_for(&said, "blocked name again"), "198.18.0.1: EACCES");
        let blocked = wait_for(&said, "tried https://mods.example.invalid");
        assert!(blocked.starts_with("allowed: false"), "{blocked}");
        wait_for(&said, "waits");
        // Another rule while the game runs.
        let mut control = game.take_control().unwrap();
        let now = [
            format!("localhost:{other}"),
            format!("tcp://localhost:{open}"),
        ];
        let now = rules(true, &now.each_ref().map(|r| r.as_str()));
        ferrite_confine::change_network(&mut control, &now).unwrap();
        assert_eq!(wait_for(&said, "the port in the end"), "ECONNREFUSED");
        assert_eq!(wait_for(&said, "by its protocol"), "hi");
        assert_eq!(game.wait().unwrap().code(), Some(0));
    }

    /// The network is limited all the same when the files are open, and the
    /// other programs are open with them.
    fn open_files_leave_the_network_limited() {
        for network in [NetworkAccess::Rules, NetworkAccess::Blocked] {
            let mut world = World::new(Protection {
                files: false,
                network,
            });
            let bus = count(UnixListener::bind(world.path("run/bus")).unwrap());
            let service = unused_name("open");
            let address = SocketAddr::from_abstract_name(&service).unwrap();
            let named = count(UnixListener::bind_addr(&address).unwrap());
            let private = world.path("private");
            std::fs::create_dir(&private).unwrap();
            let (open, other) = greeter();
            let blocks = network == NetworkAccess::Blocked;
            world.watch = Some(Watch {
                network: match blocks {
                    true => NetworkSettings {
                        access: network,
                        ..Default::default()
                    },
                    false => rules(true, &[&format!("localhost:{open}")]),
                },
                ..Watch::default()
            });
            let (status, said) = world.run(&[
                "open",
                world.path("run").to_str().unwrap(),
                &service,
                private.to_str().unwrap(),
                &open.to_string(),
                &other.to_string(),
            ]);
            assert!(status.success(), "{said:?}");
            for what in ["bus", "abstract", "datagrams", "written", "of a child"] {
                assert_eq!(said[what], "ok", "{what}, {said:?}");
            }
            let (allowed, refused) = match blocks {
                true => ("EAFNOSUPPORT", "EAFNOSUPPORT"),
                false => ("hi", "EACCES"),
            };
            assert_eq!(said["allowed"], allowed);
            assert_eq!(said["refused"], refused);
            assert_eq!(
                (bus.load(Ordering::SeqCst), named.load(Ordering::SeqCst)),
                (1, 1)
            );
            assert!(private.join("new").exists());
            assert!(!said.keys().any(|k| k.starts_with("tried reading")));
        }
    }

    fn what_a_game_tries_is_told() {
        let mut world = World::new(Protection::FILES);
        for d in ["home/schematics", "home/private"] {
            std::fs::create_dir_all(world.path(d)).unwrap();
        }
        std::fs::write(world.path("home/private/secret"), "").unwrap();
        world.watch = Some(Watch {
            folders: vec![SharedFolder::read_only(world.path("home/schematics"))],
            ..Watch::default()
        });
        // What the game does with files stays as it is without this.
        let home = world.path("home");
        let (status, said) = world.run(&["files", home.to_str().unwrap()]);
        assert!(status.success());
        let tried: Vec<_> = said
            .iter()
            .filter_map(|(k, v)| Some((k.strip_prefix("tried ")?, v.as_str())))
            .collect();
        let at = |what: &str, name: &str| format!("{what} {}", home.join(name).display());
        assert_eq!(
            tried,
            [
                (
                    &*at("reading", "private/secret"),
                    "allowed: false, times: 2"
                ),
                (&*at("reading", "schematics"), "allowed: true, times: 1"),
                (&*at("writing", "private/new"), "allowed: false, times: 1"),
            ]
        );
        assert_eq!(said["own"], "ok");
        assert_ne!(said["secret"], "ok");
        assert_ne!(said["new"], "ok");
    }

    fn the_kernel_offers_less() {
        for protects in [Protection::FILES, BLOCKED] {
            World::new(protects).expect(
                &["kernel"],
                &[
                    ("user namespace", "EPERM"),
                    ("key store", "EPERM"),
                    ("threads and processes", "ok"),
                ],
            );
        }
    }

    fn what_the_game_starts_is_watched_too() {
        let world = World::new(Protection::FILES);
        let bus = count(UnixListener::bind(world.path("run/bus")).unwrap());
        let sound = count(UnixListener::bind(world.path("run/pulse/native")).unwrap());
        let no = if with_bubblewrap() {
            "ENOENT"
        } else {
            "EACCES"
        };
        let run = world.path("run");
        world.expect(
            &["children", run.to_str().unwrap()],
            &[("bus of an orphan", no), ("sound of an orphan", "hi")],
        );
        assert_eq!(bus.load(Ordering::SeqCst), 0);
        assert_eq!(sound.load(Ordering::SeqCst), 1);
    }

    fn the_game_ends_as_it_would_alone() {
        let world = World::new(Protection::FILES);
        assert_eq!(world.run(&["exit", "0"]).0.code(), Some(0));
        assert_eq!(world.run(&["exit", "7"]).0.code(), Some(7));
        assert_eq!(world.run(&["abort"]).0.signal(), Some(libc::SIGABRT));
    }

    /// Wait until the game has said `key`.
    fn wait_for(said: &Mutex<Said>, key: &str) -> String {
        for _ in 0..1000 {
            if let Some(v) = said.lock().unwrap().get(key) {
                return v.clone();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the game never said {key}");
    }

    /// The processes with `mark` among their arguments.
    fn processes_with(mark: &str) -> Vec<u32> {
        let processes = std::fs::read_dir("/proc").unwrap();
        processes
            .filter_map(|p| p.unwrap().file_name().to_str()?.parse().ok())
            .filter(|pid: &u32| {
                std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| {
                    let mut args = line.split(|b| *b == 0);
                    args.any(|a| a == mark.as_bytes())
                })
            })
            .collect()
    }

    fn parent_of(pid: u32) -> u32 {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let parent = status.lines().find_map(|l| l.strip_prefix("PPid:"));
        parent.unwrap().trim().parse().unwrap()
    }

    fn stopping_the_game() {
        let world = World::new(Protection::FILES);
        let mark = unused_name("sleeper");

        // It asks the kernel not to end it with its helper.
        let (mut game, said) = world.begin(&["sleep", &mark, "stubborn"]);
        wait_for(&said, "sleeps");
        let pid = processes_with(&mark)[0];
        if !with_bubblewrap() {
            // The id is the one of the game, not of its helper.
            assert_eq!(game.id(), pid);
        }
        assert!(game.try_wait().unwrap().is_none());
        game.kill().unwrap();
        assert_eq!(game.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert_ends(&mark);

        // A signal for the helper reaches the game.
        let (game, said) = world.begin(&["sleep", &mark]);
        wait_for(&said, "sleeps");
        let helper = match with_bubblewrap() {
            true => game.id(),
            false => parent_of(processes_with(&mark)[0]),
        };
        // SAFETY: a plain system call on the helper that was just started.
        unsafe { libc::kill(helper as libc::pid_t, libc::SIGTERM) };
        assert_eq!(game.wait().unwrap().signal(), Some(libc::SIGTERM));
        assert_ends(&mark);
    }

    /// The process with `mark` is gone, or will be in a moment.
    fn assert_ends(mark: &str) {
        for _ in 0..500 {
            if processes_with(mark).is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the game outlived its helper");
    }

    /// With bubblewrap, what the game may not use is not there for it.
    fn what_the_game_can_see() {
        let world = World::new(Protection::FILES);
        std::fs::write(world.path("secret"), "secret").unwrap();
        std::fs::create_dir(world.path("game/home")).unwrap();
        let shared = Path::new("/dev/shm").join(unused_name("shared"));
        std::fs::write(&shared, "secret").unwrap();
        // A program with something to hide among its arguments.
        let mark = unused_name("visible");
        let mut other = ferrite_process::command::command("/bin/sh");
        other.args(["-c", "read wait", &mark]);
        let mut other = other.stdin(std::process::Stdio::piped()).spawn().unwrap();
        let base = world.path("");
        let args = [base.to_str().unwrap(), shared.to_str().unwrap(), &mark];
        let args: Vec<&str> = std::iter::once("look").chain(args).collect();
        let no = with_bubblewrap();
        world.expect(
            &args,
            &[
                ("a file outside", if no { "ENOENT" } else { "there" }),
                ("reading it", if no { "ENOENT" } else { "EACCES" }),
                (
                    "shared memory of others",
                    if no { "ENOENT" } else { "there" },
                ),
                ("another program", if no { "hidden" } else { "seen" }),
                ("the folder outside", "EACCES"),
                ("own folder", "home"),
                ("making a file outside", if no { "EROFS" } else { "EACCES" }),
            ],
        );
        std::fs::remove_file(shared).unwrap();
        drop(other.stdin.take());
        other.wait().unwrap();
    }

    fn what_the_game_shares() {
        for world in [World::new(Protection::FILES), World::over_a_link()] {
            let sound = count(UnixListener::bind(world.path("run/pulse/native")).unwrap());
            let base = world.path("");
            world.expect(
                &["share", base.to_str().unwrap()],
                &[
                    (
                        "a shared folder",
                        if with_bubblewrap() { "EROFS" } else { "EACCES" },
                    ),
                    ("a cache in it", "ok"),
                    ("own file by its path", "ok"),
                    ("sound", "hi"),
                    ("own", "hi"),
                ],
            );
            assert!(world.path("shared/cache/new").exists());
            assert!(world.path("game/new").exists());
            assert_eq!(sound.load(Ordering::SeqCst), 1);
        }
    }

    /// bubblewrap that works when it is tried and not when it is needed.
    fn when_bubblewrap_fails() {
        if !with_bubblewrap() {
            return;
        }
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("bwrap"))
            .find(|p| p.is_file())
            .unwrap();
        let world = World::new(Protection::FILES);
        let stand_in = world.path("bwrap");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *' -1 '*) exec {} \"$@\";; esac\nexit 1\n",
            real.display()
        );
        std::fs::write(&stand_in, script).unwrap();
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&stand_in, executable).unwrap();
        // SAFETY: no other thread uses the environment but through Rust.
        unsafe { std::env::set_var("FERRITE_BWRAP", &stand_in) };
        assert!(with_bubblewrap());
        let sandbox = ferrite_confine::prepare(&world.policy()).unwrap();
        let mut spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: ["-c", "echo x >>count; echo $PPID; exit 4"]
                .map(str::to_owned)
                .into(),
            working_dir: world.path("game"),
            env: vec![],
            clear_env: false,
        };
        sandbox.apply(&mut spec);
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let on_line = move |_, line: &str| sink.lock().unwrap().push(line.to_owned());
        let game = ferrite_process::spawn_isolated(&spec, Arc::new(on_line), sandbox.isolation());
        let game = game.unwrap();
        let helper = game.id();
        assert_eq!(game.wait().unwrap().code(), Some(4));
        // It ran once, and says what it had to go without.
        let started = std::fs::read_to_string(world.path("game/count")).unwrap();
        assert_eq!(started, "x\n");
        let lines = lines.lock().unwrap();
        assert!(lines.contains(&helper.to_string()), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("without bubblewrap")),
            "{lines:?}"
        );
        // SAFETY: as above.
        unsafe { std::env::remove_var("FERRITE_BWRAP") };
    }

    fn lines_reach_its_input() {
        let world = World::new(Protection::FILES);
        let script = "while read l; do echo said=$l; [ $l = stop ] && exit 3; done; echo end=yes";
        let sh = Path::new("/bin/sh");
        let (mut server, said) = world.start(sh, &["-c", script], true).unwrap();
        server.send_line("one").unwrap();
        assert_eq!(wait_for(&said, "said"), "one");
        server.send_line("stop").unwrap();
        assert_eq!(server.wait().unwrap().code(), Some(3));
        assert_eq!(said.lock().unwrap()["said"], "stop");
        // Without one, reading ends at once.
        let (game, said) = world.start(sh, &["-c", script], false).unwrap();
        assert!(game.wait().unwrap().success());
        assert_eq!(said.lock().unwrap()["end"], "yes");
    }

    /// Over before the runner has looked at it.
    fn a_game_that_ends_at_once() {
        let world = World::new(Protection::FILES);
        let sh = Path::new("/bin/sh");
        for i in 0..200 {
            let (game, _) = world
                .start(sh, &["-c", "exec 0<&-; exit 5"], false)
                .unwrap();
            assert_eq!(game.wait().unwrap().code(), Some(5), "{i}");
        }
    }

    fn a_game_that_does_not_start() {
        let world = World::new(Protection::FILES);
        let missing = world.path("game/missing");
        let Err(ProcessError::Spawn { program, source }) = world.start(&missing, &[], false) else {
            panic!("a missing program was started");
        };
        assert_eq!(program, missing);
        assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        // One that the policy does not let the game execute.
        let mine = world.path("game/program");
        std::fs::copy(std::env::current_exe().unwrap(), &mine).unwrap();
        let Err(ProcessError::Spawn { source, .. }) = world.start(&mine, &[], false) else {
            panic!("a program in the game directory was started");
        };
        assert_eq!(source.kind(), std::io::ErrorKind::PermissionDenied);
    }

    // ---- the stand-in for the game -----------------------------------

    fn play(part: &str, args: &[String]) {
        match part {
            "sockets" => play_sockets(Path::new(&args[0]), &args[1], &args[2]),
            "race" => play_race(Path::new(&args[0])),
            "network" => play_network(args[0].parse().unwrap(), args[1].parse().unwrap()),
            "ask" => play_ask(args[0].parse().unwrap(), args[1].parse().unwrap()),
            "files" => play_files(Path::new(&args[0])),
            "open" => play_open(
                Path::new(&args[0]),
                &args[1],
                Path::new(&args[2]),
                &args[3..],
            ),
            "connect" => {
                let to = (Ipv4Addr::LOCALHOST, args[0].parse::<u16>().unwrap());
                std::process::exit(i32::from(TcpStream::connect(to).is_ok()));
            }
            "kernel" => play_kernel(),
            "children" => play_children(Path::new(&args[0])),
            "exit" => std::process::exit(args[0].parse().unwrap()),
            "abort" => std::process::abort(),
            "look" => play_look(Path::new(&args[0]), Path::new(&args[1]), &args[2]),
            "share" => play_share(Path::new(&args[0])),
            "sleep" => {
                if args.len() > 1 {
                    // SAFETY: a plain system call.
                    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, 0, 0, 0, 0) };
                }
                println!("sleeps=now");
                std::thread::sleep(Duration::from_secs(60));
            }
            _ => panic!("unknown part {part}"),
        }
    }

    fn play_open(run: &Path, service: &str, private: &Path, ports: &[String]) {
        let ok = |is: bool| if is { "ok" } else { "no" };
        println!("bus={}", ok(UnixStream::connect(run.join("bus")).is_ok()));
        let service = SocketAddr::from_abstract_name(service).unwrap();
        let service = UnixStream::connect_addr(&service);
        println!("abstract={}", ok(service.is_ok()));
        println!("datagrams={}", ok(UnixDatagram::unbound().is_ok()));
        let written = std::fs::write(private.join("new"), "");
        println!("written={}", ok(written.is_ok()));
        for (what, port) in ["allowed", "refused"].iter().zip(ports) {
            let port: u16 = port.parse().unwrap();
            println!(
                "{what}={}",
                greeting(TcpStream::connect((Ipv4Addr::LOCALHOST, port)))
            );
        }
        let child = ferrite_process::command::command("/proc/self/exe")
            .args([PLAY, "connect", &ports[1]])
            .status();
        println!(
            "of a child={}",
            ok(child.is_ok_and(|s| s.code() == Some(0)))
        );
    }

    fn error(e: std::io::Error) -> String {
        let names = [
            (libc::EACCES, "EACCES"),
            (libc::EAFNOSUPPORT, "EAFNOSUPPORT"),
            (libc::EBADF, "EBADF"),
            (libc::ECONNREFUSED, "ECONNREFUSED"),
            (libc::EFAULT, "EFAULT"),
            (libc::EINVAL, "EINVAL"),
            (libc::ENOENT, "ENOENT"),
            (libc::ENOSYS, "ENOSYS"),
            (libc::EPERM, "EPERM"),
            (libc::EROFS, "EROFS"),
        ];
        names
            .iter()
            .find(|(code, _)| e.raw_os_error() == Some(*code))
            .map_or_else(|| e.to_string(), |(_, name)| (*name).to_owned())
    }

    /// What the server on the other end of `stream` says, or what went wrong.
    fn greeting(stream: std::io::Result<impl std::io::Read>) -> String {
        stream
            .and_then(|mut s| {
                let mut said = [0; 2];
                s.read_exact(&mut said)?;
                Ok(String::from_utf8_lossy(&said).into_owned())
            })
            .unwrap_or_else(error)
    }

    fn done(result: std::io::Result<()>) -> String {
        result.map_or_else(error, |()| "ok".to_owned())
    }

    fn check(r: libc::c_int) -> std::io::Result<()> {
        if r < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn unix_socket(flags: libc::c_int) -> OwnedFd {
        // SAFETY: a new socket that nobody else has.
        unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | flags, 0);
            assert!(fd >= 0);
            OwnedFd::from_raw_fd(fd)
        }
    }

    fn unix_address(path: &Path) -> libc::sockaddr_un {
        // SAFETY: an all-zero address is a valid start.
        let mut a: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        a.sun_family = libc::AF_UNIX as _;
        for (to, from) in a.sun_path.iter_mut().zip(path.as_os_str().as_bytes()) {
            *to = *from as libc::c_char;
        }
        a
    }

    fn play_sockets(run: &Path, x11: &str, other: &str) {
        println!("env={}", std::env::var("SAID").unwrap_or_default());
        let connect = |path: &Path| greeting(UnixStream::connect(path));
        let named = |name: &str| {
            let address = SocketAddr::from_abstract_name(name).unwrap();
            greeting(UnixStream::connect_addr(&address))
        };
        println!("bus={}", connect(&run.join("bus")));
        println!("bus by a link={}", connect(Path::new("link")));
        println!("bus by a linked folder={}", connect(Path::new("dir/bus")));
        println!("bus from the folder={}", connect(Path::new("../run/bus")));
        let proc = PathBuf::from(format!("/proc/self/root{}", run.join("bus").display()));
        println!("bus by /proc={}", connect(&proc));

        let size = size_of::<libc::sockaddr_un>() as libc::socklen_t;
        let raw = |socket: libc::c_int, address: *const libc::sockaddr, length| {
            // SAFETY: the kernel checks what it is given.
            done(check(unsafe { libc::connect(socket, address, length) }))
        };
        let bus = unix_address(&run.join("bus"));
        let bus = (&raw const bus).cast();
        let waits_not = unix_socket(libc::SOCK_NONBLOCK);
        println!(
            "bus without waiting={}",
            raw(waits_not.as_raw_fd(), bus, size)
        );
        let socket = unix_socket(0);
        println!("too long={}", raw(socket.as_raw_fd(), bus, 4096));
        println!("bad address={}", raw(socket.as_raw_fd(), 8 as _, size));
        println!("not open={}", raw(999, bus, size));

        println!("sound={}", connect(&run.join("pulse/native")));
        let own = UnixListener::bind("own").unwrap();
        std::thread::spawn(move || {
            for c in own.incoming() {
                c.unwrap().write_all(b"hi").unwrap();
            }
        });
        let here = std::env::current_dir().unwrap();
        println!("own={}", connect(&here.join("own")));
        println!("own from the folder={}", connect(Path::new("own")));
        println!("missing={}", connect(Path::new("missing")));
        std::fs::write("file", "").unwrap();
        println!("not a socket={}", connect(Path::new("file")));
        println!("display={}", named(x11));
        println!("other abstract={}", named(other));

        println!("datagrams={}", done(UnixDatagram::unbound().map(drop)));
        println!("pair of datagrams={}", done(UnixDatagram::pair().map(drop)));
        println!("pair of streams={}", done(UnixStream::pair().map(drop)));
    }

    /// One thread keeps changing the address between a socket that is allowed
    /// and one that is not, while others connect.
    fn play_race(run: &Path) {
        struct Shared(std::cell::UnsafeCell<libc::sockaddr_un>);
        // SAFETY: the race on the bytes is the point; only the kernel reads
        // them.
        unsafe impl Sync for Shared {}

        let good = unix_address(&run.join("pulse/native"));
        let bad = unix_address(&run.join("bus"));
        let shared = Shared(std::cell::UnsafeCell::new(good));
        let shared = &shared;
        let stop = AtomicBool::new(false);
        let (connected, refused) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    for a in [&bad, &good] {
                        // SAFETY: both are valid addresses.
                        unsafe { shared.0.get().write_volatile(*a) };
                    }
                }
            });
            let workers: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        for _ in 0..3000 {
                            let socket = unix_socket(0);
                            // SAFETY: the address stays valid memory.
                            let r = unsafe {
                                libc::connect(
                                    socket.as_raw_fd(),
                                    shared.0.get().cast(),
                                    size_of::<libc::sockaddr_un>() as _,
                                )
                            };
                            let n = if r == 0 { &connected } else { &refused };
                            n.fetch_add(1, Ordering::Relaxed);
                        }
                    })
                })
                .collect();
            for w in workers {
                w.join().unwrap();
            }
            stop.store(true, Ordering::Relaxed);
        });
        println!("connected={}", connected.into_inner());
        println!("refused={}", refused.into_inner());
    }

    fn play_network(open: u16, closed: u16) {
        let open = std::net::SocketAddr::from(([127, 0, 0, 1], open));
        let closed = std::net::SocketAddr::from(([127, 0, 0, 1], closed));
        println!("tcp={}", greeting(TcpStream::connect(open)));
        let timeout = Duration::from_secs(5);
        println!(
            "tcp without waiting={}",
            greeting(TcpStream::connect_timeout(&open, timeout))
        );
        println!("tcp closed={}", greeting(TcpStream::connect(closed)));
        println!(
            "udp={}",
            done(UdpSocket::bind("127.0.0.1:0").and_then(|s| s.connect(open)))
        );
        let many = std::thread::scope(|s| {
            let all: Vec<_> = (0..50)
                .map(|_| s.spawn(|| greeting(TcpStream::connect(open)) == "hi"))
                .collect();
            all.into_iter()
                .filter_map(|t| t.join().ok())
                .filter(|ok| *ok)
                .count()
        });
        println!("many at once={many}");
        // SAFETY: plain system calls; what they return is not used.
        unsafe {
            println!(
                "virtual machine={}",
                done(check(libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM, 0)))
            );
            let ring = libc::syscall(libc::SYS_io_uring_setup, 1, 0usize);
            println!("io_uring={}", done(check(ring as libc::c_int)));
        }
    }

    fn play_ask(open: u16, other: u16) {
        println!(
            "allowed={}",
            greeting(TcpStream::connect(("localhost", open)))
        );
        let there = std::net::SocketAddr::from(([127, 0, 0, 1], other));
        println!("another port={}", greeting(TcpStream::connect(there)));
        println!("udp={}", done(UdpSocket::bind("127.0.0.1:0").map(drop)));
        for key in ["blocked name", "blocked name again"] {
            let found = ("mods.example.invalid", 443).to_socket_addrs();
            let address = found.unwrap().next().unwrap();
            let connected = greeting(TcpStream::connect(address));
            println!("{key}={}: {connected}", address.ip());
        }
        println!("waits=now");
        for _ in 0..1000 {
            let connected = greeting(TcpStream::connect(there));
            if connected != "EACCES" {
                println!("the port in the end={connected}");
                let open = TcpStream::connect(("localhost", open));
                println!("by its protocol={}", greeting(open));
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn play_files(home: &Path) {
        println!("own={}", done(std::fs::write("own", "")));
        let secret = home.join("private/secret");
        println!("secret={}", done(std::fs::read(&secret).map(drop)));
        let _ = secret.metadata();
        println!("new={}", done(std::fs::write(home.join("private/new"), "")));
        // There is nothing there to ask for.
        let _ = std::fs::read(home.join("private/missing"));
        let _ = std::fs::read(home.join("schematics/house.nbt"));
    }

    fn play_look(outside: &Path, shared: &Path, other: &str) {
        let there = |path: &Path| match path.metadata() {
            Ok(_) => "there".to_owned(),
            Err(e) => error(e),
        };
        let names = |path: &Path| match std::fs::read_dir(path) {
            Ok(entries) => {
                let mut names: Vec<_> = entries
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect();
                names.sort();
                names.join(" ")
            }
            Err(e) => error(e),
        };
        let secret = outside.join("secret");
        println!("a file outside={}", there(&secret));
        println!("reading it={}", done(std::fs::read(&secret).map(drop)));
        println!("shared memory of others={}", there(shared));
        let me = std::process::id();
        let seen = processes_with(other).iter().any(|pid| *pid != me);
        println!("another program={}", if seen { "seen" } else { "hidden" });
        println!("the folder outside={}", names(outside));
        println!("own folder={}", names(Path::new(".")));
        let planted = std::fs::write(outside.join("planted"), "");
        println!("making a file outside={}", done(planted));
    }

    fn play_share(base: &Path) {
        let write = |path: &str| done(std::fs::write(base.join(path), ""));
        println!("a shared folder={}", write("shared/new"));
        println!("a cache in it={}", write("shared/cache/new"));
        println!("own file by its path={}", write("game/new"));
        let own = base.join("game/own");
        let listener = UnixListener::bind(&own).unwrap();
        std::thread::spawn(move || listener.accept().unwrap().0.write_all(b"hi"));
        println!("own={}", greeting(UnixStream::connect(own)));
        let sound = base.join("run/pulse/native");
        println!("sound={}", greeting(UnixStream::connect(sound)));
    }

    fn play_kernel() {
        // SAFETY: plain system calls. Only this process would change.
        unsafe {
            println!(
                "user namespace={}",
                done(check(libc::unshare(libc::CLONE_NEWUSER)))
            );
            const KEYCTL_GET_KEYRING_ID: libc::c_long = 0;
            const KEY_SPEC_SESSION_KEYRING: libc::c_long = -3;
            let id = libc::syscall(
                libc::SYS_keyctl,
                KEYCTL_GET_KEYRING_ID,
                KEY_SPEC_SESSION_KEYRING,
                0,
            );
            println!("key store={}", done(check(id.min(0) as libc::c_int)));
        }
        let thread = std::thread::spawn(|| {
            let mut c = ferrite_process::command::command("/bin/sh");
            c.args(["-c", "exit 0"]).status()
        });
        let ended = thread.join().unwrap();
        println!("threads and processes={}", done(ended.map(drop)));
    }

    /// A process whose parent has ended before it connects.
    #[allow(clippy::zombie_processes)] // Its parent must not wait for it.
    fn play_children(run: &Path) {
        let me = std::env::current_exe().unwrap();
        if let Some(orphan) = std::env::var_os("ORPHAN") {
            if orphan == "leave" {
                let mut c = ferrite_process::command::command(me);
                c.args([PLAY, "children"]).arg(run).env("ORPHAN", "connect");
                c.spawn().unwrap();
                return;
            }
            while std::os::unix::process::parent_id().to_string()
                != std::env::var("HELPER").unwrap()
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            let connect = |name: &str| greeting(UnixStream::connect(run.join(name)));
            println!("bus of an orphan={}", connect("bus"));
            println!("sound of an orphan={}", connect("pulse/native"));
            return;
        }
        let mut c = ferrite_process::command::command(me);
        let helper = std::os::unix::process::parent_id().to_string();
        c.args([PLAY, "children"])
            .arg(run)
            .env("ORPHAN", "leave")
            .env("HELPER", helper)
            .stdout(std::process::Stdio::piped());
        // Reading ends when the orphan does.
        let mut child = c.spawn().unwrap();
        let mut said = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        child.wait().unwrap();
        print!("{said}");
    }
}
