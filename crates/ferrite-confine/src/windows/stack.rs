//! The network helper's own TCP stack (smoltcp), into which the games'
//! connections go, as in mitmproxy: WinDivert takes each packet that a game
//! with a gate sends, the stack answers in the server's place, and each
//! connection is passed on to the launcher's gate on this computer
//! (`127.0.0.1`), which decides and makes the real connection. No port is
//! opened to the network and the firewall is not changed.
//!
//! The packets of every other program are put back unchanged at once.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Checksum, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpListenEndpoint};

use super::divert::{Address, Handle, Library};
use super::owners::{self, Owner};

/// How long the first packet of a connection waits for Windows to know whose
/// it is.
const OWNER_WITHIN: Duration = Duration::from_millis(20);
/// How much of a connection is held in each direction.
const BUFFER: usize = 256 * 1024;

/// Where the connections of one game go: the launcher's gate.
#[derive(Debug, Clone)]
pub struct Gate {
    pub port: u16,
    /// Sent first on each connection, so that the gate knows it is ours.
    pub key: String,
}

/// The gates, by the SID of their game's container.
pub type Gates = Arc<Mutex<HashMap<String, Gate>>>;

/// Run the stack while there is a gate: start it with [`run`] in a thread of
/// its own when the first one comes.
pub fn run(library: Arc<Library>, gates: Gates) -> io::Result<()> {
    let handle = Arc::new(library.open("outbound and tcp and not loopback", 0, 0)?);
    let (to_stack, packets) = channel::<Packet>();
    let taking = {
        let handle = handle.clone();
        let gates = gates.clone();
        std::thread::Builder::new()
            .name("game packets".into())
            .spawn(move || take(&handle, &gates, &to_stack))?
    };
    let result = Stack::new(&handle, gates).run(&packets);
    handle.shutdown();
    let _ = taking.join();
    result
}

/// A packet of a game, what WinDivert said of it, and the game's container.
type Packet = (Vec<u8>, Address, String);

/// Hand the packets of the games with a gate to the stack, and put back the
/// rest.
fn take(handle: &Handle, gates: &Gates, to_stack: &Sender<Packet>) {
    let mut buf = vec![0u8; 65535];
    // The games' connections, with the game's container.
    let mut games: HashMap<(SocketAddr, SocketAddr), String> = HashMap::new();
    while let Ok((len, addr)) = handle.recv(&mut buf) {
        let packet = &buf[..len];
        // WinDivert found TCP in it. What cannot be read goes nowhere.
        let Some(p) = Tcp::read(packet) else {
            continue;
        };
        let ends = (p.from, p.to);
        if p.opens {
            match owner_of(p.from, p.to) {
                Owner::Container(sid) if has_gate(gates, &sid) => drop(games.insert(ends, sid)),
                Owner::Container(_) | Owner::Other => drop(games.remove(&ends)),
                // It would go around the rules if it is a game's. If it is
                // not, its program sends it again in a moment.
                Owner::Unknown => continue,
            }
        }
        match games.get(&ends) {
            Some(sid) => {
                if to_stack.send((packet.to_vec(), addr, sid.clone())).is_err() {
                    return;
                }
            }
            // A packet that cannot go back is lost, as on a bad line.
            None => drop(handle.send(packet, &addr)),
        }
    }
}

fn has_gate(gates: &Gates, sid: &str) -> bool {
    let gates = gates.lock().unwrap_or_else(PoisonError::into_inner);
    gates.contains_key(sid)
}

fn owner_of(local: SocketAddr, remote: SocketAddr) -> Owner {
    let deadline = Instant::now() + OWNER_WITHIN;
    loop {
        match owners::of(local, remote) {
            Owner::Unknown if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
            }
            owner => return owner,
        }
    }
}

/// What the headers of a TCP packet say.
#[derive(Debug, PartialEq, Eq)]
struct Tcp {
    from: SocketAddr,
    to: SocketAddr,
    /// It is the first one of a connection.
    opens: bool,
}

