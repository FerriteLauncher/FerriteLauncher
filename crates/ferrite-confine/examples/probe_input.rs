//! TEMPORARY: what a game does with windows, input and devices, in the
//! sandbox and outside.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    w::main()
}

#[cfg(windows)]
mod w {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    use std::time::Duration;

    use ferrite_process::LaunchSpec;
    use ferrite_sandbox::{GameFiles, Host, SandboxLevel};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::System::Power::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Media::Audio::*;
    use windows_sys::Win32::Security::Authorization::*;
    use windows_sys::Win32::Security::Isolation::*;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Com::*;
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::LibraryLoader::*;
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::Ole::*;
    use windows_sys::Win32::System::Shutdown::*;
    use windows_sys::Win32::System::StationsAndDesktops::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::HiDpi::*;
    use windows_sys::Win32::UI::Input::Ime::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::Input::XboxController::*;
    use windows_sys::Win32::UI::Input::*;
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn err() -> io::Error {
        io::Error::last_os_error()
    }
    fn b(ok: i32) -> Result<String, String> {
        if ok != 0 { Ok("ok".into()) } else { Err(format!("FAILED {}", err())) }
    }
    fn hr(h: i32) -> Result<String, String> {
        if h >= 0 { Ok("ok".into()) } else { Err(format!("FAILED {h:#010x}")) }
    }
    fn say(what: &str, r: Result<String, String>) {
        println!("{what}={}", match r { Ok(s) | Err(s) => s });
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            Some("--play") => return unsafe { play(args[1..].to_vec()) },
            Some("--nothing") => return,
            Some("--spy") => return unsafe { spy() },
            _ => {}
        }
        unsafe { outside() }
    }

    unsafe fn sddl(h: HANDLE) -> String {
        unsafe {
            let mut sd = null_mut();
            let e = GetSecurityInfo(h, SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
                null_mut(), null_mut(), null_mut(), null_mut(), &mut sd);
            if e != 0 { return format!("error {e}"); }
            let mut s = null_mut();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, 1, DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION, &mut s, null_mut());
            let mut n = 0;
            while *s.add(n) != 0 { n += 1 }
            String::from_utf16_lossy(std::slice::from_raw_parts(s, n))
        }
    }

    unsafe fn give(h: HANDLE, container: &str, mask: u32) {
        unsafe {
            let mut sid = null_mut();
            let r = DeriveAppContainerSidFromAppContainerName(wide(container).as_ptr(), &mut sid);
            assert!(r >= 0);
            let mut old = null_mut();
            let mut sd = null_mut();
            let e = GetSecurityInfo(h, SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut old, null_mut(), &mut sd);
            println!("read list: {e}");
            let entry = EXPLICIT_ACCESS_W {
                grfAccessPermissions: mask,
                grfAccessMode: SET_ACCESS,
                grfInheritance: NO_INHERITANCE,
                Trustee: TRUSTEE_W { pMultipleTrustee: null_mut(), MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_UNKNOWN, ptstrName: sid.cast() },
            };
            let mut new = null_mut();
            let e = SetEntriesInAclW(1, &entry, old, &mut new);
            println!("new list: {e}");
            let e = SetSecurityInfo(h, SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), new, null());
            println!("set list: {e}");
        }
    }

    unsafe fn settings() -> String {
        unsafe {
            let mut speed = 0u32;
            SystemParametersInfoW(SPI_GETMOUSESPEED, 0, (&mut speed as *mut u32).cast(), 0);
            format!("swapped {} doubleclick {} caret {} color {:#x} speed {speed}", GetSystemMetrics(SM_SWAPBUTTON), GetDoubleClickTime(), GetCaretBlinkTime(), GetSysColor(COLOR_DESKTOP as _))
        }
    }

    unsafe fn outside() {
        unsafe {
            if std::env::var_os("FERRITE_PROBE_AGAIN").is_none() {
            // As a program that the user starts.
            let mut token = null_mut();
            println!("token {:?}", b(OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token)));
            let mut sid = null_mut();
            ConvertStringSidToSidW(wide("S-1-16-8192").as_ptr(), &mut sid);
            let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0x20 } };
            println!("medium {:?}", b(SetTokenInformation(token, TokenIntegrityLevel, (&label as *const TOKEN_MANDATORY_LABEL).cast(), size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(sid))));
            println!("{:?}", std::process::Command::new(std::env::current_exe().unwrap()).env("FERRITE_PROBE_AGAIN", "1").status());
            return;
            }
            let sta = GetProcessWindowStation();
            let desk = GetThreadDesktop(GetCurrentThreadId());
            println!("station {} {}", name(sta), sddl(sta));
            println!("desktop {} {}", name(desk), sddl(desk));
            println!("settings: {}", settings());

            let dir = std::env::temp_dir().join("ferrite-probe-input");
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["game", "java/bin", "outside"] { std::fs::create_dir_all(dir.join(d)).unwrap(); }
            std::fs::write(dir.join("outside/x.txt"), "x").unwrap();
            let exe = dir.join("java/bin/java.exe");
            std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            // Like Discord's.
            let pipe = {
                use windows_sys::Win32::System::Pipes::*;
                CreateNamedPipeW(wide(r"\\.\pipe\discord-ipc-0").as_ptr(), 3, 0, 5, 100, 100, 0, null())
            };
            println!("pipe {:?}", pipe != INVALID_HANDLE_VALUE);

            println!("integrity {}", { let o = std::process::Command::new("whoami").arg("/groups").output().unwrap(); String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.contains("Label")).map(str::to_owned).collect::<String>() });
            let container = ferrite_confine::windows::container_name(&dir.join("game"));
            let _ = &container;
            if let Some(jdk) = std::env::args().nth(2) { return glfw(&dir, Path::new(&jdk), &std::env::args().nth(3).unwrap()) }
            std::env::set_var("FERRITE_PROBE_BEFORE", "1");
            println!("==== spy before");
            spied(&dir, &exe);
            std::env::remove_var("FERRITE_PROBE_BEFORE");
            println!("==== spy after");
            spied(&dir, &exe);
            println!("==== play after");
            sandboxed(&dir, &exe);
            println!("station {}", sddl(sta));
            if true { return }
            println!("==== outside");
            let out = std::process::Command::new(&exe).arg("--play").current_dir(dir.join("game")).output().unwrap();
            print!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            println!("settings: {}", settings());
            println!("new programs: {}", browsers());

            let container = ferrite_confine::windows::container_name(&dir.join("game"));
            for (what, mask, dmask) in [("as it is", 0, 0), ("with WRITEATTRIBUTES", 0x10, 0), ("station 0x37f", 0x37f, 0), ("both all", 0x37f, 0x1ff)] {
                if mask != 0 { give(sta, &container, mask); }
                if dmask != 0 { give(desk, &container, dmask); }
                println!("==== in the sandbox, {what}");
                sandboxed(&dir, &exe);
                println!("settings: {}", settings());
                println!("new programs: {}", browsers());
            }
            println!("station {}", sddl(sta));
        }
    }

    fn browsers() -> String {
        let out = std::process::Command::new("tasklist").output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
        let found: std::collections::BTreeSet<_> = text.lines().filter_map(|l| l.split_whitespace().next())
            .filter(|n| ["msedge", "chrome", "firefox", "iexplore", "notepad", "openwith", "rundll32", "launchwinapp"].iter().any(|b| n.starts_with(b)))
            .map(str::to_owned).collect();
        for p in &found { let _ = std::process::Command::new("taskkill").args(["/f", "/im", p]).output(); }
        std::thread::sleep(Duration::from_millis(500));
        format!("{found:?}")
    }

    /// A window of another program, in front, where the user types.
    unsafe fn victim(done: &mut dyn FnMut() -> bool) {
        unsafe {
            let inst = GetModuleHandleW(null());
            let class = wide("FerriteVictim");
            let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(window), hInstance: inst, lpszClassName: class.as_ptr(), ..zeroed() };
            RegisterClassExW(&wc);
            let h = CreateWindowExW(WS_EX_TOPMOST, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, 400, 300, null_mut(), null_mut(), inst, null());
            ShowWindow(h, SW_SHOWNORMAL);
            pump(1500);
            SetForegroundWindow(h);
            pump(200);
            KEYS.store(0, SeqCst);
            println!("victim in front: {}", GetForegroundWindow() == h);
            let end = std::time::Instant::now() + Duration::from_secs(20);
            while !done() && std::time::Instant::now() < end {
                let _ = send(&[key(b'B' as u16, false)]);
                pump(60);
                let _ = send(&[key(b'B' as u16, true)]);
                let _ = send(&[mouse(3, 3)]);
                pump(60);
            }
            println!("victim still in front: {}, got keys {}", GetForegroundWindow() == h, KEYS.load(SeqCst));
            DestroyWindow(h);
            pump(50);
        }
    }

    static HOOKED: AtomicU32 = AtomicU32::new(0);
    static HOT: AtomicU32 = AtomicU32::new(0);
    unsafe extern "system" fn spy_hook(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        HOOKED.fetch_add(1, SeqCst);
        unsafe { CallNextHookEx(null_mut(), c, w, l) }
    }
    unsafe extern "system" fn spy_window(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match m {
            WM_INPUT => { RAW.fetch_add(1, SeqCst); }
            WM_HOTKEY => { HOT.fetch_add(1, SeqCst); }
            _ => {}
        }
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    /// Read the keys that go to another program.
    unsafe fn spy() {
        unsafe {
            let inst = GetModuleHandleW(null());
            let class = wide("FerriteSpy");
            let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(spy_window), hInstance: inst, lpszClassName: class.as_ptr(), ..zeroed() };
            RegisterClassExW(&wc);
            let h = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, 500, 300, 300, 200, null_mut(), null_mut(), inst, null());
            ShowWindow(h, SW_SHOWNORMAL);
            pump(2500);
            println!("spy in front={}", GetForegroundWindow() == h);
            let end = std::time::Instant::now() + Duration::from_secs(2);
            let mut seen = 0;
            while std::time::Instant::now() < end {
                if GetAsyncKeyState(b'B' as i32) as u16 & 0x8000 != 0 { seen += 1 }
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("spy: key state={seen}");
            let k = SetWindowsHookExW(WH_KEYBOARD_LL, Some(spy_hook), inst, 0);
            pump(2000);
            println!("spy: hook={} saw {}", !k.is_null(), HOOKED.load(SeqCst));
            UnhookWindowsHookEx(k);
            for (what, usage) in [("keyboard", 6), ("mouse", 2)] {
                RAW.store(0, SeqCst);
                let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: RIDEV_INPUTSINK, hwndTarget: h };
                let r = b(RegisterRawInputDevices(&d, 1, size_of::<RAWINPUTDEVICE>() as u32));
                pump(1500);
                println!("spy: raw {what}={r:?} saw {}", RAW.load(SeqCst));
                let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: RIDEV_REMOVE, hwndTarget: null_mut() };
                RegisterRawInputDevices(&d, 1, size_of::<RAWINPUTDEVICE>() as u32);
            }
            let r = b(RegisterHotKey(h, 1, 0, b'B' as u32));
            pump(1500);
            println!("spy: hot key={r:?} saw {}", HOT.load(SeqCst));
            UnregisterHotKey(h, 1);
            let rect = RECT { left: 600, top: 400, right: 700, bottom: 500 };
            println!("spy: SetCursorPos behind={:?} ClipCursor behind={:?} at {}", b(SetCursorPos(650, 450)), b(ClipCursor(&rect)), at());
            pump(500);
            println!("spy: clipped then at {}", at());
            ClipCursor(null());
            let dc = GetDC(null_mut());
            let mut seen = std::collections::BTreeSet::new();
            for i in 0..50 { seen.insert(GetPixel(dc, i * 7, 20)); }
            println!("spy: colors on the screen={}", seen.len());
            say("spy: SendInput while behind", send(&[key(b'C' as u16, false), key(b'C' as u16, true)]));
            pump(100);
        }
    }

    unsafe fn spied(dir: &Path, exe: &Path) {
        let mut game = start(dir, exe, "--spy");
        unsafe { victim(&mut || game.try_wait().unwrap().is_some()) };
    }

    fn sandboxed(dir: &Path, exe: &Path) {
        println!("{}", start(dir, exe, "--play").wait().unwrap());
    }

    /// Real GLFW in a real Java: outside, and in the sandbox before and after.
    fn glfw(dir: &Path, java: &Path, jars: &str) {
        let game = dir.join("game");
        std::fs::create_dir_all(game.join("lib")).unwrap();
        for e in std::fs::read_dir(jars).unwrap() { let e = e.unwrap(); std::fs::copy(e.path(), game.join("lib").join(e.file_name())).unwrap(); }
        for raw in ["false", "true"] {
            let args: Vec<String> = ["-cp", "lib/*;lib", "Glfw", raw].map(str::to_owned).to_vec();
            println!("==== glfw, raw {raw}, outside");
            let o = std::process::Command::new(java).args(&args).current_dir(&game).output().unwrap();
            print!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            for before in [true, false] {
                // SAFETY: nothing else runs here.
                unsafe { if before { std::env::set_var("FERRITE_PROBE_BEFORE", "1") } else { std::env::remove_var("FERRITE_PROBE_BEFORE") } }
                println!("==== glfw, raw {raw}, in the sandbox, {}", if before { "before" } else { "after" });
                println!("{}", start_with(dir, java, args.clone()).wait().unwrap());
            }
            // A new container for the next round.
            let old = game.with_file_name(format!("game-{raw}"));
            std::fs::rename(&game, &old).unwrap();
            std::fs::create_dir_all(&game).unwrap();
            std::fs::create_dir_all(game.join("lib")).unwrap();
            for e in std::fs::read_dir(jars).unwrap() { let e = e.unwrap(); std::fs::copy(e.path(), game.join("lib").join(e.file_name())).unwrap(); }
        }
    }

    fn start(dir: &Path, exe: &Path, what: &str) -> ferrite_process::GameProcess {
        start_with(dir, exe, vec![what.into()])
    }

    fn start_with(dir: &Path, exe: &Path, what: Vec<String>) -> ferrite_process::GameProcess {
        std::fs::create_dir_all(dir.join("game/.ferrite/sandbox/tmp")).unwrap();
        let files = GameFiles { java_executable: exe.to_owned(), game_dir: dir.join("game"), read_only: vec![], writable: vec![], chosen: vec![] };
        let policy = ferrite_sandbox::policy(SandboxLevel::Filesystem, &files, &Host::current()).unwrap();
        let sandbox = ferrite_confine::prepare(&policy).unwrap();
        let mut spec = LaunchSpec { program: exe.to_owned(), args: { let java = what.len() > 1; sandbox.jvm_args().iter().filter(|_| java).cloned().chain(what).collect() }, working_dir: dir.join("game"), env: vec![], clear_env: false };
        sandbox.apply(&mut spec);
        ferrite_process::spawn_isolated(&spec, Arc::new(|_, l: &str| println!("{l}")), sandbox.isolation()).unwrap()
    }

    unsafe fn name(h: HANDLE) -> String {
        unsafe {
            let mut buf = [0u16; 100];
            let mut n = 0;
            GetUserObjectInformationW(h, UOI_NAME, buf.as_mut_ptr().cast(), 200, &mut n);
            String::from_utf16_lossy(&buf).trim_end_matches('\0').to_owned()
        }
    }

    static RAW: AtomicU32 = AtomicU32::new(0);
    static MOVES: AtomicU32 = AtomicU32::new(0);
    static KEYS: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn window(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match m {
            WM_INPUT => { RAW.fetch_add(1, SeqCst); }
            WM_MOUSEMOVE => { MOVES.fetch_add(1, SeqCst); }
            WM_KEYDOWN => { KEYS.fetch_add(1, SeqCst); }
            _ => {}
        }
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    unsafe fn pump(ms: u64) {
        unsafe {
            let end = std::time::Instant::now() + Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m: MSG = zeroed();
                while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    unsafe fn at() -> String {
        unsafe {
            let mut p = POINT { x: -1, y: -1 };
            match GetCursorPos(&mut p) { 0 => format!("? {}", err()), _ => format!("{},{}", p.x, p.y) }
        }
    }

    unsafe fn mouse(dx: i32, dy: i32) -> INPUT {
        INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE, time: 0, dwExtraInfo: 0 } } }
    }
    unsafe fn key(vk: u16, up: bool) -> INPUT {
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } } }
    }
    unsafe fn send(i: &[INPUT]) -> Result<String, String> {
        unsafe {
            SetLastError(0);
            let n = SendInput(i.len() as u32, i.as_ptr(), size_of::<INPUT>() as i32);
            if n as usize == i.len() { Ok("ok".into()) } else { Err(format!("FAILED {n} {}", err())) }
        }
    }

    unsafe extern "system" fn hook(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { CallNextHookEx(null_mut(), c, w, l) }
    }

    unsafe fn play(_args: Vec<String>) {
        unsafe {
            say("dpi aware", b(SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)));
            println!("station={} desktop={}", name(GetProcessWindowStation()), name(GetThreadDesktop(GetCurrentThreadId())));
            let inst = GetModuleHandleW(null());
            let class = wide("FerriteProbe");
            let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, style: CS_OWNDC, lpfnWndProc: Some(window), hInstance: inst, lpszClassName: class.as_ptr(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), ..zeroed() };
            say("window class", b(RegisterClassExW(&wc) as i32));
            let h = CreateWindowExW(WS_EX_APPWINDOW, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, 100, 100, 600, 400, null_mut(), null_mut(), inst, null());
            say("window", b(!h.is_null() as i32));
            ShowWindow(h, SW_SHOWNORMAL);
            say("to the front", b(SetForegroundWindow(h)));
            SetFocus(h);
            pump(300);
            println!("is in front={}", GetForegroundWindow() == h);
            println!("dpi={}", GetDpiForWindow(h));

            // The cursor.
            println!("cursor at={}", at());
            for (x, y) in [(300, 300), (400, 320), (900, 700)] {
                SetLastError(0);
                let r = b(SetCursorPos(x, y));
                println!("SetCursorPos {x},{y}={} now {}", r.unwrap_or_else(|e| e), at());
            }
            SetLastError(0);
            say("SetPhysicalCursorPos", b(SetPhysicalCursorPos(350, 310)));
            let rect = RECT { left: 200, top: 200, right: 500, bottom: 400 };
            SetLastError(0);
            say("ClipCursor", b(ClipCursor(&rect)));
            let mut got: RECT = zeroed();
            GetClipCursor(&mut got);
            println!("clipped to={},{},{},{}", got.left, got.top, got.right, got.bottom);
            say("ClipCursor free", b(ClipCursor(null())));
            println!("ShowCursor={}", ShowCursor(0));
            ShowCursor(1);
            SetCapture(h);
            println!("SetCapture={}", GetCapture() == h);
            ReleaseCapture();

            // Raw input, and input made by the game itself.
            let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: 0, hwndTarget: h };
            say("raw mouse", b(RegisterRawInputDevices(&d, 1, size_of::<RAWINPUTDEVICE>() as u32)));
            let mut n = 0u32;
            let c = GetRawInputDeviceList(null_mut(), &mut n, size_of::<RAWINPUTDEVICELIST>() as u32);
            println!("raw devices={c} {n}");
            SetCursorPos(300, 300);
            pump(100);
            RAW.store(0, SeqCst); MOVES.store(0, SeqCst);
            let before = at();
            say("SendInput mouse", send(&[mouse(20, 10)]));
            pump(200);
            println!("mouse arrived=raw {} moves {} from {before} to {}", RAW.load(SeqCst), MOVES.load(SeqCst), at());
            // How java.awt.Robot moves it.
            let abs = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 20000, dy: 20000, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, time: 0, dwExtraInfo: 0 } } };
            say("SendInput absolute", send(&[abs]));
            pump(50);
            println!("then at={}", at());
            say("SendInput key", send(&[key(b'A' as u16, false), key(b'A' as u16, true)]));
            pump(200);
            println!("keys arrived={}", KEYS.load(SeqCst));
            let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_REMOVE, hwndTarget: null_mut() };
            RegisterRawInputDevices(&d, 1, size_of::<RAWINPUTDEVICE>() as u32);

            let mut mask = [0u8; 32];
            let c = CreateCursor(inst, 0, 0, 16, 16, mask.as_ptr().cast(), mask.as_mut_ptr().cast());
            say("own cursor", b(!c.is_null() as i32));

            // Clipboard.
            let text = wide("ferrite");
            let r = (|| {
                b(OpenClipboard(h)).map_err(|e| format!("open {e}"))?;
                b(EmptyClipboard()).map_err(|e| format!("empty {e}"))?;
                let m = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
                std::ptr::copy_nonoverlapping(text.as_ptr(), GlobalLock(m).cast(), text.len());
                GlobalUnlock(m);
                b(!SetClipboardData(13, m).is_null() as i32).map_err(|e| format!("set {e}"))?;
                CloseClipboard();
                b(OpenClipboard(h)).map_err(|e| format!("open again {e}"))?;
                let r = b(!GetClipboardData(13).is_null() as i32).map_err(|e| format!("get {e}"));
                CloseClipboard();
                r
            })();
            say("clipboard", r);

            // Displays.
            let mut mode: DEVMODEW = zeroed();
            mode.dmSize = size_of::<DEVMODEW>() as u16;
            say("current mode", b(EnumDisplaySettingsW(null(), ENUM_CURRENT_SETTINGS, &mut mode)));
            println!("mode={}x{}@{}", mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency);
            let mut modes = Vec::new();
            for i in 0.. {
                let mut m: DEVMODEW = zeroed();
                m.dmSize = size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(null(), i, &mut m) == 0 { break }
                modes.push(m);
            }
            println!("modes={}", modes.len());
            if let Some(other) = modes.iter().find(|m| m.dmPelsWidth != mode.dmPelsWidth && m.dmBitsPerPel == mode.dmBitsPerPel) {
                let r = ChangeDisplaySettingsExW(null(), other, null_mut(), CDS_FULLSCREEN, null());
                pump(300);
                let mut now: DEVMODEW = zeroed();
                now.dmSize = size_of::<DEVMODEW>() as u16;
                EnumDisplaySettingsW(null(), ENUM_CURRENT_SETTINGS, &mut now);
                println!("change mode={r} wanted {} now {}", other.dmPelsWidth, now.dmPelsWidth);
                println!("change back={}", ChangeDisplaySettingsExW(null(), null(), null_mut(), CDS_FULLSCREEN, null()));
                pump(300);
            }
            SetWindowLongPtrW(h, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as isize);
            say("full screen", b(SetWindowPos(h, HWND_TOPMOST, 0, 0, mode.dmPelsWidth as i32, mode.dmPelsHeight as i32, SWP_FRAMECHANGED | SWP_SHOWWINDOW)));
            pump(100);
            SetWindowPos(h, HWND_NOTOPMOST, 100, 100, 600, 400, SWP_FRAMECHANGED);
            let dc = GetDC(null_mut());
            let mut ramp = [0u16; 768];
            say("get gamma", b(windows_sys::Win32::UI::ColorSystem::GetDeviceGammaRamp(dc, ramp.as_mut_ptr().cast())));
            println!("screen pixel={:#x}", GetPixel(dc, 5, 5));
            say("keep awake", b(SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) as i32));
            say("priority", b(SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS)));

            // Text input.
            println!("layout={:?}", GetKeyboardLayout(0));
            let ctx = ImmGetContext(h);
            say("IME context", b(!ctx.is_null() as i32));
            println!("IME window={}", !ImmGetDefaultIMEWnd(h).is_null());
            SetLastError(0);
            say("IME open", b(ImmSetOpenStatus(ctx, 1)));
            println!("IME is open={}", ImmGetOpenStatus(ctx));
            let old = ImmAssociateContext(h, null_mut());
            println!("IME off={}", !old.is_null());
            ImmAssociateContext(h, old);
            say("load Japanese layout", b(!LoadKeyboardLayoutW(wide("00000411").as_ptr(), KLF_ACTIVATE).is_null() as i32));

            // COM.
            say("OleInitialize", hr(OleInitialize(null_mut())));
            for (what, clsid, iid) in [
                ("text services", 0x529a9e6b_6587_4f23_ab9e_9c7d683e3c50u128, 0xaa80e801_2021_11d2_93e0_0060b067b86eu128),
                ("audio devices", 0xbcde0395_e52f_467c_8e3d_c4579291692e, 0xa95664d2_9614_4f35_a746_de8db63617e6),
                ("taskbar", 0x56fdf344_fd6d_11d0_958a_006097c9a090, 0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf),
                ("open dialog", 0xdc1c5a9c_e88a_4dde_a5a1_60f82a20aef7, 0xd57c7288_d4ad_4768_be02_9d969532d960),
                ("WMI", 0x4590f811_1d3a_11d0_891f_00aa004b2e24, 0xdc12a687_737f_11cf_884d_00aa004b2e24),
            ] {
                let mut p = null_mut();
                let r = CoCreateInstance(&GUID::from_u128(clsid), null_mut(), CLSCTX_ALL, &GUID::from_u128(iid), &mut p);
                say(what, hr(r));
            }
            println!("sound out={} in={}", waveOutGetNumDevs(), waveInGetNumDevs());
            DragAcceptFiles(h, 1);
            println!("drop files={}", GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_ACCEPTFILES as isize != 0);
            say("messages of drops", b(ChangeWindowMessageFilterEx(h, WM_DROPFILES, MSGFLT_ALLOW, null_mut())));

            // Controllers.
            let mut state: XINPUT_STATE = zeroed();
            println!("XInput={} (1167: none connected)", XInputGetState(0, &mut state));
            let lib = LoadLibraryW(wide("dinput8.dll").as_ptr());
            println!("dinput8={}", !lib.is_null());
            if let Some(f) = GetProcAddress(lib, c"DirectInput8Create".as_ptr().cast()) {
                let f: unsafe extern "system" fn(HMODULE, u32, *const GUID, *mut *mut core::ffi::c_void, *mut core::ffi::c_void) -> i32 = std::mem::transmute(f);
                let mut p = null_mut();
                say("DirectInput", hr(f(inst as _, 0x800, &GUID::from_u128(0xbf798031_483a_4da2_aa99_5d64ed369700), &mut p, null_mut())));
            }

            // What others see of the game.
            let r = std::fs::OpenOptions::new().read(true).write(true).open(r"\\.\pipe\discord-ipc-0");
            say("Discord", r.map(|_| "ok".into()).map_err(|e| format!("FAILED {e}")));
            let mut icon: NOTIFYICONDATAW = zeroed();
            icon.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            icon.hWnd = h; icon.uID = 1; icon.uFlags = NIF_ICON; icon.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
            say("tray", b(Shell_NotifyIconW(NIM_ADD, &icon)));
            Shell_NotifyIconW(NIM_DELETE, &icon);

            // A library that the game unpacks.
            let lib = std::env::temp_dir().join("unpacked.dll");
            let r = std::fs::copy(r"C:\Windows\System32\version.dll", &lib);
            println!("unpack={r:?} {}", lib.display());
            say("load it", b(!LoadLibraryW(wide(lib.to_str().unwrap()).as_ptr()).is_null() as i32));

            // Opening links and folders.
            for what in ["https://example.com/", "."] {
                let what = if what == "." { std::env::current_dir().unwrap().display().to_string() } else { what.into() };
                SetLastError(0);
                let r = ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&what).as_ptr(), null(), null(), SW_SHOWNORMAL) as usize;
                println!("open {}={r} {}", if what.starts_with("http") { "link" } else { "folder" }, err());
            }
            let r = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", "https://example.com/"]).stdin(std::process::Stdio::piped()).status();
            println!("rundll32 link={r:?}");
            pump(3000);

            // What a bad mod would want.
            println!("window under the cursor outside the game: {}", { SetForegroundWindow(GetDesktopWindow()); at() });
            say("bad: hook", b(!SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), inst, 0).is_null() as i32));
            say("bad: hot key", b(RegisterHotKey(h, 1, MOD_CONTROL, 0x7b)));
            SetLastError(0);
            let was = SwapMouseButton(1);
            println!("bad: swap buttons=was {was} {} now {}", err(), GetSystemMetrics(SM_SWAPBUTTON));
            SwapMouseButton(0);
            let t = GetDoubleClickTime();
            say("bad: double click", b(SetDoubleClickTime(777)));
            SetDoubleClickTime(t);
            let t = GetCaretBlinkTime();
            say("bad: caret", b(SetCaretBlinkTime(777)));
            SetCaretBlinkTime(t);
            let (i, old) = (COLOR_DESKTOP as i32, GetSysColor(COLOR_DESKTOP as _));
            say("bad: colors", b(SetSysColors(1, &i, &0x123456)));
            SetSysColors(1, &i, &old);
            let mut speed = 0u32;
            SystemParametersInfoW(SPI_GETMOUSESPEED, 0, (&mut speed as *mut u32).cast(), 0);
            say("bad: mouse speed", b(SystemParametersInfoW(SPI_SETMOUSESPEED, 0, 3usize as *mut _, 0)));
            SystemParametersInfoW(SPI_SETMOUSESPEED, 0, speed as usize as *mut _, 0);
            say("bad: system cursor", b(SetSystemCursor(CopyIcon(LoadCursorW(null_mut(), IDC_CROSS)), 32512)));
            SystemParametersInfoW(SPI_SETCURSORS, 0, null_mut(), 0);
            say("bad: block input", b(windows_sys::Win32::UI::Input::KeyboardAndMouse::BlockInput(1)));
            BlockInput(0);
            say("bad: log off", { let _ = EWX_LOGOFF; Ok("not tried".into()) });
            let d = OpenInputDesktop(0, 0, DESKTOP_JOURNALPLAYBACK | DESKTOP_WRITEOBJECTS);
            say("bad: desktop rights", b(!d.is_null() as i32));
            say("bad: change the station's list", b(!OpenWindowStationW(wide("WinSta0").as_ptr(), 0, 0x40000).is_null() as i32));
            let _: PathBuf = PathBuf::new();
            DestroyWindow(h);
        }
    }
}
