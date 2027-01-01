//! The network helper of the Windows sandbox: a Windows service, installed
//! once by an administrator, that puts the filters of [`super::network`]
//! in place for the games of the user who installed it, and tells what they
//! blocked.
//!
//! Only the system may add such filters, so the launcher asks the helper
//! through a named pipe that only that user (and the system) may open. The
//! helper takes nothing but filters for Ferrite's own games, by the names of
//! their AppContainers (`Ferrite.Sandbox.`) or, for those outside of one, of
//! their marks (`Ferrite.Open.`, [`super::mark`]), in a sublayer of the lowest weight,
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
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, ERROR_SERVICE_DOES_NOT_EXIST, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{
    GetTokenInformation, IsTokenRestricted, SECURITY_ATTRIBUTES, TOKEN_APPCONTAINER_INFORMATION,
    TOKEN_QUERY, TOKEN_USER, TokenAppContainerSid, TokenRestrictedSids, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatusEx,
    RegisterServiceCtrlHandlerExW, SC_HANDLE, SC_MANAGER_ALL_ACCESS, SC_STATUS_PROCESS_INFO,
    SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONTROL_STOP,
    SERVICE_ERROR_NORMAL, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_HANDLE, SERVICE_STATUS_PROCESS, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};

use super::network::{Filter, TCP};
use super::stack::{Gate, Gates};
use super::wfp::{Direction, Engine, Match};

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
    /// Tell each connection that the game in `package` starts, on this
    /// connection, until the game has ended.
    Tell { package: String },
    /// Send the TCP connections of `package` to the gate on `port` of this
    /// computer, which takes them after the line `key`.
    Gate {
        package: String,
        port: u16,
        key: String,
    },
    /// What this helper can do.
    Abilities,
}

/// What the helper answers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Answer {
    Done,
    Failed(String),
    Tried {
        remote: IpAddr,
        port: u16,
        protocol: u8,
        allowed: bool,
    },
    Abilities {
        /// Whether connections can go to a gate.
        gate: bool,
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

    /// Send the game's TCP connections to the gate on `port` of this
    /// computer.
    pub fn gate(&mut self, port: u16, key: &str) -> io::Result<()> {
        let package = self.package.clone();
        let key = key.to_owned();
        self.ask(&Request::Gate { package, port, key })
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
            _ => Err(io::Error::other("the helper answered something else")),
        }
    }
}

/// Call `told` for each connection that the game in the container named
/// `package` starts, with whether its filters let it through, from a thread
/// of its own, until the game has ended. Nothing is told where WinDivert is
/// missing.
pub fn watch_tried(
    package: &str,
    mut told: impl FnMut(IpAddr, u16, u8, bool) + Send + 'static,
    gone: impl FnOnce() + Send + 'static,
) -> io::Result<()> {
    let mut pipe = open_pipe()?;
    let mut line = serde_json::to_string(&Request::Tell {
        package: package.to_owned(),
    })?;
    line.push('\n');
    pipe.write_all(line.as_bytes())?;
    std::thread::Builder::new()
        .name("connections".into())
        .spawn(move || {
            for line in BufReader::new(pipe).lines() {
                let Ok(line) = line else { break };
                if let Ok(Answer::Tried {
                    remote,
                    port,
                    protocol,
                    allowed,
                }) = serde_json::from_str(&line)
                {
                    told(remote, port, protocol, allowed);
                }
            }
            gone();
        })?;
    Ok(())
}