impl Tcp {
    fn read(packet: &[u8]) -> Option<Self> {
        fn ip<const N: usize>(packet: &[u8], at: usize) -> Option<IpAddr>
        where
            IpAddr: From<[u8; N]>,
        {
            let bytes: [u8; N] = packet.get(at..at + N)?.try_into().ok()?;
            Some(bytes.into())
        }
        let (from, to, tcp) = match packet.first()? >> 4 {
            4 => (
                ip::<4>(packet, 12)?,
                ip::<4>(packet, 16)?,
                packet.get(usize::from(packet[0] & 0xf) * 4..)?,
            ),
            6 => (
                ip::<16>(packet, 8)?,
                ip::<16>(packet, 24)?,
                packet.get(after_the_extensions(packet)?..)?,
            ),
            _ => return None,
        };
        if tcp.len() < 20 {
            return None;
        }
        let port = |at: usize| u16::from_be_bytes([tcp[at], tcp[at + 1]]);
        Some(Tcp {
            from: SocketAddr::new(from, port(0)),
            to: SocketAddr::new(to, port(2)),
            // SYN without ACK.
            opens: tcp[13] & 0x12 == 0x02,
        })
    }
}

/// Where TCP begins in a packet of IPv6, after the headers that a program can
/// have put before it.
fn after_the_extensions(packet: &[u8]) -> Option<usize> {
    let (mut next, mut at) = (*packet.get(6)?, 40);
    loop {
        let length = usize::from(*packet.get(at + 1)?);
        let skip = match next {
            6 => return Some(at),
            // Options for each hop and for the end, and routing.
            0 | 43 | 60 => (length + 1) * 8,
            // The first fragment.
            44 => 8,
            _ => return None,
        };
        next = packet[at];
        at += skip;
    }
}

/// One connection of a game.
struct Conn {
    socket: SocketHandle,
    /// What WinDivert said of the game's packets: where to put the answers.
    addr: Address,
    sid: String,
    since: Instant,
    /// Where the game meant to go.
    to: SocketAddr,
    relay: Option<TcpStream>,
    /// Read from the game, not yet passed on.
    to_gate: Vec<u8>,
    gate_closed: bool,
    game_closed: bool,
}

struct Stack<'a> {
    handle: &'a Handle,
    gates: Gates,
    device: Queues,
    iface: Interface,
    sockets: SocketSet<'static>,
    /// By the game's local port.
    conns: HashMap<u16, Conn>,
    started: Instant,
}

