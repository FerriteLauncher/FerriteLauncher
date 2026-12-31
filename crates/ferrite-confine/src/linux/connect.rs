//! Answers the `connect` calls of a sandboxed game.
//!
//! The kernel holds each call and hands it to the runner through a seccomp
//! listener. A seccomp filter sees only the pointer to the address, and
//! another thread of the game could change what is behind it after a check.
//! So the call is never let through: the runner copies the address and the
//! socket, looks at its own copy, and connects the socket itself.
//!
//! A UNIX socket is found with `O_PATH` first. What was found is what gets
//! checked and connected to, so a link that the game swaps in between leads
//! nowhere else.
//!
//! For a watched game, [`super::network`] says where an IP connection goes,
//! and the calls that use files are held too, only to be told
//! ([`super::files`]).

use std::io;
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferrite_sandbox::{Access, LINUX_RESOLVERS, Policy};

use super::files::Files;
use super::network::{Network, Way};
use super::report::Reporter;
use crate::seccomp::{Arch, FileCall};

/// Connections that may wait for their answer at the same time. A `connect`
/// on a blocking socket can take minutes.
const MAX_WAITING: usize = 256;

/// The addresses a game may connect to.
#[derive(Debug)]
pub struct Allowed {
    /// Socket files, and directories whose sockets are all allowed.
    paths: Vec<PathBuf>,
    abstract_sockets: Vec<Vec<u8>>,
    /// The other programs are open to the game, but for the ones in this
    /// list: services that would look up names for it out of sight.
    all_but: Option<Vec<PathBuf>>,
    network: bool,
}

impl Allowed {
    /// What `policy` allows. Call it before the game starts, which could
    /// otherwise put links in the place of the paths.
    pub fn new(policy: &Policy) -> Self {
        // As with Landlock, the game may use the sockets in directories it
        // can write to: its own and those of its helpers.
        let paths = policy
            .rules
            .iter()
            .filter(|r| matches!(r.access, Access::UnixSocket | Access::ReadWrite))
            .map(|r| std::fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone()))
            .collect();
        Allowed {
            paths,
            abstract_sockets: policy
                .abstract_sockets
                .iter()
                .map(|s| s.clone().into_bytes())
                .collect(),
            all_but: (!policy.protects.files).then(|| {
                (LINUX_RESOLVERS.iter())
                    .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p)))
                    .collect()
            }),
            network: policy.has_network(),
        }
    }

    fn path(&self, real: &Path) -> bool {
        if let Some(refused) = &self.all_but {
            return !refused.iter().any(|p| p == real);
        }
        self.paths.iter().any(|p| real.starts_with(p))
    }
}

/// An address the game wants to connect to.
#[derive(Debug, PartialEq, Eq)]
enum Address<'a> {
    /// A UNIX socket file.
    Path(&'a [u8]),
    /// An abstract UNIX socket, without the leading zero byte.
    Abstract(&'a [u8]),
    /// Anything but a UNIX socket.
    Other(libc::sa_family_t),
}

/// Take apart the bytes of a `sockaddr`. `None` when the kernel would refuse
/// it too.
fn parse(bytes: &[u8]) -> Option<Address<'_>> {
    let (family, rest) = bytes.split_first_chunk::<2>()?;
    let family = libc::sa_family_t::from_ne_bytes(*family);
    if i32::from(family) != libc::AF_UNIX {
        return Some(Address::Other(family));
    }
    if bytes.len() > size_of::<libc::sockaddr_un>() {
        return None;
    }
    match rest.first()? {
        0 => Some(Address::Abstract(&rest[1..])),
        _ => {
            let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
            Some(Address::Path(&rest[..end]))
        }
    }
}

/// Who is told of what a watched game does.
pub struct Watcher {
    pub network: Arc<Network>,
    pub files: Files,
}

/// Answers calls until no process of the game is left.
pub struct Supervisor {
    listener: OwnedFd,
    allowed: Allowed,
    /// Whether the game has a file system of its own.
    own_root: bool,
    waiting: AtomicUsize,
    reporter: Arc<Reporter>,
    watcher: Option<Watcher>,
}

