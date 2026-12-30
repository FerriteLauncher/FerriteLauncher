//! The network helper of the Windows sandbox: a Windows service, installed
//! once by an administrator, that puts the filters of [`super::network`]
//! in place for the game containers of the user who installed it, and tells
//! what they blocked.
//!
//! Only the system may add such filters, so the launcher asks the helper
//! through a named pipe that only that user (and the system) may open. The
//! helper takes nothing but filters for Ferrite's own AppContainers, by
//! their names (`Ferrite.Sandbox.`), in a sublayer of the lowest weight,
//! which can only take connections away from a game: it cannot open what
//! Windows or another program blocks.
//!
//! The filters of a game stay until the game has ended, also when the
//! launcher ends first. When the helper stops, Windows removes them all.
//!
//! The helper is a copy of the launcher's program under `Program Files`,
//! where only administrators can change it: a service of the system must not
//! run a program that the user could replace.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::net::IpAddr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, ERROR_SERVICE_DOES_NOT_EXIST, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{
    GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SC_HANDLE,
    SC_MANAGER_ALL_ACCESS, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};

use super::network::Filter;
use super::wfp::{Blocked, Direction, Engine, Match, Subscription};

/// The name of the service.
pub const SERVICE: &str = "FerriteSandboxNetwork";
const DISPLAY: &str = "Ferrite sandbox network";
const PIPE: &str = r"\\.\pipe\ferrite-sandbox-network";
/// Arguments of the launcher's program in its other roles.
const RUN: &str = "--ferrite-network-helper";
const INSTALL: &str = "--ferrite-network-install";
const UNINSTALL: &str = "--ferrite-network-uninstall";
/// `ERROR_CANCELLED`: the user said no to the administrator's question.
const CANCELLED: i32 = 1223;

/// What the launcher asks the helper, one line of JSON each.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    /// Put these filters in place for the container named `package`, in
    /// the place of those that it had.
    Set {
        package: String,
        filters: Vec<Filter>,
    },
    /// Keep the filters of `package` until the process `pid` has ended,
    /// also when this connection ends first.
    Watch { package: String, pid: u32 },
    /// Tell each connection of `package` that a filter blocks, on this
    /// connection, until it ends.
    Blocked { package: String },
}

/// What the helper answers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Answer {
    Done,
    Failed(String),
    Blocked {
        remote: IpAddr,
        port: u16,
        protocol: u8,
    },
}

/// Do the work of the helper or its installer if this program was started
/// for that; then the process ends here.
pub fn run_if_asked() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(RUN) => service_main_dispatch(args.get(1).cloned().unwrap_or_default()),
        Some(INSTALL) => install_here(args.get(1).map(String::as_str).unwrap_or_default()),
        Some(UNINSTALL) => uninstall_here(),
        _ => return,
    };
    let code = match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    };
    std::process::exit(code);
}

// ---- the launcher's side ---------------------------------------------

/// Whether the helper runs and takes requests.
pub fn is_running() -> bool {
    open_pipe().is_ok()
}

fn open_pipe() -> io::Result<File> {
    let wide = wide(PIPE);
    for _ in 0..20 {
        // SAFETY: a NUL-terminated name; identification only, so the helper
        // cannot act as the launcher.
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE {
            // SAFETY: a new handle we own.
            return Ok(File::from(unsafe { OwnedHandle::from_raw_handle(h) }));
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) {
            return Err(e);
        }
        // SAFETY: a NUL-terminated name.
        unsafe { WaitNamedPipeW(wide.as_ptr(), 250) };
    }
    Err(io::Error::other("the network helper is busy"))
}

/// The filters of one game, while it is kept.
pub struct Guard {
    pipe: BufReader<File>,
    package: String,
}

impl Guard {
    /// Put `filters` in place for the container named `package`.
    pub fn new(package: &str, filters: Vec<Filter>) -> io::Result<Self> {
        let mut guard = Guard {
            pipe: BufReader::new(open_pipe()?),
            package: package.to_owned(),
        };
        guard.set(filters)?;
        Ok(guard)
    }

    /// Put other filters in place of the game's.
    pub fn set(&mut self, filters: Vec<Filter>) -> io::Result<()> {
        let package = self.package.clone();
        self.ask(&Request::Set { package, filters })
    }