impl<'a> Stack<'a> {
    fn new(handle: &'a Handle, gates: Gates) -> Self {
        let started = Instant::now();
        let mut device = Queues::default();
        let mut iface = Interface::new(
            Config::new(HardwareAddress::Ip),
            &mut device,
            smoltcp::time::Instant::from_micros(0),
        );
        // It answers for every address, as if it were the server.
        iface.set_any_ip(true);
        let v4 = Ipv4Addr::new(192, 0, 2, 1);
        let v6 = Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 1);
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(v4), 32));
            let _ = a.push(IpCidr::new(IpAddress::Ipv6(v6), 128));
        });
        let _ = iface.routes_mut().add_default_ipv4_route(v4);
        let _ = iface.routes_mut().add_default_ipv6_route(v6);
        Stack {
            handle,
            gates,
            device,
            iface,
            sockets: SocketSet::new(Vec::new()),
            conns: HashMap::new(),
            started,
        }
    }

    fn now(&self) -> smoltcp::time::Instant {
        smoltcp::time::Instant::from_micros(self.started.elapsed().as_micros() as i64)
    }

    fn run(mut self, packets: &Receiver<Packet>) -> io::Result<()> {
        let mut idle_since = Instant::now();
        loop {
            let wait = match self.conns.is_empty() {
                true => Duration::from_millis(200),
                false => Duration::from_millis(2),
            };
            match packets.recv_timeout(wait) {
                Ok(packet) => {
                    self.arrived(packet);
                    while let Ok(packet) = packets.try_recv() {
                        self.arrived(packet);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            let now = self.now();
            self.iface.poll(now, &mut self.device, &mut self.sockets);
            self.relay();
            let now = self.now();
            self.iface.poll(now, &mut self.device, &mut self.sockets);
            self.answer();
            // Without gates and connections, the packets go their own way again.
            let no_gates = self
                .gates
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty();
            if !(no_gates && self.conns.is_empty()) {
                idle_since = Instant::now();
            } else if idle_since.elapsed() > Duration::from_secs(1) {
                return Ok(());
            }
        }
    }

    /// A packet of a game.
    fn arrived(&mut self, (packet, addr, sid): Packet) {
        let Some(tcp) = Tcp::read(&packet) else {
            return;
        };
        let port = tcp.from.port();
        if tcp.opens {
            // The same packet again, or a new connection from a port that an
            // ended one had?
            let waits = self.conns.get(&port).is_some_and(|c| {
                let state = self.sockets.get::<tcp::Socket>(c.socket).state();
                c.to == tcp.to && matches!(state, tcp::State::Listen | tcp::State::SynReceived)
            });
            if !waits && !self.listen(tcp.to, port, addr, sid) {
                return;
            }
        }
        if let Some(c) = self.conns.get_mut(&port) {
            c.addr = addr;
        }
        self.device.rx.push_back(packet);
    }

    /// Be the server `to` for the connection from `port`.
    fn listen(&mut self, to: SocketAddr, port: u16, addr: Address, sid: String) -> bool {
        if let Some(old) = self.conns.remove(&port) {
            self.sockets.remove(old.socket);
        }
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; BUFFER]),
            tcp::SocketBuffer::new(vec![0; BUFFER]),
        );
        let listen = IpListenEndpoint {
            addr: Some(to.ip().into()),
            port: to.port(),
        };
        if socket.listen(listen).is_err() {
            return false;
        }
        let conn = Conn {
            socket: self.sockets.add(socket),
            addr,
            sid,
            since: Instant::now(),
            to,
            relay: None,
            to_gate: Vec::new(),
            gate_closed: false,
            game_closed: false,
        };
        self.conns.insert(port, conn);
        true
    }

    /// Pass what was said on, both ways, and open the way to the gate for new
    /// connections.
    fn relay(&mut self) {
        let mut done = Vec::new();
        for (port, c) in &mut self.conns {
            let socket = self.sockets.get_mut::<tcp::Socket>(c.socket);
            if c.relay.is_none() && socket.state() == tcp::State::Established {
                match open_relay(&self.gates, c) {
                    Ok(relay) => c.relay = Some(relay),
                    Err(_) => socket.abort(),
                }
            }
            if let Some(mut relay) = c.relay.take() {
                pass_on(socket, &mut relay, c);
                c.relay = Some(relay);
            }
            let unanswered = matches!(socket.state(), tcp::State::Listen | tcp::State::SynReceived);
            if socket.state() == tcp::State::Closed
                || (unanswered && c.since.elapsed() > Duration::from_secs(30))
            {
                done.push(*port);
            }
        }
        for port in done {
            if let Some(c) = self.conns.remove(&port) {
                self.sockets.remove(c.socket);
            }
        }
    }

    /// Put what the stack says into the game's connections.
    fn answer(&mut self) {
        while let Some(packet) = self.device.tx.pop_front() {
            let Some(tcp) = Tcp::read(&packet) else {
                continue;
            };
            let Some(c) = self.conns.get(&tcp.to.port()) else {
                continue;
            };
            let _ = self.handle.send_in(packet, &c.addr);
        }
    }
}

/// Connect to the launcher's gate of the game and say where the game meant
/// to go.
fn open_relay(gates: &Gates, c: &Conn) -> io::Result<TcpStream> {
    let gate = {
        let gates = gates.lock().unwrap_or_else(PoisonError::into_inner);
        gates.get(&c.sid).cloned()
    };
    let gate = gate.ok_or_else(|| io::Error::other("no gate"))?;
    let mut relay = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, gate.port)),
        Duration::from_secs(2),
    )?;
    relay.set_nodelay(true)?;
    writeln!(relay, "{} {} {}", gate.key, c.to.ip(), c.to.port())?;
    relay.set_nonblocking(true)?;
    Ok(relay)
}