impl Supervisor {
    pub fn new(
        listener: OwnedFd,
        allowed: Allowed,
        own_root: bool,
        reporter: Arc<Reporter>,
        watcher: Option<Watcher>,
    ) -> Arc<Self> {
        Arc::new(Supervisor {
            listener,
            allowed,
            own_root,
            waiting: AtomicUsize::new(0),
            reporter,
            watcher,
        })
    }

    pub fn serve(self: &Arc<Self>) {
        while self.wait_for_call() {
            let Some(held) = self.receive() else {
                continue;
            };
            let call = match held {
                Held::Connect(call) => call,
                Held::File(call, file) => {
                    self.tell_of_file(&call, file);
                    self.let_through(&call);
                    continue;
                }
            };
            let socket = match self.socket(&call) {
                Ok(s) => s,
                Err(e) => {
                    self.answer(&call, Err(e));
                    continue;
                }
            };
            // Only a call on a blocking socket can take long.
            if !blocks(&socket) || self.waiting.load(Ordering::Relaxed) >= MAX_WAITING {
                self.answer(&call, self.connect(&call, &socket));
                continue;
            }
            self.waiting.fetch_add(1, Ordering::Relaxed);
            let this = self.clone();
            let started = std::thread::Builder::new().spawn(move || {
                this.answer(&call, this.connect(&call, &socket));
                this.waiting.fetch_sub(1, Ordering::Relaxed);
            });
            if started.is_err() {
                self.waiting.fetch_sub(1, Ordering::Relaxed);
                self.answer(&call, Err(errno(libc::EAGAIN)));
            }
        }
    }

