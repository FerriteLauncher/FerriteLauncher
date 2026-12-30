//! WinDivert (<https://reqrypt.org/windivert.html>), a signed driver with a
//! library, which the network helper uses to see the connections that the
//! games make. Ferrite ships `WinDivert.dll` and `WinDivert64.sys` of
//! version 2.2.2 next to its programs; the helper copies them to its own
//! folder, which only administrators can change, after checking that they
//! are those files, and loads them only from there. The driver is loaded by
//! the first handle, and stays until the helper is removed or Windows ends.

use std::ffi::{CString, c_void};
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;
use std::sync::Arc;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};

/// The files and their SHA-256, of the x64 build of WinDivert 2.2.2-A.
pub const FILES: [(&str, &str); 2] = [
    (
        "WinDivert.dll",
        "c1e060ee19444a259b2162f8af0f3fe8c4428a1c6f694dce20de194ac8d7d9a2",
    ),
    (
        "WinDivert64.sys",
        "8da085332782708d8767bcace5327a6ec7283c17cfb85e40b03cd2323a90ddc2",
    ),
];

const LAYER_NETWORK: u32 = 0;
const LAYER_SOCKET: u32 = 3;
const FLAG_SNIFF: u64 = 0x1;
const FLAG_RECV_ONLY: u64 = 0x4;
const EVENT_CONNECT: u32 = 4;

/// `WINDIVERT_ADDRESS`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Address {
    timestamp: i64,
    /// Layer (8 bits), event (8), sniffed, outbound, loopback, impostor,
    /// IPv6, and checksum flags.
    bits: u32,
    reserved: u32,
    data: [u8; 64],
}

type Open = unsafe extern "C" fn(*const u8, u32, i16, u64) -> HANDLE;
type Recv = unsafe extern "C" fn(HANDLE, *mut c_void, u32, *mut u32, *mut Address) -> i32;
type Close = unsafe extern "C" fn(HANDLE) -> i32;
type SendFn = unsafe extern "C" fn(HANDLE, *const c_void, u32, *mut u32, *const Address) -> i32;
type Sums = unsafe extern "C" fn(*mut c_void, u32, *mut Address, u64) -> i32;
type Shutdown = unsafe extern "C" fn(HANDLE, u32) -> i32;

/// The library, loaded from one folder.
pub struct Library {
    open: Open,
    recv: Recv,
    close: Close,
    send: SendFn,
    sums: Sums,
    shutdown: Shutdown,
}

