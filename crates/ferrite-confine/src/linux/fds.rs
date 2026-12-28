//! Passing open file descriptors to another process over a UNIX socket.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// The byte that they come with.
const BYTE: u8 = b'+';

/// Room for a control message with two file descriptors, aligned.
type Control = [u64; 4];

/// Two sockets that are connected with each other.
pub fn socket_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: room for two file descriptors, which are then ours.
    unsafe {
        let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
        if libc::socketpair(libc::AF_UNIX, kind, 0, fds.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

fn size<const N: usize>() -> u32 {
    size_of::<[RawFd; N]>() as u32
}

/// A message of the byte in `iov` with room for `N` descriptors in `control`.
fn message<const N: usize>(iov: &mut libc::iovec, control: &mut Control) -> libc::msghdr {
    // SAFETY: `CMSG_SPACE` only counts; an all-zero header is a valid start.
    unsafe {
        let space = libc::CMSG_SPACE(size::<N>()) as usize;
        assert!(space <= size_of::<Control>());
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = iov;
        m.msg_iovlen = 1;
        m.msg_control = control.as_mut_ptr().cast();
        m.msg_controllen = space as _;
        m
    }
}

/// Send `fds` over `channel`, with one byte. Only makes system calls.
pub fn send<const N: usize>(channel: &impl AsRawFd, fds: [RawFd; N]) -> io::Result<()> {
    let mut byte = [BYTE];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control: Control = [0; 4];
    let m = message::<N>(&mut iov, &mut control);
    // SAFETY: `m` points to live buffers with room for the descriptors.
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&m);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(size::<N>()) as _;
        libc::CMSG_DATA(c).cast::<[RawFd; N]>().write_unaligned(fds);
        if libc::sendmsg(channel.as_raw_fd(), &m, libc::MSG_NOSIGNAL) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// What [`send`] sent. `None` when another byte arrived, and an error when
/// the other end is closed.
pub fn receive<const N: usize>(channel: &impl AsRawFd) -> io::Result<Option<[OwnedFd; N]>> {
    let mut byte = [0u8];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control: Control = [0; 4];
    let mut m = message::<N>(&mut iov, &mut control);
    // SAFETY: `m` points to live buffers; descriptors that arrive are ours.
    unsafe {
        match libc::recvmsg(channel.as_raw_fd(), &mut m, libc::MSG_CMSG_CLOEXEC) {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n if n < 0 => return Err(io::Error::last_os_error()),
            _ => {}
        }
        if byte != [BYTE] {
            return Ok(None);
        }
        let c = libc::CMSG_FIRSTHDR(&m);
        if c.is_null()
            || (*c).cmsg_level != libc::SOL_SOCKET
            || (*c).cmsg_type != libc::SCM_RIGHTS
            || (*c).cmsg_len as usize != libc::CMSG_LEN(size::<N>()) as usize
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let fds = libc::CMSG_DATA(c).cast::<[RawFd; N]>().read_unaligned();
        Ok(Some(fds.map(|fd| OwnedFd::from_raw_fd(fd))))
    }
}