    /// `false` once every process under the filter is gone.
    fn wait_for_call(&self) -> bool {
        let mut poll = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            // SAFETY: one valid `pollfd`.
            let n = unsafe { libc::poll(&mut poll, 1, -1) };
            if n > 0 {
                return poll.revents & libc::POLLIN != 0;
            }
            if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return false;
            }
        }
    }

    /// The next call. `None` when the game took it back.
    fn receive(&self) -> Option<Held> {
        // A newer kernel may write more than this crate knows of.
        let mut buffer = [0u64; 64];
        const { assert!(size_of::<libc::seccomp_notif>() <= size_of::<[u64; 64]>() / 2) };
        // SAFETY: the buffer is zeroed, as the kernel asks for, aligned, and
        // several times as large as what the kernel writes.
        let r = unsafe {
            libc::ioctl(
                self.listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_RECV,
                buffer.as_mut_ptr(),
            )
        };
        if r != 0 {
            return None;
        }
        // SAFETY: the kernel filled in the struct at the start of the buffer.
        let n = unsafe { buffer.as_ptr().cast::<libc::seccomp_notif>().read() };
        let args = n.data.args;
        let call = Call {
            id: n.id,
            thread: libc::pid_t::try_from(n.pid).ok()?,
            // The kernel looks at the low half of these two as well.
            socket: args[0] as RawFd,
            address: args[1],
            length: args[2] as libc::c_int,
        };
        let number = u32::try_from(n.data.nr).ok();
        let file = Arch::native()
            .zip(number)
            .and_then(|(arch, nr)| FileCall::of(arch, nr, &args));
        Some(match file {
            Some(file) => Held::File(call, file),
            None => Held::Connect(call),
        })
    }

    /// Tell the path of `file`, if it matters.
    fn tell_of_file(&self, call: &Call, file: FileCall) {
        let Some(watcher) = &self.watcher else {
            return;
        };
        let Some(path) = read_path(call.thread, file.path) else {
            return;
        };
        let write = match file.flags_at {
            Some(at) => {
                let mut flags = [0; 8];
                read_memory(call.thread, at, &mut flags).is_ok()
                    && crate::seccomp::opens_to_write(u64::from_ne_bytes(flags))
            }
            None => file.write,
        };
        watcher.files.used(&path, write, || {
            let from = match file.dir {
                None | Some(libc::AT_FDCWD) => "cwd".to_owned(),
                Some(fd) => format!("fd/{fd}"),
            };
            std::fs::read_link(format!("/proc/{}/{from}", call.thread)).ok()
        });
    }

    /// Whether the thread of `call` still waits, so that its id names that
    /// thread and not another one that got the same number since.
    fn still_waits(&self, call: &Call) -> io::Result<()> {
        // SAFETY: a valid pointer to the id.
        check(unsafe {
            libc::ioctl(
                self.listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_ID_VALID,
                &call.id,
            )
        })
    }

    /// A copy of the socket that `call` is about.
    fn socket(&self, call: &Call) -> io::Result<OwnedFd> {
        let process = process_of(call.thread)?;
        let socket = copy_fd(process, call.socket)?;
        self.still_waits(call)?;
        Ok(socket)
    }

    /// Do what `call` asks for, if it is allowed.
    fn connect(&self, call: &Call, socket: &OwnedFd) -> io::Result<()> {
        let length = usize::try_from(call.length).map_err(|_| errno(libc::EINVAL))?;
        let mut buffer = [0u8; size_of::<libc::sockaddr_storage>()];
        let bytes = buffer
            .get_mut(..length)
            .ok_or_else(|| errno(libc::EINVAL))?;
        read_memory(call.thread, call.address, bytes)?;
        self.still_waits(call)?;
        match parse(bytes).ok_or_else(|| errno(libc::EINVAL))? {
            // Without the network, only netlink sockets get here.
            Address::Other(family)
                if matches!(i32::from(family), libc::AF_NETLINK | libc::AF_UNSPEC) =>
            {
                connect(socket, bytes)
            }
            // What is neither IP nor netlink was refused by the filter when
            // the socket was made.
            Address::Other(_) if self.allowed.network => match (&self.watcher, ip_address(bytes)) {
                (Some(watcher), Some(to)) => connect_watched(&watcher.network, socket, to, bytes),
                _ => connect(socket, bytes),
            },
            Address::Other(_) => {
                let to = match ip_address(bytes) {
                    Some(address) => format!("a connection to {address}"),
                    None => "a network connection".to_owned(),
                };
                self.refuse(to)
            }
            Address::Abstract(name) => {
                let is_named = || self.allowed.abstract_sockets.iter().any(|a| a == name);
                if self.allowed.all_but.is_some() || is_named() {
                    connect(socket, bytes)
                } else {
                    let name = String::from_utf8_lossy(name).replace('\0', "@");
                    self.refuse(format!("a connection to the abstract socket @{name}"))
                }
            }
            Address::Path(path) => {
                let found = self.find(call, Path::new(std::ffi::OsStr::from_bytes(path)))?;
                let real = real_path(&found)?;
                if self.allowed.path(&real) {
                    connect_to_file(socket, &found)
                } else {
                    self.refuse(format!("a connection to the socket {}", real.display()))
                }
            }
        }
    }

    /// Tell the launcher, and refuse.
    fn refuse(&self, what: String) -> io::Result<()> {
        self.reporter.refused(what);
        Err(errno(libc::EACCES))
    }

    /// The file that `path` means to the thread of `call`.
    fn find(&self, call: &Call, path: &Path) -> io::Result<OwnedFd> {
        if self.own_root {
            return self.find_inside(call, path);
        }
        if path.is_absolute() {
            return open_path(None, path, 0);
        }
        let cwd = PathBuf::from(format!("/proc/{}/cwd", call.thread));
        let cwd = open_path(None, &cwd, libc::O_DIRECTORY)?;
        self.still_waits(call)?;
        open_path(Some(&cwd), path, 0)
    }

    /// The same for a game in a file system of its own. What allowed paths
    /// name there is what they name outside ([`super::bubblewrap`]), and the
    /// game cannot change it.
    fn find_inside(&self, call: &Call, path: &Path) -> io::Result<OwnedFd> {
        let of_thread = |name: &str| PathBuf::from(format!("/proc/{}/{name}", call.thread));
        let root = open_path(None, &of_thread("root"), libc::O_DIRECTORY)?;
        let path = match path.is_absolute() {
            true => path.to_owned(),
            false => std::fs::read_link(of_thread("cwd"))?.join(path),
        };
        self.still_waits(call)?;
        open_in_root(&root, &path)
    }

    fn answer(&self, call: &Call, result: io::Result<()>) {
        let error = match result {
            Ok(()) => 0,
            Err(e) => -e.raw_os_error().unwrap_or(libc::EACCES),
        };
        self.respond(call, error, 0);
    }

    /// Have the kernel do what `call` asks for.
    fn let_through(&self, call: &Call) {
        self.respond(call, 0, libc::SECCOMP_USER_NOTIF_FLAG_CONTINUE as u32);
    }

    fn respond(&self, call: &Call, error: i32, flags: u32) {
        let mut response = [0u64; 32];
        // SAFETY: the struct is plain data and fits; a newer kernel that
        // reads more finds zeroes. A call that was taken back is an error
        // that nobody has to know of.
        unsafe {
            response
                .as_mut_ptr()
                .cast::<libc::seccomp_notif_resp>()
                .write(libc::seccomp_notif_resp {
                    id: call.id,
                    val: 0,
                    error,
                    flags,
                });
            libc::ioctl(
                self.listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_SEND,
                response.as_mut_ptr(),
            );
        }
    }
}

