//! Whose a TCP connection is, asked of Windows while its first packet is
//! held back.
//!
//! WinDivert also tells which program starts a connection, but on another
//! handle than the packets: that may come after the packet, and what it said
//! of the port before may be about another program. A game's packet that went
//! its own way for that would go around the rules. The connection itself is in
//! the table of Windows before its first packet leaves.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
    MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use super::helper::game_of;

/// The process of Windows itself, and the idle one, which own connections
/// too (file shares), but have no token to look at.
const SYSTEM: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// A game, or a program that it started: the SID of its AppContainer or
    /// its mark.
    Game(String),
    /// Any other program.
    Other,
    /// Nobody has such a connection (any more), or Windows does not say
    /// what its program is.
    Unknown,
}

/// Whose the connection from `local` to `remote` is.
pub fn of(local: SocketAddr, remote: SocketAddr) -> Owner {
    match process_of(local, remote) {
        Ok(Some(pid)) if pid <= SYSTEM => Owner::Other,
        Ok(Some(pid)) => match game_of(pid) {
            Ok(Some(sid)) => Owner::Game(sid),
            Ok(None) => Owner::Other,
            Err(_) => Owner::Unknown,
        },
        _ => Owner::Unknown,
    }
}

fn process_of(local: SocketAddr, remote: SocketAddr) -> io::Result<Option<u32>> {
    let is_it = |l: SocketAddr, r: SocketAddr| l == local && r == remote;
    if local.is_ipv4() {
        let table = table(AF_INET.into())?;
        // SAFETY: `table` starts with a MIB_TCPTABLE_OWNER_PID.
        let rows: &[MIB_TCPROW_OWNER_PID] = unsafe {
            let head = table.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
            std::slice::from_raw_parts(
                (&raw const (*head).table).cast(),
                (*head).dwNumEntries as usize,
            )
        };
        return Ok(rows
            .iter()
            .find(|r| {
                is_it(
                    end(v4(r.dwLocalAddr), r.dwLocalPort),
                    end(v4(r.dwRemoteAddr), r.dwRemotePort),
                )
            })
            .map(|r| r.dwOwningPid));
    }
    let table = table(AF_INET6.into())?;
    // SAFETY: `table` starts with a MIB_TCP6TABLE_OWNER_PID.
    let rows: &[MIB_TCP6ROW_OWNER_PID] = unsafe {
        let head = table.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>();
        std::slice::from_raw_parts(
            (&raw const (*head).table).cast(),
            (*head).dwNumEntries as usize,
        )
    };
    Ok(rows
        .iter()
        .find(|r| {
            is_it(
                end(Ipv6Addr::from(r.ucLocalAddr).into(), r.dwLocalPort),
                end(Ipv6Addr::from(r.ucRemoteAddr).into(), r.dwRemotePort),
            )
        })
        .map(|r| r.dwOwningPid))
}

/// The connections of one family, as Windows writes them.
fn table(family: u32) -> io::Result<Vec<u64>> {
    let mut table: Vec<u64> = vec![0; 4096];
    loop {
        let mut size = (table.len() * 8) as u32;
        // SAFETY: the buffer has the size given.
        let code = unsafe {
            GetExtendedTcpTable(
                table.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        match code {
            NO_ERROR => return Ok(table),
            // More may come until the next call.
            ERROR_INSUFFICIENT_BUFFER => table.resize(size as usize / 8 + 1024, 0),
            e => return Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
}

fn v4(address: u32) -> IpAddr {
    // In the order of the network.
    Ipv4Addr::from(address.to_ne_bytes()).into()
}

fn end(ip: IpAddr, port: u32) -> SocketAddr {
    // The lower half, in the order of the network.
    SocketAddr::new(ip, u16::from_be(port as u16))
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use super::*;

    #[test]
    fn a_connection_is_found_with_its_program() {
        for ip in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(ip).unwrap();
            let there = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (local, remote) = (there.local_addr().unwrap(), there.peer_addr().unwrap());
            let me = std::process::id();
            assert_eq!(process_of(local, remote).unwrap(), Some(me), "{ip}");
            assert_eq!(of(local, remote), Owner::Other);
            let mut other = remote;
            other.set_port(1);
            assert_eq!(of(local, other), Owner::Unknown);
        }
    }

    /// Those that cannot be looked at lose their connections while a game
    /// with rules runs. The helper is the system, and sees more than this
    /// test.
    #[test]
    fn it_is_known_of_what_can_be_looked_at() {
        assert_eq!(game_of(std::process::id()).unwrap(), None);
        assert!(game_of(u32::MAX).is_err());
    }
}