/// Whether the helper can send a game's connections to a gate: where
/// WinDivert was installed with it.
pub fn can_gate() -> bool {
    let ask = || -> io::Result<bool> {
        let mut pipe = BufReader::new(open_pipe()?);
        let mut line = serde_json::to_string(&Request::Abilities)?;
        line.push('\n');
        pipe.get_mut().write_all(line.as_bytes())?;
        let mut answer = String::new();
        pipe.read_line(&mut answer)?;
        Ok(matches!(
            serde_json::from_str(&answer)?,
            Answer::Abilities { gate: true }
        ))
    };
    ask().unwrap_or(false)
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
    let program = program_to_copy()?;
    copy_replacing(&program, &exe)?;
    copy_windivert(program.parent().unwrap_or(Path::new(".")), &dir);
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

/// Copy WinDivert from Ferrite's folder, if its files are there and are the
/// ones expected. Without them the rules hold all the same, but the
/// connections are not told.
fn copy_windivert(from: &Path, to: &Path) {
    for (name, expected) in super::divert::FILES {
        let source = from.join(name);
        let Ok(bytes) = std::fs::read(&source) else {
            eprintln!(
                "no {}, so the games' connections are not told",
                source.display()
            );
            return;
        };
        let sum: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if sum != expected {
            eprintln!(
                "{} is not the file expected, so it is not used",
                source.display()
            );
            return;
        }
    }
    for (name, _) in super::divert::FILES {
        let target = to.join(name);
        // A driver that is still loaded keeps its file; it is the same one.
        if let Err(e) = copy_replacing(&from.join(name), &target) {
            eprintln!("{}: {e}", target.display());
        }
    }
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
    let dir = helper_dir();
    stop_driver(&manager, &dir);
    // Windows may take a moment to let go of the driver's file.
    for _ in 0..50 {
        if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Another program may use the driver. It goes with the next start.
    for (name, _) in super::divert::FILES {
        delete_at_next_start(&dir.join(name));
    }
    delete_at_next_start(&dir);
    Ok(())
}

/// Unload WinDivert's driver, which stays loaded after its last handle, if it
/// is the one in `dir` and not one that another program brought.
fn stop_driver(manager: &Handle, dir: &Path) {
    let name = wide("WinDivert");
    // SAFETY: a valid manager handle and name.
    let service = unsafe { OpenServiceW(manager.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
    if service.is_null() {
        return;
    }
    let service = Handle(service);
    let mut config = vec![0u64; 1024];
    let mut needed = 0;
    // SAFETY: a valid handle and a buffer of the size given.
    let ok = unsafe {
        QueryServiceConfigW(
            service.0,
            config.as_mut_ptr().cast(),
            (config.len() * 8) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return;
    }
    // SAFETY: it starts with a QUERY_SERVICE_CONFIGW, whose strings end with
    // NUL and are in the buffer.
    let path = unsafe {
        let path = (*config.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()).lpBinaryPathName;
        let len = (0..).take_while(|i| *path.add(*i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    let dir = dir.to_string_lossy().to_lowercase();
    if path.to_lowercase().contains(&dir) {
        // SAFETY: plain C struct.
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: a valid service handle and out pointer.
        unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) };
    }
}

fn delete_at_next_start(path: &Path) {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated path; no new one means to delete it.
    unsafe { MoveFileExW(path.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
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

    /// Stop the service and wait a little for its process, which has its
    /// files open until it ends, a moment after the service says it stopped.
    fn stop(&self) {
        // SAFETY: plain C struct.
        let mut process: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
        let mut len = 0u32;
        // SAFETY: a valid service handle, and a buffer of the size given.
        let ok = unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&raw mut process).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut len,
            )
        };
        if ok == 0 || process.dwProcessId == 0 {
            return;
        }
        // SAFETY: a plain call; a handle that comes back is closed.
        let running = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process.dwProcessId) };
        // SAFETY: plain C struct.
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: a valid service handle and out pointer.
        unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut status) };
        if !running.is_null() {
            // SAFETY: a valid handle.
            unsafe {
                WaitForSingleObject(running, 10_000);
                CloseHandle(running);
            }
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

/// A connection that a game started, and whether its filters let it through.
#[derive(Debug, Clone, Copy)]
struct Tried {
    remote: IpAddr,
    port: u16,
    protocol: u8,
    allowed: bool,
}

/// Who is told of the connections of which container.
type Listeners = Arc<Mutex<Vec<(String, Sender<Tried>)>>>;

/// The filters of one container.
struct Kept {
    /// The request that put them there.
    number: u64,
    filters: Vec<Placed>,
}

/// A filter that is in place, and what Windows calls it: one for IPv4 and
/// one for IPv6 when it is about every address.
#[derive(Clone)]
struct Placed {
    filter: Filter,
    ids: Vec<u64>,
}

type AllKept = Arc<Mutex<HashMap<String, Kept>>>;

/// What the helper keeps.
struct Helper {
    engine: Arc<Engine>,
    kept: AllKept,
    requests: AtomicU64,
    listeners: Listeners,
    /// WinDivert, where it was installed with the helper.
    divert: Option<Arc<super::divert::Library>>,
    gates: Gates,
    stack: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Helper {
    fn start() -> io::Result<Self> {
        let engine = Arc::new(Engine::open(true)?);
        engine.add_sublayer()?;
        let divert = match super::divert::Library::load(&helper_dir()) {
            Ok(library) => Some(Arc::new(library)),
            Err(e) => {
                eprintln!("no WinDivert: {e}");
                None
            }
        };
        let helper = Helper {
            engine,
            kept: AllKept::default(),
            requests: AtomicU64::new(0),
            listeners: Listeners::default(),
            divert,
            gates: Gates::default(),
            stack: Mutex::new(None),
        };
        helper.watch_connections();
        Ok(helper)
    }

    /// Tell the connections of the games with filters, through WinDivert,
    /// when it is there. Without it the rules still hold, but nothing is
    /// told.
    fn watch_connections(&self) {
        let Some(divert) = self.divert.clone() else {
            return;
        };
        let kept = self.kept.clone();
        let listeners = self.listeners.clone();
        let gates = self.gates.clone();
        let watch = move || {
            divert.watch_connections(|c| {
                let mut listeners = listeners.lock().unwrap_or_else(PoisonError::into_inner);
                if listeners.is_empty() {
                    return;
                }
                let Ok(Some(package)) = game_of(c.pid) else {
                    return;
                };
                // The gate tells the connections that go through it.
                let has_gate = gates
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains_key(&package);
                if has_gate && c.protocol == TCP {
                    return;
                }
                let allowed = {
                    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                    let Some(k) = kept.get(&package) else { return };
                    let filters = k.filters.iter().map(|p| &p.filter);
                    super::network::lets_through(filters, c.remote, c.port, c.protocol)
                };
                let tried = Tried {
                    remote: c.remote,
                    port: c.port,
                    protocol: c.protocol,
                    allowed,
                };
                listeners.retain(|(p, to)| *p != package || to.send(tried).is_ok());
            })
        };
        let _ = std::thread::Builder::new()
            .name("connections".into())
            .spawn(move || {
                if let Err(e) = watch() {
                    eprintln!("the games' connections are not told: {e}");
                }
            });
    }

    /// Send the TCP connections of the container `package` to the launcher's
    /// gate, through the stack, which runs while there are gates.
    fn gate(self: &Arc<Self>, package: &str, gate: Gate) -> io::Result<()> {
        let Some(divert) = self.divert.clone() else {
            return Err(io::Error::other(
                "WinDivert is missing, so connections cannot go to the gate",
            ));
        };
        let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
        gates.insert(package.to_owned(), gate);
        drop(gates);
        let mut running = self.stack.lock().unwrap_or_else(PoisonError::into_inner);
        if running.as_ref().is_none_or(|t| t.is_finished()) {
            let gates = self.gates.clone();
            let helper = self.clone();
            let thread = std::thread::Builder::new()
                .name("stack".into())
                .spawn(move || {
                    if let Err(e) = super::stack::run(divert, gates.clone()) {
                        eprintln!("the stack stopped: {e}");
                        // Rather nothing than connections that nobody looks at.
                        let gated: Vec<String> = (gates.lock())
                            .unwrap_or_else(PoisonError::into_inner)
                            .keys()
                            .cloned()
                            .collect();
                        for sid in gated {
                            helper.block_all(&sid);
                        }
                    }
                })?;
            *running = Some(thread);
        }
        Ok(())
    }

    /// Put `filters` in the place of those that `package` has. When that
    /// fails, it keeps the ones it has.
    fn set(&self, package: &str, filters: &[Filter]) -> io::Result<u64> {
        let number = self.requests.fetch_add(1, Ordering::SeqCst) + 1;
        let mut all = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let old = all.get(package).map(|k| &k.filters[..]).unwrap_or_default();
        let filters = self.replace(package, old, filters)?;
        all.insert(package.to_owned(), Kept { number, filters });
        Ok(number)
    }

    /// Change the filters `old` of `package` to `new`, at once: the game's
    /// connections, its Java's own ones on this computer too, are judged
    /// anew with every change, and would be cut off by half of the filters.
    /// What stays is not touched.
    fn replace(&self, package: &str, old: &[Placed], new: &[Filter]) -> io::Result<Vec<Placed>> {
        self.engine.at_once(|| {
            let mut placed: Vec<Placed> = Vec::new();
            for f in new {
                if placed.iter().any(|p| p.filter == *f) {
                    continue;
                }
                if let Some(same) = old.iter().find(|p| p.filter == *f) {
                    placed.push(same.clone());
                    continue;
                }
                let m = Match {
                    direction: Direction::Out,
                    remote: f.remote,
                    port: f.port,
                    protocol: f.protocol,
                };
                placed.push(Placed {
                    ids: self.engine.add(package, &m, f.permit, f.weight)?,
                    filter: f.clone(),
                });
            }
            for gone in old.iter().filter(|p| !new.contains(&p.filter)) {
                for id in &gone.ids {
                    self.engine.remove(*id)?;
                }
            }
            Ok(placed)
        })
    }

    /// Block everything of `package` but this computer, in the place of its
    /// filters.
    fn block_all(&self, package: &str) {
        let mut all = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(k) = all.get_mut(package) else {
            return;
        };
        match self.replace(package, &k.filters, &super::network::nothing()) {
            Ok(filters) => k.filters = filters,
            Err(e) => eprintln!("the connections of {package} are not blocked: {e}"),
        }
    }

    /// Remove the filters of `package`, unless a later request put them.
    fn clear(&self, package: &str, number: u64) {
        let mut all = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if all.get(package).is_some_and(|k| k.number == number) {
            (self.gates.lock().unwrap_or_else(PoisonError::into_inner)).remove(package);
            if let Some(k) = all.remove(package) {
                let _ = self.engine.at_once(|| {
                    for id in k.filters.iter().flat_map(|p| &p.ids) {
                        self.engine.remove(*id)?;
                    }
                    Ok(())
                });
            }
        }
    }
}

/// The SID that tells whose game the process `pid` belongs to: that of the
/// AppContainer that it runs in, or the mark in its token. `None` for any
/// other program.
pub(super) fn game_of(pid: u32) -> io::Result<Option<String>> {
    // SAFETY: a plain call; the handle is owned below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle we own.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut token: HANDLE = null_mut();
    // SAFETY: a valid process handle and out pointer.
    if unsafe { OpenProcessToken(raw(&process), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle we own.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut buf = [0u64; 16];
    let mut len = 0u32;
    // SAFETY: the buffer has the size given.
    let ok = unsafe {
        GetTokenInformation(
            raw(&token),
            TokenAppContainerSid,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTokenInformation wrote a TOKEN_APPCONTAINER_INFORMATION.
    let info = unsafe { &*(buf.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION) };
    if info.TokenAppContainer.is_null() {
        return mark_in(&token);
    }
    super::wfp::sid_text(info.TokenAppContainer)
        .map(Some)
        .ok_or_else(io::Error::last_os_error)
}

/// The mark of a game's among the SIDs that `token` is restricted to.
fn mark_in(token: &OwnedHandle) -> io::Result<Option<String>> {
    // SAFETY: a plain call on a valid handle.
    if unsafe { IsTokenRestricted(raw(token)) } == 0 {
        return Ok(None);
    }
    let sids = super::sys::token_groups(raw(token), TokenRestrictedSids)?;
    Ok((sids.sids())
        .filter_map(|s| super::wfp::sid_text(s.Sid))
        .find(|s| s.starts_with(super::MARKS)))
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
            let is_connected = ok != 0
                || io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32);
            // The next one is there before this one ends. In between, with no
            // pipe at all, the launcher would take the helper for gone.
            next = instance(sd, false).ok();
            if !is_connected {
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
fn answer(helper: &Arc<Helper>, pipe: File) {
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
            Ok(Request::Set { package, filters }) => match ferrite_game(&package) {
                Err(e) => Answer::Failed(e.to_string()),
                Ok(package) => match helper.set(&package, &filters) {
                    Ok(number) => {
                        mine = Some((package, number));
                        Answer::Done
                    }
                    Err(e) => Answer::Failed(e.to_string()),
                },
            },
            Ok(Request::Watch { package, pid }) => match (ferrite_game(&package), &mine) {
                (Ok(sid), Some((p, _))) if *p == sid => {
                    game = Some(pid);
                    Answer::Done
                }
                _ => Answer::Failed("no filters of this container to keep".into()),
            },
            Ok(Request::Gate { package, port, key }) => match (ferrite_game(&package), &mine) {
                (Ok(sid), Some((p, _))) if *p == sid => {
                    match helper.gate(&sid, Gate { port, key }) {
                        Ok(()) => Answer::Done,
                        Err(e) => Answer::Failed(e.to_string()),
                    }
                }
                _ => Answer::Failed("no filters of this container for a gate".into()),
            },
            Ok(Request::Abilities) => Answer::Abilities {
                gate: helper.divert.is_some(),
            },
            Ok(Request::Tell { package }) => match ferrite_game(&package) {
                Ok(sid) => {
                    tell_tried(helper, sid, &mut out);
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

fn tell_tried(helper: &Helper, package: String, out: &mut File) {
    let (to, from) = channel();
    helper
        .listeners
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((package.clone(), to));
    loop {
        let tried = match from.recv_timeout(Duration::from_secs(1)) {
            Ok(t) => t,
            // The game has ended once its filters are gone.
            Err(RecvTimeoutError::Timeout) => {
                let all = helper.kept.lock().unwrap_or_else(PoisonError::into_inner);
                if !all.contains_key(&package) {
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let answer = Answer::Tried {
            remote: tried.remote,
            port: tried.port,
            protocol: tried.protocol,
            allowed: tried.allowed,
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

/// The SID that tells the game named `name`, which must be one of Ferrite's.
fn ferrite_game(name: &str) -> io::Result<String> {
    if let Some(mark) = super::mark(name) {
        return Ok(mark);
    }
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