    /// Keep the filters until the game, the process `pid`, has ended.
    pub fn watch(&mut self, pid: u32) -> io::Result<()> {
        let package = self.package.clone();
        self.ask(&Request::Watch { package, pid })
    }

    fn ask(&mut self, request: &Request) -> io::Result<()> {
        let mut line = serde_json::to_string(request)?;
        line.push('\n');
        self.pipe.get_mut().write_all(line.as_bytes())?;
        let mut answer = String::new();
        self.pipe.read_line(&mut answer)?;
        match serde_json::from_str(&answer)? {
            Answer::Done => Ok(()),
            Answer::Failed(why) => Err(io::Error::other(why)),
            Answer::Blocked { .. } => Err(io::Error::other("the helper answered something else")),
        }
    }
}

/// Call `told` for each connection of `package` that the filters block,
/// from a thread of its own, until the helper ends the connection.
pub fn watch_blocked(
    package: &str,
    mut told: impl FnMut(IpAddr, u16, u8) + Send + 'static,
) -> io::Result<()> {
    let mut pipe = open_pipe()?;
    let mut line = serde_json::to_string(&Request::Blocked {
        package: package.to_owned(),
    })?;
    line.push('\n');
    pipe.write_all(line.as_bytes())?;
    std::thread::Builder::new()
        .name("blocked connections".into())
        .spawn(move || {
            for line in BufReader::new(pipe).lines() {
                let Ok(line) = line else { return };
                if let Ok(Answer::Blocked {
                    remote,
                    port,
                    protocol,
                }) = serde_json::from_str(&line)
                {
                    told(remote, port, protocol);
                }
            }
        })?;
    Ok(())
}

/// Install the helper, which asks Windows for an administrator's yes.
pub fn install() -> io::Result<()> {
    let user = current_user_sid()?;
    run_as_administrator(&[INSTALL, &user])?;
    // The service may take a moment to open its pipe.
    for _ in 0..50 {
        if is_running() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(io::Error::other(
        "the network helper was installed but does not answer",
    ))
}

/// Remove the helper, which asks Windows for an administrator's yes.
pub fn uninstall() -> io::Result<()> {
    run_as_administrator(&[UNINSTALL])
}

fn run_as_administrator(args: &[&str]) -> io::Result<()> {
    let program = std::env::current_exe()?;
    let file: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let params: Vec<u16> = args.join(" ").encode_utf16().chain([0]).collect();
    let verb = wide("runas");
    // SAFETY: plain C struct.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = 0;
    // SAFETY: the struct and its strings live through the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(CANCELLED) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Windows did not get an administrator's permission",
            ));
        }
        return Err(e);
    }
    if info.hProcess.is_null() {
        return Err(io::Error::other("the administrator's part did not start"));
    }
    // SAFETY: a process handle that ShellExecuteExW gave us.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    // SAFETY: a valid handle.
    unsafe { WaitForSingleObject(raw(&process), INFINITE) };
    let mut code = 1u32;
    // SAFETY: a valid handle and out pointer.
    unsafe { GetExitCodeProcess(raw(&process), &mut code) };
    match code {
        0 => Ok(()),
        c => Err(io::Error::other(format!(
            "the administrator's part failed (code {c})"
        ))),
    }
}

