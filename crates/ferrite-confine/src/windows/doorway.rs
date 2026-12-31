//! A way for a sandboxed game to reach the launcher on Windows.
//!
//! An AppContainer cannot connect to ports of other programs on its
//! computer, and only an administrator can change that. But it can connect
//! to ports that a program in the same container listens on, and it can
//! open a named pipe whose access list names the container. So the
//! launcher starts itself in the game's container as a *doorway*: it
//! listens on ports of `127.0.0.1` for the game, and brings each
//! connection through a named pipe to a [`PipeServer`] of the launcher.
//!
//! The doorway ends when the launcher closes its input or ends it.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName;
use windows_sys::Win32::Security::{FreeSid, PSID, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::CreateEventW;

use super::{Grant, Prepared, READ_RIGHTS, container_name};

/// The argument that makes the launcher a doorway (see [`run_if_asked`]).
const ASKED: &str = "--ferrite-doorway";
/// Connections brought at the same time; more wait.
const CONNECTIONS: usize = 64;
/// How long the launcher waits for the doorway to say its ports.
const PATIENCE: Duration = Duration::from_secs(15);

/// One port that the doorway listens on, and the pipe that its connections
/// are brought to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// 0 for any free port.
    pub port: u16,
    /// The name of the pipe, without `\\.\pipe\`.
    pub pipe: String,
}

/// A doorway in the container of a game directory, until it is dropped.
pub struct Doorway {
    process: super::sys::Process,
    /// Closing it ends the doorway, also when the launcher ends.
    _input: Option<File>,
    ports: Vec<Option<u16>>,
}

impl Doorway {
    /// The port of each route, in their order: `None` where its port was
    /// taken by another program.
    pub fn ports(&self) -> &[Option<u16>] {
        &self.ports
    }
}

impl Drop for Doorway {
    fn drop(&mut self) {
        let _ = self.process.kill();
    }
}

/// Start `program` (the launcher itself, whose `main` calls
/// [`crate::run_if_asked`]) as the doorway of the game in `game_dir`.
pub fn open(game_dir: &Path, program: &Path, routes: &[Route]) -> io::Result<Doorway> {
    let prepared = Prepared {
        name: container_name(game_dir),
        // Its own container's ports need no capability.
        contained: true,
        network: false,
        grants: vec![Grant {
            path: program.to_path_buf(),
            rights: READ_RIGHTS,
            required: true,
        }],
        home: None,
    };
    let mut args = vec![ASKED.to_owned()];
    args.extend(routes.iter().map(|r| format!("{}={}", r.port, r.pipe)));
    // Winsock does not start without the first ones, and Windows does not
    // start a program in a container without the folders of the user.
    let names = [
        "SystemRoot",
        "SystemDrive",
        "windir",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
    ];
    let env: Vec<(String, String)> = names
        .iter()
        .filter_map(|k| Some(((*k).to_owned(), std::env::var(k).ok()?)))
        .collect();
    let child = super::sys::spawn(&prepared, program, &args, game_dir, &env, true)
        .map_err(|e| io::Error::new(e.kind(), format!("the doorway into the sandbox: {e}")))?;
    let mut process = child.process;
    let (said, told) = std::sync::mpsc::channel();
    let stdout = child.stdout;
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = said.send(line);
    });
    let ports = told
        .recv_timeout(PATIENCE)
        .ok()
        .and_then(|line| parse_ports(&line, routes.len()));
    let Some(ports) = ports else {
        let _ = process.kill();
        let mut why = String::new();
        let _ = BufReader::new(child.stderr).read_to_string(&mut why);
        return Err(io::Error::other(format!(
            "the doorway into the sandbox did not start: {}",
            why.trim()
        )));
    };
    Ok(Doorway {
        process,
        _input: child.stdin,
        ports,
    })
}

/// `ports 1234 0` as one port for each of `count` routes, 0 for none.
fn parse_ports(line: &str, count: usize) -> Option<Vec<Option<u16>>> {
    let ports: Vec<Option<u16>> = line
        .trim()
        .strip_prefix("ports")?
        .split_whitespace()
        .map(|p| p.parse::<u16>().ok().map(|p| (p != 0).then_some(p)))
        .collect::<Option<_>>()?;
    (ports.len() == count).then_some(ports)
}

/// Be the doorway if this program was started as one; then the process
/// ends here.
pub fn run_if_asked() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some(ASKED) {
        return;
    }
    let code = match run(&args[1..]) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    };
    std::process::exit(code);
}