fn pass_on(socket: &mut tcp::Socket, relay: &mut TcpStream, c: &mut Conn) {
    // From the game.
    if c.to_gate.len() < BUFFER && socket.can_recv() {
        let _ = socket.recv(|b| {
            c.to_gate.extend_from_slice(b);
            (b.len(), ())
        });
    }
    if !c.to_gate.is_empty() {
        match relay.write(&c.to_gate) {
            Ok(n) => drop(c.to_gate.drain(..n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => socket.abort(),
        }
    }
    if !c.game_closed && !socket.may_recv() && c.to_gate.is_empty() {
        c.game_closed = true;
        let _ = relay.shutdown(std::net::Shutdown::Write);
    }
    // To the game.
    let mut chunk = [0u8; 16 * 1024];
    while !c.gate_closed && socket.can_send() {
        let room = socket.send_capacity() - socket.send_queue();
        let want = room.min(chunk.len());
        let n = match relay.read(&mut chunk[..want]) {
            Ok(0) => {
                c.gate_closed = true;
                socket.close();
                break;
            }
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(_) => {
                socket.abort();
                break;
            }
        };
        let _ = socket.send_slice(&chunk[..n]);
    }
}

/// The stack's side of WinDivert: packets in and out.
#[derive(Default)]
struct Queues {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}

struct Rx(Vec<u8>);
struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0u8; len];
        let r = f(&mut b);
        self.0.push_back(b);
        r
    }
}

impl Device for Queues {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: smoltcp::time::Instant) -> Option<(Rx, Tx<'_>)> {
        let p = self.rx.pop_front()?;
        Some((Rx(p), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: smoltcp::time::Instant) -> Option<Tx<'_>> {
        Some(Tx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = 1500;
        // What the game sends may wait for the network card to sum it up;
        // what the stack sends is summed by WinDivert's helper.
        c.checksum.ipv4 = Checksum::None;
        c.checksum.tcp = Checksum::None;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A TCP header from port 5 to port 443 with `flags`.
    fn tcp(flags: u8) -> Vec<u8> {
        let mut tcp = vec![0u8; 20];
        tcp[1] = 5;
        tcp[2..4].copy_from_slice(&443u16.to_be_bytes());
        tcp[13] = flags;
        tcp
    }

    #[test]
    fn the_ends_of_a_connection_are_read() {
        let mut packet = vec![0u8; 24];
        packet[0] = 0x46;
        packet[12..16].copy_from_slice(&[10, 0, 0, 1]);
        packet[16..20].copy_from_slice(&[1, 1, 1, 1]);
        packet.extend(tcp(0x02));
        let expected = Tcp {
            from: "10.0.0.1:5".parse().unwrap(),
            to: "1.1.1.1:443".parse().unwrap(),
            opens: true,
        };
        assert_eq!(Tcp::read(&packet), Some(expected));
        assert_eq!(Tcp::read(&packet[..30]), None);
    }

    #[test]
    fn headers_before_tcp_do_not_hide_it() {
        let mut packet = vec![0u8; 40];
        packet[0] = 0x60;
        // Options for the end, 16 bytes, then TCP.
        packet[6] = 60;
        packet[23] = 1;
        packet[39] = 2;
        packet.extend([6, 1]);
        packet.extend([0; 14]);
        packet.extend(tcp(0x12));
        let expected = Tcp {
            from: "[::1]:5".parse().unwrap(),
            to: "[::2]:443".parse().unwrap(),
            opens: false,
        };
        assert_eq!(Tcp::read(&packet), Some(expected));
        packet[40] = 17;
        assert_eq!(Tcp::read(&packet), None);
    }
}