/// A call that the kernel holds.
enum Held {
    Connect(Call),
    /// One that uses a file. Of the [`Call`], only the thread and the id
    /// count.
    File(Call, FileCall),
}

/// A `connect` that the game waits for.
#[derive(Debug, Clone, Copy)]
struct Call {
    id: u64,
    thread: libc::pid_t,
    socket: RawFd,
    address: u64,
    length: libc::c_int,
}

/// The IP address and port of a `sockaddr_in` or `sockaddr_in6`.
pub fn ip_address(bytes: &[u8]) -> Option<SocketAddr> {
    let family = libc::sa_family_t::from_ne_bytes(*bytes.first_chunk::<2>()?);
    let port = u16::from_be_bytes(*bytes.get(2..4)?.first_chunk::<2>()?);
    match i32::from(family) {
        libc::AF_INET => {
            let ip: [u8; 4] = bytes.get(4..8)?.try_into().ok()?;
            Some(SocketAddr::new(Ipv4Addr::from(ip).into(), port))
        }
        libc::AF_INET6 => {
            let ip: [u8; 16] = bytes.get(8..24)?.try_into().ok()?;
            // Java asks for IPv4 addresses in this form too, where the
            // system has IPv6: `::ffff:a.b.c.d` is told as `a.b.c.d`.
            Some(SocketAddr::new(Ipv6Addr::from(ip).to_canonical(), port))
        }
        _ => None,
    }
}

/// Connect `socket` to where the rules send a connection to `to`, whose
/// address is `bytes`.
fn connect_watched(
    network: &Network,
    socket: &OwnedFd,
    to: SocketAddr,
    bytes: &[u8],
) -> io::Result<()> {
    if socket_option(socket, libc::SO_TYPE)? != libc::SOCK_STREAM {
        return match network.udp(to) {
            true => connect(socket, bytes),
            false => Err(errno(libc::EACCES)),
        };
    }
    match network.way(to) {
        Way::To(way) if way == to => connect(socket, bytes),
        Way::To(way) => connect(socket, &address_for(socket, way)?),
        Way::Refused => Err(errno(libc::EACCES)),
        Way::ToGate(gate, expected) => {
            let done = connect(socket, &address_for(socket, gate)?);
            if let Some(from) = own_address(socket) {
                network.announce(from.port(), expected);
            }
            done
        }
    }
}

fn socket_option(socket: &OwnedFd, option: libc::c_int) -> io::Result<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut length = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: a valid pointer to a number, and its length.
    check(unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            option,
            (&raw mut value).cast(),
            &mut length,
        )
    })?;
    Ok(value)
}

/// The bytes of the address `to` for a socket of the family that `socket` is
/// of. Java's are IPv6 ones, which reach IPv4 addresses too.
fn address_for(socket: &OwnedFd, to: SocketAddr) -> io::Result<Vec<u8>> {
    let family = socket_option(socket, libc::SO_DOMAIN)?;
    let mut bytes = (family as libc::sa_family_t).to_ne_bytes().to_vec();
    bytes.extend(to.port().to_be_bytes());
    match (family, to.ip()) {
        (libc::AF_INET, std::net::IpAddr::V4(ip)) => {
            bytes.extend(ip.octets());
            bytes.extend([0; 8]);
        }
        (libc::AF_INET6, ip) => {
            let ip = match ip {
                std::net::IpAddr::V4(ip) => ip.to_ipv6_mapped(),
                std::net::IpAddr::V6(ip) => ip,
            };
            bytes.extend([0; 4]);
            bytes.extend(ip.octets());
            bytes.extend([0; 4]);
        }
        _ => return Err(errno(libc::EAFNOSUPPORT)),
    }
    Ok(bytes)
}