/// The SID of the user that this program runs as, as text.
fn current_user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the current process and a valid out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle we own.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut buf = vec![0u64; 64];
    let mut len = 0u32;
    // SAFETY: the buffer has the size given.
    let ok = unsafe {
        GetTokenInformation(
            raw(&token),
            TokenUser,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut len,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTokenInformation wrote a TOKEN_USER at the start.
    let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    super::wfp::sid_text(user.User.Sid).ok_or_else(io::Error::last_os_error)
}

// ---- installing, as an administrator ----------------------------------

/// Where the helper's program is kept.
fn helper_dir() -> PathBuf {
    let base =
        std::env::var_os("ProgramFiles").unwrap_or_else(|| OsString::from(r"C:\Program Files"));
    PathBuf::from(base).join("Ferrite").join("Sandbox network")
}

/// The program to copy: the command `ferrite.exe` next to this one if there
/// is one (the window's program would load what it needs for a window).
fn program_to_copy() -> io::Result<PathBuf> {
    let me = std::env::current_exe()?;
    let command = me.with_file_name("ferrite.exe");
    Ok(if command.is_file() { command } else { me })
}

fn install_here(user: &str) -> io::Result<()> {
    if !user.starts_with("S-1-5-")
        || !user
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
    {
        return Err(io::Error::other(format!("not the SID of a user: {user}")));
    }
    let manager = Handle::manager()?;
    // An older helper may run the program that is to be replaced.
    if let Ok(service) = manager.service() {
        service.stop();
    }
    let dir = helper_dir();
    std::fs::create_dir_all(&dir)?;
    let exe = dir.join("ferrite-sandbox-network.exe");
    copy_replacing(&program_to_copy()?, &exe)?;
    let command = format!("\"{}\" {RUN} {user}", exe.display());
    let command = wide(&command);
    let name = wide(SERVICE);
    let display = wide(DISPLAY);
    let service = match manager.service() {
        Ok(service) => {
            // SAFETY: valid handle and strings.
            let ok = unsafe {
                ChangeServiceConfigW(
                    service.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    command.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    display.as_ptr(),
                )
            };
            check(ok)?;
            service
        }
        Err(_) => {
            // SAFETY: valid handle and strings; the service runs as the system.
            let h = unsafe {
                CreateServiceW(
                    manager.0,
                    name.as_ptr(),
                    display.as_ptr(),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    command.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                )
            };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            Handle(h)
        }
    };
    // SAFETY: a valid service handle; no arguments.
    check(unsafe { StartServiceW(service.0, 0, null()) })?;
    Ok(())
}

/// Copy `from` to `to`, also when an older `to` is still loaded somewhere:
/// that one is moved aside first.
fn copy_replacing(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        let old = to.with_extension("old");
        let _ = std::fs::remove_file(&old);
        if std::fs::rename(to, &old).is_err() {
            std::fs::remove_file(to)?;
        }
    }
    std::fs::copy(from, to)?;
    Ok(())
}

fn uninstall_here() -> io::Result<()> {
    let manager = Handle::manager()?;
    match manager.service() {
        Ok(service) => {
            service.stop();
            // SAFETY: a valid service handle.
            check(unsafe { DeleteService(service.0) })?;
        }
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => {}
        Err(e) => return Err(e),
    }
    let _ = std::fs::remove_dir_all(helper_dir());
    Ok(())
}

/// A handle of the service manager or of a service.
struct Handle(SC_HANDLE);

impl Handle {
    fn manager() -> io::Result<Self> {
        // SAFETY: the local computer, the active database.
        let h = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle(h))
    }

    fn service(&self) -> io::Result<Handle> {
        let name = wide(SERVICE);
        // SAFETY: a valid manager handle and name.
        let h = unsafe { OpenServiceW(self.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle(h))
    }

    /// Stop the service and wait a little for it.
    fn stop(&self) {
        // SAFETY: plain C struct.
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: a valid service handle and out pointer.
        unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut status) };
        for _ in 0..50 {
            // SAFETY: as above.
            if unsafe { QueryServiceStatus(self.0, &mut status) } == 0
                || status.dwCurrentState == SERVICE_STOPPED
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle of the service manager.
        unsafe { CloseServiceHandle(self.0) };
    }
}

// ---- the helper itself, as the system ----------------------------------