impl Library {
    /// Load `WinDivert.dll` from `dir`, and nowhere else.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let path: Vec<u16> = (dir.join(FILES[0].0).to_string_lossy())
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: a NUL-terminated absolute path; with the altered search
        // path, what it needs comes from its own folder or the system.
        let lib = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        };
        if lib.is_null() {
            return Err(io::Error::last_os_error());
        }
        let get = |name: &str| {
            let c = CString::new(name).expect("no NUL");
            // SAFETY: a loaded library and a NUL-terminated name.
            unsafe { GetProcAddress(lib, c.as_ptr().cast()) }
                .ok_or_else(|| io::Error::other(format!("WinDivert.dll has no {name}")))
        };
        // SAFETY: the signatures of WinDivert 2.2 (windivert.h); the library
        // stays loaded for the life of the process.
        unsafe {
            Ok(Library {
                open: std::mem::transmute::<unsafe extern "system" fn() -> isize, Open>(get(
                    "WinDivertOpen",
                )?),
                recv: std::mem::transmute::<unsafe extern "system" fn() -> isize, Recv>(get(
                    "WinDivertRecv",
                )?),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, Close>(get(
                    "WinDivertClose",
                )?),
                send: std::mem::transmute::<unsafe extern "system" fn() -> isize, SendFn>(get(
                    "WinDivertSend",
                )?),
                sums: std::mem::transmute::<unsafe extern "system" fn() -> isize, Sums>(get(
                    "WinDivertHelperCalcChecksums",
                )?),
                shutdown: std::mem::transmute::<unsafe extern "system" fn() -> isize, Shutdown>(
                    get("WinDivertShutdown")?,
                ),
            })
        }
    }

    /// A handle that takes the packets that `filter` matches at the network
    /// layer: they are held back until they are sent again.
    pub fn open(self: &Arc<Self>, filter: &str, priority: i16, flags: u64) -> io::Result<Handle> {
        let c = CString::new(filter).map_err(io::Error::other)?;
        // SAFETY: a NUL-terminated filter.
        let handle = unsafe { (self.open)(c.as_ptr().cast(), LAYER_NETWORK, priority, flags) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle {
            library: self.clone(),
            handle: handle as usize,
        })
    }

    /// Call `told` for every connection that a program on this computer
    /// starts to another one (TCP, and UDP sockets that are connected), from
    /// the calling thread, until the handle fails. Only watches: nothing is
    /// held back.
    pub fn watch_connections(&self, mut told: impl FnMut(Connect)) -> io::Result<()> {
        let filter = CString::new("event == CONNECT and not loopback").expect("no NUL");
        // SAFETY: a NUL-terminated filter.
        let handle = unsafe {
            (self.open)(
                filter.as_ptr().cast(),
                LAYER_SOCKET,
                0,
                FLAG_SNIFF | FLAG_RECV_ONLY,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        loop {
            // SAFETY: plain C struct.
            let mut addr: Address = unsafe { std::mem::zeroed() };
            let mut len = 0u32;
            // SAFETY: a valid handle and out pointers; no packet at this layer.
            let ok = unsafe { (self.recv)(handle, std::ptr::null_mut(), 0, &mut len, &mut addr) };
            if ok == 0 {
                let e = io::Error::last_os_error();
                // SAFETY: our handle.
                unsafe { (self.close)(handle) };
                return Err(e);
            }
            if (addr.bits >> 8) & 0xff == EVENT_CONNECT {
                told(Connect::from(&addr));
            }
        }
    }
}

/// An open handle at the network layer.
pub struct Handle {
    library: Arc<Library>,
    handle: usize,
}

impl Handle {
    fn raw(&self) -> HANDLE {
        self.handle as HANDLE
    }

    /// The next packet, into `buf`.
    pub fn recv(&self, buf: &mut [u8]) -> io::Result<(usize, Address)> {
        // SAFETY: plain C struct.
        let mut addr: Address = unsafe { std::mem::zeroed() };
        let mut len = 0u32;
        // SAFETY: a valid handle, buffer and out pointers.
        let ok = unsafe {
            (self.library.recv)(
                self.raw(),
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut len,
                &mut addr,
            )
        };
        match ok {
            0 => Err(io::Error::last_os_error()),
            _ => Ok((len as usize, addr)),
        }
    }

    /// Send a packet on its way, as it was taken.
    pub fn send(&self, packet: &[u8], addr: &Address) -> io::Result<()> {
        let mut sent = 0;
        // SAFETY: a valid handle, packet and address.
        let ok = unsafe {
            (self.library.send)(
                self.raw(),
                packet.as_ptr().cast(),
                packet.len() as u32,
                &mut sent,
                addr,
            )
        };
        match ok {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    /// Send `packet` in, to the program that sent the packet of `taken`, as
    /// if it came from the network; its checksums are made here.
    pub fn send_in(&self, mut packet: Vec<u8>, taken: &Address) -> io::Result<()> {
        let mut addr = *taken;
        // Not outbound.
        addr.bits &= !(1 << 17);
        // SAFETY: a packet of its own length and a valid address.
        unsafe {
            (self.library.sums)(
                packet.as_mut_ptr().cast(),
                packet.len() as u32,
                &mut addr,
                0,
            )
        };
        self.send(&packet, &addr)
    }

    /// Have `recv` fail once what is queued is read.
    pub fn shutdown(&self) {
        // SAFETY: a valid handle; WINDIVERT_SHUTDOWN_BOTH.
        unsafe { (self.library.shutdown)(self.raw(), 3) };
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        unsafe { (self.library.close)(self.raw()) };
    }
}

// SAFETY: WinDivert's handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

/// A connection that a program starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connect {
    pub pid: u32,
    pub local_port: u16,
    pub remote: IpAddr,
    pub port: u16,
    pub protocol: u8,
}

impl From<&Address> for Connect {
    fn from(a: &Address) -> Self {
        let d = &a.data;
        let u32_at = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        // `WINDIVERT_DATA_SOCKET`: two ids, the process, the local and the
        // remote address (four words, the lowest first), ports, protocol.
        let words = [u32_at(36), u32_at(40), u32_at(44), u32_at(48)];
        Connect {
            pid: u32_at(16),
            local_port: u16::from_le_bytes([d[52], d[53]]),
            remote: remote(words),
            port: u16::from_le_bytes([d[54], d[55]]),
            protocol: d[56],
        }
    }
}

/// An address as WinDivert gives it: IPv6, IPv4 mapped into it.
fn remote(words: [u32; 4]) -> IpAddr {
    let value = (u128::from(words[3]) << 96)
        | (u128::from(words[2]) << 64)
        | (u128::from(words[1]) << 32)
        | u128::from(words[0]);
    Ipv6Addr::from(value).to_canonical()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_as_windivert_writes_them() {
        assert_eq!(
            remote([0x0100_0001, 0xffff, 0, 0]),
            "1.0.0.1".parse::<IpAddr>().unwrap()
        );
        let v6: Ipv6Addr = "2606:4700::1111".parse().unwrap();
        let n = u128::from(v6);
        let words = [
            n as u32,
            (n >> 32) as u32,
            (n >> 64) as u32,
            (n >> 96) as u32,
        ];
        assert_eq!(remote(words), IpAddr::V6(v6));
    }
}