/// The address that `socket` has on this computer.
fn own_address(socket: &OwnedFd) -> Option<SocketAddr> {
    let mut buffer = [0u8; size_of::<libc::sockaddr_storage>()];
    let mut length = buffer.len() as libc::socklen_t;
    // SAFETY: a buffer and its length.
    check(unsafe {
        libc::getsockname(socket.as_raw_fd(), buffer.as_mut_ptr().cast(), &mut length)
    })
    .ok()?;
    ip_address(&buffer)
}

fn errno(code: libc::c_int) -> io::Error {
    io::Error::from_raw_os_error(code)
}

fn check(r: libc::c_int) -> io::Result<()> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn new_fd(r: libc::c_long) -> io::Result<OwnedFd> {
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = RawFd::try_from(r).map_err(|_| errno(libc::EBADF))?;
    // SAFETY: a new file descriptor that nobody else has.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The process that `thread` belongs to.
fn process_of(thread: libc::pid_t) -> io::Result<libc::pid_t> {
    let status = std::fs::read_to_string(format!("/proc/{thread}/status"))?;
    status
        .lines()
        .find_map(|l| l.strip_prefix("Tgid:")?.trim().parse().ok())
        .ok_or_else(|| errno(libc::ESRCH))
}

/// A file descriptor that names the process `id`.
pub fn open_process(id: u32) -> io::Result<OwnedFd> {
    // SAFETY: a plain system call with numbers.
    new_fd(unsafe { libc::syscall(libc::SYS_pidfd_open, id, 0) })
}

/// A copy of the file descriptor `fd` of `process`.
pub fn copy_fd(process: libc::pid_t, fd: RawFd) -> io::Result<OwnedFd> {
    let process = open_process(process.unsigned_abs())?;
    // SAFETY: a plain system call with numbers.
    unsafe {
        new_fd(libc::syscall(
            libc::SYS_pidfd_getfd,
            process.as_raw_fd(),
            fd,
            0,
        ))
    }
}

/// Fill `bytes` with the memory of `thread` at `address`.
fn read_memory(thread: libc::pid_t, address: u64, bytes: &mut [u8]) -> io::Result<()> {
    let local = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: address as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // SAFETY: `local` is a valid buffer; the kernel checks `remote`.
    let n = unsafe { libc::process_vm_readv(thread, &local, 1, &remote, 1, 0) };
    match usize::try_from(n) {
        Ok(n) if n == bytes.len() => Ok(()),
        Ok(_) => Err(errno(libc::EFAULT)),
        Err(_) => Err(io::Error::last_os_error()),
    }
}

/// The path at `address` in the memory of `thread`.
fn read_path(thread: libc::pid_t, address: u64) -> Option<Vec<u8>> {
    let mut path = Vec::new();
    let mut at = address;
    while path.len() < libc::PATH_MAX as usize {
        // Not past the end of a page: the next one may not be there.
        let mut part = vec![0; usize::try_from(256 - at % 256).ok()?];
        read_memory(thread, at, &mut part).ok()?;
        if let Some(end) = part.iter().position(|b| *b == 0) {
            path.extend_from_slice(&part[..end]);
            return Some(path);
        }
        at += part.len() as u64;
        path.append(&mut part);
    }
    None
}

fn open_path(dir: Option<&OwnedFd>, path: &Path, flags: libc::c_int) -> io::Result<OwnedFd> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let dir = dir.map_or(libc::AT_FDCWD, AsRawFd::as_raw_fd);
    // SAFETY: a NUL-terminated path.
    new_fd(libc::c_long::from(unsafe {
        libc::openat(dir, path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC | flags)
    }))
}

/// Open `path` with `root` as the root directory, also for the links on the
/// way.
fn open_in_root(root: &OwnedFd, path: &Path) -> io::Result<OwnedFd> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: an all-zero struct is a valid start; the path is
    // NUL-terminated.
    unsafe {
        let mut how: libc::open_how = zeroed();
        how.flags = (libc::O_PATH | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_IN_ROOT;
        new_fd(libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            path.as_ptr(),
            &how,
            size_of::<libc::open_how>(),
        ))
    }
}

