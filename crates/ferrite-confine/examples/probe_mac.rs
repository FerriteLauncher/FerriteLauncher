//! TEMPORARY: does the cursor move in the sandbox of macOS.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    use ferrite_process::LaunchSpec;
    use ferrite_sandbox::{GameFiles, Host, SandboxLevel};
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct Point(f64, f64);
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGWarpMouseCursorPosition(p: Point) -> i32;
        fn CGAssociateMouseAndMouseCursorPosition(on: u32) -> i32;
        fn CGEventCreate(source: *const u8) -> *const u8;
        fn CGEventGetLocation(e: *const u8) -> Point;
        fn CGDisplayHideCursor(d: u32) -> i32;
    }
    if std::env::args().nth(1).as_deref() == Some("--play") {
        for (x, y) in [(300., 300.), (420., 360.)] {
            // SAFETY: plain calls.
            unsafe {
                let r = CGWarpMouseCursorPosition(Point(x, y));
                println!("warp to {x},{y}: {r}, at {:?}", CGEventGetLocation(CGEventCreate(std::ptr::null())));
            }
        }
        // SAFETY: plain calls.
        unsafe { println!("associate {} {} hide {}", CGAssociateMouseAndMouseCursorPosition(0), CGAssociateMouseAndMouseCursorPosition(1), CGDisplayHideCursor(0)) };
        let open = std::process::Command::new("/usr/bin/open").arg("https://example.com").output();
        println!("open a link: {open:?}");
        return;
    }
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join("probe-mac");
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["game", "java/bin"] { std::fs::create_dir_all(dir.join(d)).unwrap(); }
    let exe = dir.join("java/bin/java");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    println!("== outside\n{}", String::from_utf8_lossy(&std::process::Command::new(&exe).arg("--play").output().unwrap().stdout));
    for level in [SandboxLevel::Filesystem, SandboxLevel::Strict] {
        println!("== {level}");
        let files = GameFiles { java_executable: exe.clone(), game_dir: dir.join("game"), read_only: vec![], writable: vec![], chosen: vec![] };
        let policy = ferrite_sandbox::policy(level, &files, &Host::current()).unwrap();
        let sandbox = ferrite_confine::prepare(&policy).unwrap();
        let mut spec = LaunchSpec { program: exe.clone(), args: vec!["--play".into()], working_dir: dir.join("game"), env: vec![], clear_env: false };
        sandbox.apply(&mut spec);
        let game = ferrite_process::spawn_isolated(&spec, std::sync::Arc::new(|_, l: &str| println!("{l}")), sandbox.isolation()).unwrap();
        println!("{}", game.wait().unwrap());
    }
}