fn run(routes: &[String]) -> io::Result<()> {
    let mut listeners = Vec::new();
    let mut ports = Vec::new();
    for route in routes {
        let (port, pipe) = route
            .split_once('=')
            .ok_or_else(|| io::Error::other(format!("not a route: {route}")))?;
        let port: u16 = port.parse().map_err(io::Error::other)?;
        match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
            Ok(listener) => {
                ports.push(listener.local_addr()?.port());
                listeners.push((listener, pipe_path(pipe)));
            }
            // Another program has it, as Realms' port can be.
            Err(_) if port != 0 => ports.push(0),
            Err(e) => return Err(e),
        }
    }
    let line: Vec<String> = ports.iter().map(u16::to_string).collect();
    let mut out = io::stdout().lock();
    writeln!(out, "ports {}", line.join(" "))?;
    out.flush()?;
    drop(out);
    let busy = Arc::new(AtomicUsize::new(0));
    for (listener, pipe) in listeners {
        let busy = busy.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                while busy.load(Ordering::SeqCst) >= CONNECTIONS {
                    std::thread::sleep(Duration::from_millis(20));
                }
                busy.fetch_add(1, Ordering::SeqCst);
                let (pipe, busy) = (pipe.clone(), busy.clone());
                std::thread::spawn(move || {
                    let _ = bring(stream, &pipe);
                    busy.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
    }
    // Until the launcher closes the input, or ends.
    let mut rest = Vec::new();
    let _ = io::stdin().lock().read_to_end(&mut rest);
    Ok(())
}

fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// Carry `stream` both ways through a new connection to `pipe`.
fn bring(stream: TcpStream, pipe: &str) -> io::Result<()> {
    let pipe = Arc::new(Overlapped::connect(pipe)?);
    let to_pipe = {
        let (mut from, pipe) = (stream.try_clone()?, pipe.clone());
        std::thread::spawn(move || -> io::Result<()> {
            let mut buf = [0u8; 16 * 1024];
            loop {
                let n = from.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                pipe.write_all(&buf[..n])?;
            }
        })
    };
    let mut to = stream;
    let mut buf = [0u8; 16 * 1024];
    let back = loop {
        match pipe.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                if let Err(e) = to.write_all(&buf[..n]) {
                    break Err(e);
                }
            }
            Err(e) => break Err(e),
        }
    };
    let _ = to.shutdown(Shutdown::Both);
    let _ = to_pipe.join();
    back
}

/// A pipe opened for overlapped I/O, so that one thread can read while
/// another writes (a handle without it does one thing at a time).
struct Overlapped(OwnedHandle);

impl Overlapped {
    fn connect(path: &str) -> io::Result<Self> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        for _ in 0..50 {
            // SAFETY: a NUL-terminated name; no template. Identification
            // only: the launcher may not act as this process.
            let h = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                // SAFETY: a new handle we own.
                return Ok(Self(unsafe { OwnedHandle::from_raw_handle(h) }));
            }
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) {
                return Err(e);
            }
            // SAFETY: a NUL-terminated name.
            unsafe { WaitNamedPipeW(wide.as_ptr(), 200) };
        }
        Err(io::Error::other(
            "the launcher does not take the connection",
        ))
    }

    fn handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    /// Wait for one overlapped read or write that `start` began.
    fn finish(&self, start: impl FnOnce(&mut OVERLAPPED) -> i32) -> io::Result<usize> {
        // SAFETY: a manual-reset event, not signalled, without a name.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new handle we own.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        // SAFETY: plain C struct.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = event.as_raw_handle();
        if start(&mut ov) == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(e);
            }
        }
        let mut done = 0u32;
        // SAFETY: `ov` stays alive until the operation is over, which this
        // waits for.
        if unsafe { GetOverlappedResult(self.handle(), &ov, &mut done, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(done as usize)
    }

    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let ptr = buf.as_mut_ptr();
        // SAFETY: the buffer outlives the operation, which `finish` waits for.
        let got = self.finish(|ov| unsafe { ReadFile(self.handle(), ptr, len, null_mut(), ov) });
        match got {
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            other => other,
        }
    }

    fn write_all(&self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            let ptr = buf.as_ptr();
            // SAFETY: as in `read`.
            let n =
                self.finish(|ov| unsafe { WriteFile(self.handle(), ptr, len, null_mut(), ov) })?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            buf = &buf[n..];
        }
        Ok(())
    }
}

// SAFETY: a pipe handle may be used from any thread, and each operation has
// an OVERLAPPED of its own.
unsafe impl Send for Overlapped {}
unsafe impl Sync for Overlapped {}