/// Where the file behind `file` is, without any link in its path.
fn real_path(file: &OwnedFd) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn blocks(socket: &OwnedFd) -> bool {
    // SAFETY: a valid file descriptor.
    let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFL) };
    flags < 0 || flags & libc::O_NONBLOCK == 0
}

fn connect(socket: &OwnedFd, address: &[u8]) -> io::Result<()> {
    // SAFETY: an address and its length.
    check(unsafe {
        libc::connect(
            socket.as_raw_fd(),
            address.as_ptr().cast(),
            address.len() as libc::socklen_t,
        )
    })
}

/// Connect to the socket that was opened as `file`, whatever has its path
/// now.
fn connect_to_file(socket: &OwnedFd, file: &OwnedFd) -> io::Result<()> {
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    // SAFETY: an all-zero address is a valid start.
    let mut address: libc::sockaddr_un = unsafe { zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (to, from) in address.sun_path.iter_mut().zip(path.bytes()) {
        *to = from as libc::c_char;
    }
    // SAFETY: a valid address with a NUL-terminated path.
    check(unsafe {
        libc::connect(
            socket.as_raw_fd(),
            (&raw const address).cast(),
            size_of::<libc::sockaddr_un>() as libc::socklen_t,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(path: &[u8]) -> Vec<u8> {
        let mut v = (libc::AF_UNIX as libc::sa_family_t).to_ne_bytes().to_vec();
        v.extend(path);
        v
    }

    #[test]
    fn addresses() {
        assert_eq!(parse(&unix(b"/a/b")), Some(Address::Path(b"/a/b")));
        assert_eq!(parse(&unix(b"/a\0rest")), Some(Address::Path(b"/a")));
        // Every byte of an abstract name counts, zeroes too.
        assert_eq!(parse(&unix(b"\0x\0")), Some(Address::Abstract(b"x\0")));
        assert_eq!(parse(&unix(b"")), None);
        assert_eq!(parse(&unix(&[b'a'; 200])), None);
        assert_eq!(parse(&[1]), None);
        let ip = (libc::AF_INET as libc::sa_family_t).to_ne_bytes();
        assert_eq!(parse(&ip), Some(Address::Other(libc::AF_INET as _)));
    }

    #[test]
    fn ip_addresses_are_read() {
        // SAFETY: all-zero structs are valid.
        let (mut v4, mut v6): (libc::sockaddr_in, libc::sockaddr_in6) =
            unsafe { (zeroed(), zeroed()) };
        v4.sin_family = libc::AF_INET as _;
        v4.sin_port = 25565u16.to_be();
        v4.sin_addr.s_addr = u32::from_ne_bytes([93, 184, 216, 34]);
        v6.sin6_family = libc::AF_INET6 as _;
        v6.sin6_port = 443u16.to_be();
        v6.sin6_addr.s6_addr = Ipv6Addr::LOCALHOST.octets();
        let bytes = |p: *const u8, n: usize| unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
        let v4 = bytes((&raw const v4).cast(), size_of::<libc::sockaddr_in>());
        let v6 = bytes((&raw const v6).cast(), size_of::<libc::sockaddr_in6>());
        assert_eq!(
            ip_address(&v4),
            Some("93.184.216.34:25565".parse().unwrap())
        );
        assert_eq!(ip_address(&v6), Some("[::1]:443".parse().unwrap()));
        let mut mapped = v6.clone();
        mapped[8..24].copy_from_slice(&Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets());
        assert_eq!(ip_address(&mapped), Some("127.0.0.1:443".parse().unwrap()));
        assert_eq!(ip_address(&v4[..6]), None);
        assert_eq!(ip_address(&unix(b"/a")), None);
    }

    #[test]
    fn allowed_paths_are_whole_names() {
        let allowed = Allowed {
            paths: vec!["/run/user/1/pulse".into(), "/run/user/1/wayland-0".into()],
            abstract_sockets: vec![],
            all_but: None,
            network: true,
        };
        assert!(allowed.path(Path::new("/run/user/1/pulse/native")));
        assert!(allowed.path(Path::new("/run/user/1/wayland-0")));
        for no in ["/run/user/1/bus", "/run/user/1/wayland-01", "/run/user/1"] {
            assert!(!allowed.path(Path::new(no)), "{no}");
        }
    }
}