static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
static USER: OnceLock<String> = OnceLock::new();
static STOP: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn service_main_dispatch(user: String) -> io::Result<()> {
    let _ = USER.set(user);
    let mut name = wide(SERVICE);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: a valid table that lives until the service has stopped.
    check(unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) })
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
    let name = wide(SERVICE);
    // SAFETY: a valid name and handler.
    let status = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(on_control), null()) };
    if status.is_null() {
        return;
    }
    STATUS.store(status, Ordering::SeqCst);
    report(SERVICE_START_PENDING);
    let user = USER.get().cloned().unwrap_or_default();
    match Helper::start() {
        Ok(helper) => {
            let helper = Arc::new(helper);
            if serve(helper.clone(), user).is_ok() {
                report(SERVICE_RUNNING);
                let (lock, stopped) = &STOP;
                let mut stop = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !*stop {
                    stop = stopped.wait(stop).unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
        Err(e) => eprintln!("{e}"),
    }
    report(SERVICE_STOPPED);
}

unsafe extern "system" fn on_control(
    control: u32,
    _kind: u32,
    _data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    if control == SERVICE_CONTROL_STOP {
        let (lock, stopped) = &STOP;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        stopped.notify_all();
    }
    0
}

fn report(state: u32) {
    // SAFETY: plain C struct.
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    status.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
    status.dwCurrentState = state;
    status.dwControlsAccepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP
    } else {
        0
    };
    status.dwWaitHint = 5000;
    let handle: SERVICE_STATUS_HANDLE = STATUS.load(Ordering::SeqCst);
    // SAFETY: the handle of this service.
    unsafe { SetServiceStatus(handle, &status) };
}

/// Who is told of the blocked connections of which container.
type Listeners = Arc<Mutex<Vec<(String, Sender<Blocked>)>>>;

/// What the helper keeps.
struct Helper {
    engine: Arc<Engine>,
    /// The filters of each container, and the request that put them there.
    filters: Mutex<HashMap<String, (u64, Vec<u64>)>>,
    requests: AtomicU64,
    listeners: Listeners,
    _events: Option<Subscription>,
}

impl Helper {
    fn start() -> io::Result<Self> {
        let engine = Arc::new(Engine::open(true)?);
        engine.add_sublayer()?;
        let listeners: Listeners = Arc::default();
        let telling = listeners.clone();
        let events = engine
            .subscribe_blocked(Box::new(move |blocked| {
                let mut listeners = telling.lock().unwrap_or_else(PoisonError::into_inner);
                listeners.retain(|(package, to)| {
                    *package != blocked.package || to.send(blocked.clone()).is_ok()
                });
            }))
            .ok();
        Ok(Helper {
            engine,
            filters: Mutex::default(),
            requests: AtomicU64::new(0),
            listeners,
            _events: events,
        })
    }

    fn set(&self, package: &str, filters: &[Filter]) -> io::Result<u64> {
        let number = self.requests.fetch_add(1, Ordering::SeqCst) + 1;
        let mut all = self.filters.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, old)) = all.remove(package) {
            for id in old {
                let _ = self.engine.remove(id);
            }
        }
        let mut ids = Vec::new();
        for f in filters {
            let m = Match {
                direction: Direction::Out,
                remote: f.remote,
                port: f.port,
                protocol: f.protocol,
            };
            match self.engine.add(package, &m, f.permit, f.weight) {
                Ok(new) => ids.extend(new),
                Err(e) => {
                    // Rather nothing at all than half of the rules.
                    for id in ids {
                        let _ = self.engine.remove(id);
                    }
                    let all_of_it = Match {
                        direction: Direction::Out,
                        remote: None,
                        port: None,
                        protocol: None,
                    };
                    let ids = self
                        .engine
                        .add(package, &all_of_it, false, 15)
                        .unwrap_or_default();
                    all.insert(package.to_owned(), (number, ids));
                    return Err(e);
                }
            }
        }
        all.insert(package.to_owned(), (number, ids));
        Ok(number)
    }

    /// Remove the filters of `package`, unless a later request put them.
    fn clear(&self, package: &str, number: u64) {
        let mut all = self.filters.lock().unwrap_or_else(PoisonError::into_inner);
        if all.get(package).is_some_and(|(n, _)| *n == number) {
            if let Some((_, ids)) = all.remove(package) {
                for id in ids {
                    let _ = self.engine.remove(id);
                }
            }
        }
    }
}

/// Take requests on the pipe, which only the system and `user` may open.
fn serve(helper: Arc<Helper>, user: String) -> io::Result<()> {
    if !user.starts_with("S-1-5-") {
        return Err(io::Error::other("no user to serve"));
    }
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{user})");
    let wide_sddl = wide(&sddl);
    let mut sd = null_mut();
    // SAFETY: NUL-terminated SDDL and a valid out pointer.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            1,
            &mut sd,
            null_mut(),
        )
    })?;
    let sd = sd as usize;
    let first = instance(sd, true)?;
    std::thread::spawn(move || {
        let mut next = Some(first);
        loop {
            let pipe = match next.take().map(Ok).unwrap_or_else(|| instance(sd, false)) {
                Ok(p) => p,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            // SAFETY: a valid pipe handle; blocking.
            let ok = unsafe { ConnectNamedPipe(raw(&pipe), null_mut()) };
            if ok == 0
                && io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32)
            {
                continue;
            }
            let helper = helper.clone();
            std::thread::spawn(move || answer(&helper, File::from(pipe)));
        }
    });
    Ok(())
}

