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

/// How long a new connection waits for WinDivert to say whose it is.
const OWNER_WITHIN: Duration = Duration::from_millis(50);
/// How much of a connection is held in each direction.
const BUFFER: usize = 256 * 1024;

/// Where the connections of one game go: the launcher's gate.
#[derive(Debug, Clone)]
pub struct Gate {
    pub port: u16,
    /// Sent first on each connection, so that the gate knows it is ours.
    pub key: String,
}

/// Which program each local TCP port is of, as far as WinDivert said:
/// the SID of its AppContainer, or `None` for any other program.
pub type Owners = Arc<Mutex<HashMap<u16, Option<String>>>>;
/// The gates, by the SID of their game's container.
pub type Gates = Arc<Mutex<HashMap<String, Gate>>>;

/// Run the stack while there is a gate: start it with [`run`] in a thread of
/// its own when the first one comes.
pub fn run(library: Arc<Library>, owners: Owners, gates: Gates) -> io::Result<()> {
    let handle = Arc::new(library.open("outbound and tcp and not loopback", 0, 0)?);
    let (to_stack, packets) = channel::<Packet>();
    let taking = {
        let handle = handle.clone();
        let gates = gates.clone();
        std::thread::Builder::new()
            .name("game packets".into())
            .spawn(move || take(&handle, &owners, &gates, &to_stack))?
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
fn take(handle: &Handle, owners: &Owners, gates: &Gates, to_stack: &Sender<Packet>) {
    let mut buf = vec![0u8; 65535];
    while let Ok((len, addr)) = handle.recv(&mut buf) {
        let packet = &buf[..len];
        let game = local_port(packet).and_then(|(port, syn)| {
            let owner = owner_of(owners, port, syn)?;
            let gates = gates.lock().unwrap_or_else(PoisonError::into_inner);
            gates.contains_key(&owner).then_some(owner)
        });
        match game {
            Some(sid) => {
                if to_stack.send((packet.to_vec(), addr, sid)).is_err() {
                    return;
                }
            }
            // A packet that cannot go back is lost, as on a bad line.
            None => drop(handle.send(packet, &addr)),
        }
    }
}

fn owner_of(owners: &Owners, port: u16, syn: bool) -> Option<String> {
    let deadline = Instant::now() + OWNER_WITHIN;
    loop {
        if let Some(owner) = owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&port)
        {
            return owner.clone();
        }
        // WinDivert tells of a connection before its first packet, but on
        // another handle; a moment may pass.
        if !syn || Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The local port of a TCP packet, and whether it opens a connection.
fn local_port(packet: &[u8]) -> Option<(u16, bool)> {
    let tcp = tcp_part(packet)?;
    let port = u16::from_be_bytes([tcp[0], tcp[1]]);
    let syn = tcp[13] & 0x12 == 0x02;
    Some((port, syn))
}

/// The TCP header of an IPv4 or IPv6 packet (without extension headers).
fn tcp_part(packet: &[u8]) -> Option<&[u8]> {
    let tcp = match packet.first()? >> 4 {
        4 => packet.get(usize::from(packet[0] & 0xf) * 4..)?,
        6 if packet.get(6) == Some(&6) => packet.get(40..)?,
        _ => return None,
    };
    (tcp.len() >= 20).then_some(tcp)
}

/// Where a packet goes and from which port: `(destination, source port,
/// destination port)`.
fn ends(packet: &[u8]) -> Option<(IpAddr, u16, u16)> {
    let tcp = tcp_part(packet)?;
    let to = match packet[0] >> 4 {
        4 => IpAddr::from(<[u8; 4]>::try_from(&packet[16..20]).ok()?),
        _ => IpAddr::from(<[u8; 16]>::try_from(&packet[24..40]).ok()?),
    };
    let from_port = u16::from_be_bytes([tcp[0], tcp[1]]);
    let to_port = u16::from_be_bytes([tcp[2], tcp[3]]);
    Some((to, from_port, to_port))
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
        let Some((to, port, to_port)) = ends(&packet) else {
            return;
        };
        let syn = local_port(&packet).is_some_and(|(_, syn)| syn);
        let known = self.conns.get_mut(&port).is_some_and(|c| {
            c.addr = addr;
            true
        });
        if syn && !known {
            let mut socket = tcp::Socket::new(
                tcp::SocketBuffer::new(vec![0; BUFFER]),
                tcp::SocketBuffer::new(vec![0; BUFFER]),
            );
            let listen = IpListenEndpoint {
                addr: Some(to.into()),
                port: to_port,
            };
            if socket.listen(listen).is_err() {
                return;
            }
            let socket = self.sockets.add(socket);
            let conn = Conn {
                socket,
                addr,
                sid,
                since: Instant::now(),
                to: SocketAddr::new(to, to_port),
                relay: None,
                to_gate: Vec::new(),
                gate_closed: false,
                game_closed: false,
            };
            self.conns.insert(port, conn);
        }
        self.device.rx.push_back(packet);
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
            let Some((_, _, to_port)) = ends(&packet) else {
                continue;
            };
            let Some(c) = self.conns.get(&to_port) else {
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