/// Takes the connections that a doorway brings, until it is dropped. Only
/// this user and the container of one game directory may open the pipe.
pub struct PipeServer {
    path: String,
    stop: Arc<AtomicBool>,
    accepting: Option<JoinHandle<()>>,
}

impl PipeServer {
    /// Create the pipe `name` for the container of `game_dir`, and give
    /// each connection to `serve` in a thread of its own. When `serve`
    /// returns, what it wrote is read before the connection closes.
    pub fn start(
        name: &str,
        game_dir: &Path,
        serve: impl Fn(&mut File) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let path = pipe_path(name);
        let sid = container_sid_string(&container_name(game_dir))?;
        // Protected: nothing inherited. System, the owner (this user) and the
        // game's container; nobody else.
        let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;OW)(A;;GRGW;;;{sid})");
        let descriptor = Descriptor::from_sddl(&sddl)?;
        let first = create_instance(&path, &descriptor, true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let serve = Arc::new(serve);
        let accept_path = path.clone();
        let accepting = std::thread::Builder::new()
            .name("doorway pipe".into())
            .spawn(move || {
                let mut next = Some(first);
                while !stopping.load(Ordering::SeqCst) {
                    let instance = match next.take() {
                        Some(i) => i,
                        None => match create_instance(&accept_path, &descriptor, false) {
                            Ok(i) => i,
                            Err(_) => {
                                std::thread::sleep(Duration::from_millis(50));
                                continue;
                            }
                        },
                    };
                    // SAFETY: a valid pipe handle; blocking, no OVERLAPPED.
                    let ok = unsafe { ConnectNamedPipe(instance.as_raw_handle(), null_mut()) };
                    if ok == 0
                        && io::Error::last_os_error().raw_os_error()
                            != Some(ERROR_PIPE_CONNECTED as i32)
                    {
                        continue;
                    }
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    let serve = serve.clone();
                    let _ = std::thread::Builder::new()
                        .name("doorway connection".into())
                        .spawn(move || {
                            let mut file = File::from(instance);
                            serve(&mut file);
                            // Wait until the doorway has read all of it.
                            let _ = file.sync_all();
                        });
                }
            })?;
        Ok(Self {
            path,
            stop,
            accepting: Some(accepting),
        })
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread that waits for a connection.
        let woken = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.path)
            .is_ok();
        if let Some(thread) = self.accepting.take().filter(|_| woken) {
            let _ = thread.join();
        }
    }
}

fn create_instance(path: &str, descriptor: &Descriptor, first: bool) -> io::Result<OwnedHandle> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let mut mode = PIPE_ACCESS_DUPLEX;
    if first {
        // Fails if another program made a pipe of this name first.
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: a NUL-terminated name and a valid security descriptor.
    let h = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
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

/// A security descriptor made from SDDL.
struct Descriptor(*mut core::ffi::c_void);

// SAFETY: it is only read after it was made.
unsafe impl Send for Descriptor {}

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let mut sd = null_mut();
        // SAFETY: NUL-terminated SDDL, revision 1, a valid out pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                1,
                &mut sd,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sd))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated with LocalAlloc by the conversion.
        unsafe { LocalFree(self.0) };
    }
}

/// The SID of the container `name` as text (`S-1-15-2-...`).
pub(crate) fn container_sid_string(name: &str) -> io::Result<String> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut sid: PSID = null_mut();
    // SAFETY: a NUL-terminated name and a valid out pointer.
    let hr = unsafe { DeriveAppContainerSidFromAppContainerName(wide.as_ptr(), &mut sid) };
    if hr < 0 {
        return Err(io::Error::other(format!(
            "Windows error {:#010x}",
            hr as u32
        )));
    }
    let mut text: *mut u16 = null_mut();
    // SAFETY: a valid SID and out pointer.
    let ok = unsafe { ConvertSidToStringSidW(sid, &mut text) };
    // SAFETY: allocated by the derivation.
    unsafe { FreeSid(sid) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut len = 0;
    // SAFETY: a NUL-terminated string from the conversion.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters were just read.
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    // SAFETY: allocated with LocalAlloc by the conversion.
    unsafe { LocalFree(text.cast()) };
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_as_the_doorway_says_them() {
        assert_eq!(
            parse_ports("ports 1234 0\n", 2),
            Some(vec![Some(1234), None])
        );
        assert_eq!(parse_ports("ports 1234\n", 2), None);
        assert_eq!(parse_ports("nothing", 1), None);
    }
}