fn instance(sd: usize, first: bool) -> io::Result<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd as *mut _,
        bInheritHandle: 0,
    };
    let mut mode = PIPE_ACCESS_DUPLEX;
    if first {
        mode |= windows_sys::Win32::Storage::FileSystem::FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let name = wide(PIPE);
    // SAFETY: a NUL-terminated name and a valid descriptor.
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            &attributes,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle we own.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}

/// Answer the requests of one connection until it ends.
fn answer(helper: &Helper, pipe: File) {
    let Ok(mut out) = pipe.try_clone() else {
        return;
    };
    // The filters this connection put in place, and the game to wait for.
    let mut mine: Option<(String, u64)> = None;
    let mut game: Option<u32> = None;
    for line in BufReader::new(pipe).lines() {
        let Ok(line) = line else { break };
        let answer = match serde_json::from_str::<Request>(&line) {
            Err(e) => Answer::Failed(e.to_string()),
            Ok(Request::Set { package, filters }) => match ferrite_container(&package) {
                Err(e) => Answer::Failed(e.to_string()),
                Ok(package) => match helper.set(&package, &filters) {
                    Ok(number) => {
                        mine = Some((package, number));
                        Answer::Done
                    }
                    Err(e) => Answer::Failed(e.to_string()),
                },
            },
            Ok(Request::Watch { package, pid }) => match (ferrite_container(&package), &mine) {
                (Ok(sid), Some((p, _))) if *p == sid => {
                    game = Some(pid);
                    Answer::Done
                }
                _ => Answer::Failed("no filters of this container to keep".into()),
            },
            Ok(Request::Blocked { package }) => match ferrite_container(&package) {
                Ok(sid) => {
                    tell_blocked(helper, sid, &mut out);
                    return;
                }
                Err(e) => Answer::Failed(e.to_string()),
            },
        };
        let Ok(mut text) = serde_json::to_string(&answer) else {
            break;
        };
        text.push('\n');
        if out.write_all(text.as_bytes()).is_err() {
            break;
        }
    }
    let Some((package, number)) = mine else {
        return;
    };
    // The filters stay as long as the game runs.
    if let Some(pid) = game {
        // SAFETY: a plain call; a handle that comes back is closed.
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if !process.is_null() {
            // SAFETY: a valid handle.
            unsafe {
                WaitForSingleObject(process, INFINITE);
                CloseHandle(process);
            }
        }
    }
    helper.clear(&package, number);
}

fn tell_blocked(helper: &Helper, package: String, out: &mut File) {
    let (to, from) = channel();
    helper
        .listeners
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((package.clone(), to));
    loop {
        let blocked = match from.recv_timeout(Duration::from_secs(1)) {
            Ok(b) => b,
            // The game has ended once its filters are gone.
            Err(RecvTimeoutError::Timeout) => {
                let all = helper
                    .filters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if !all.contains_key(&package) {
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let answer = Answer::Blocked {
            remote: blocked.remote,
            port: blocked.port,
            protocol: blocked.protocol,
        };
        let Ok(mut text) = serde_json::to_string(&answer) else {
            return;
        };
        text.push('\n');
        if out.write_all(text.as_bytes()).is_err() {
            return;
        }
    }
}

/// The SID of the container named `name`, which must be one of Ferrite's.
fn ferrite_container(name: &str) -> io::Result<String> {
    let rest = name.strip_prefix("Ferrite.Sandbox.").unwrap_or_default();
    if rest.is_empty() || rest.len() > 32 || !rest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other(format!(
            "not a container of Ferrite's: {name}"
        )));
    }
    super::doorway::container_sid_string(name)
}

fn check(ok: i32) -> io::Result<()> {
    match ok {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn raw(h: &OwnedHandle) -> HANDLE {
    std::os::windows::io::AsRawHandle::as_raw_handle(h)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
