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
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{
    Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError, TrySendError, channel,
    sync_channel,
};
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
/// How much of a connection the stack holds in each direction, and once more
/// the threads that pass it on, in pieces of at most [`PIECE`].
const BUFFER: usize = 256 * 1024;
const PIECE: usize = 16 * 1024;
/// How often the stack looks whether there still is a gate.
const LOOK_FOR_GATES: Duration = Duration::from_millis(200);
/// So many packets are taken in before the stack answers.
const AT_ONCE: usize = 256;

/// Have the calling thread, which passes on what the game and its server say,
/// run as soon as there is something to pass on, also when the game keeps
/// every processor busy: it has little to do each time.
pub fn go_first() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: a plain call for this thread. Without it things only take
    // longer.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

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
    let (to_stack, events) = channel::<Event>();
    let taking = {
        let handle = handle.clone();
        let gates = gates.clone();
        let to_stack = to_stack.clone();
        std::thread::Builder::new()
            .name("game packets".into())
            .spawn(move || {
                go_first();
                let games = Games {
                    gates,
                    connections: Mutex::default(),
                    to_stack: to_stack.clone(),
                };
                take(&handle, &Arc::new(games));
                let _ = to_stack.send(Event::End);
            })?
    };
    go_first();
    let answer = |packet, taken: &Address| drop(handle.send_in(packet, taken));
    let result = Stack::new(answer, gates, to_stack).run(&events);
    handle.shutdown();
    let _ = taking.join();
    result
}

/// A packet of a game, what WinDivert said of it, and the game's container.
type Packet = (Vec<u8>, Address, String);

/// What wakes the stack. Nothing is waited for by looking again and again:
/// Windows wakes a thread that sleeps for a moment up to 16 ms later.
enum Event {
    Packet(Packet),
    /// A gate said something, or can take more again.
    Relay,
    /// No more packets come.
    End,
}

/// The games' connections, and where their packets go.
struct Games {
    gates: Gates,
    /// By their ends, with the game's container.
    connections: Mutex<HashMap<(SocketAddr, SocketAddr), String>>,
    to_stack: Sender<Event>,
}

impl Games {
    /// Hand a packet to the stack if it is of a game with a gate, or put it
    /// back. `false` when the stack is gone.
    fn hand_on(&self, handle: &Handle, packet: &[u8], addr: Address, p: &Tcp) -> bool {
        let sid = {
            let connections = self.connections.lock();
            let connections = connections.unwrap_or_else(PoisonError::into_inner);
            connections.get(&(p.from, p.to)).cloned()
        };
        match sid {
            Some(sid) => {
                let packet = (packet.to_vec(), addr, sid);
                self.to_stack.send(Event::Packet(packet)).is_ok()
            }
            // A packet that cannot go back is lost, as on a bad line.
            None => {
                let _ = handle.send(packet, &addr);
                true
            }
        }
    }

    /// Remember whose the connection is that the packet `p` begins. `false`
    /// when Windows does not know that.
    fn begins(&self, p: &Tcp, owner: Owner) -> bool {
        let mut connections = (self.connections.lock()).unwrap_or_else(PoisonError::into_inner);
        match owner {
            Owner::Container(sid) if self.has_gate(&sid) => {
                connections.insert((p.from, p.to), sid);
            }
            Owner::Container(_) | Owner::Other => drop(connections.remove(&(p.from, p.to))),
            Owner::Unknown => return false,
        }
        true
    }

    fn has_gate(&self, sid: &str) -> bool {
        let gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
        gates.contains_key(sid)
    }
}

/// Hand the packets of the games with a gate to the stack, and put back the
/// rest.
fn take(handle: &Arc<Handle>, games: &Arc<Games>) {
    let mut buf = vec![0u8; 65535];
    while let Ok((len, addr)) = handle.recv(&mut buf) {
        let packet = &buf[..len];
        // WinDivert found TCP in it. What cannot be read goes nowhere.
        let Some(p) = Tcp::read(packet) else {
            continue;
        };
        if p.opens && !games.begins(&p, owners::of(p.from, p.to)) {
            // Every other packet of this computer would wait here too.
            let (handle, games, packet) = (handle.clone(), games.clone(), packet.to_vec());
            let _ = std::thread::Builder::new().spawn(move || {
                // One that stays unknown would go around the rules if it is a
                // game's. If it is not, its program sends it again in a
                // moment.
                if games.begins(&p, owner_of(p.from, p.to)) {
                    games.hand_on(&handle, &packet, addr, &p);
                }
            });
            continue;
        }
        if !games.hand_on(handle, packet, addr, &p) {
            return;
        }
    }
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
    relay: Option<Relay>,
}

/// `answer` puts a packet into a game's connection, given what WinDivert said
/// of the game's own packets.
struct Stack<A> {
    answer: A,
    gates: Gates,
    events: Sender<Event>,
    device: Queues,
    iface: Interface,
    sockets: SocketSet<'static>,
    /// By the game's local port.
    conns: HashMap<u16, Conn>,
    started: Instant,
}

impl<A: Fn(Vec<u8>, &Address)> Stack<A> {
    fn new(answer: A, gates: Gates, events: Sender<Event>) -> Self {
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
            answer,
            gates,
            events,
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

    fn run(mut self, events: &Receiver<Event>) -> io::Result<()> {
        let mut idle_since = Instant::now();
        loop {
            // Until something has to be said again, for example.
            let now = self.now();
            let wait = (self.iface.poll_delay(now, &self.sockets))
                .map_or(LOOK_FOR_GATES, |d| LOOK_FOR_GATES.min(d.into()));
            let first = match events.recv_timeout(wait) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
            for event in first.into_iter().chain(events.try_iter().take(AT_ONCE)) {
                match event {
                    Event::Packet(packet) => self.arrived(packet),
                    Event::Relay => {}
                    Event::End => return Ok(()),
                }
            }
            let now = self.now();
            self.iface.poll(now, &mut self.device, &mut self.sockets);
            self.relay();
            let now = self.now();
            self.iface.poll(now, &mut self.device, &mut self.sockets);
            self.send_answers();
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
        // Small packets go on at once, both ways: the game and the server
        // have decided themselves whether to wait for more.
        socket.set_nagle_enabled(false);
        socket.set_ack_delay(None);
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
            // Since the last time: what it said last, such as that it broke,
            // has gone out.
            let over = socket.state() == tcp::State::Closed;
            if c.relay.is_none() && socket.state() == tcp::State::Established {
                match Relay::open(&self.gates, &c.sid, c.to, &self.events) {
                    Ok(relay) => c.relay = Some(relay),
                    Err(_) => socket.abort(),
                }
            }
            if let Some(relay) = &mut c.relay {
                relay.pass_on(socket);
            }
            let unanswered = matches!(socket.state(), tcp::State::Listen | tcp::State::SynReceived);
            if over || (unanswered && c.since.elapsed() > Duration::from_secs(30)) {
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
    fn send_answers(&mut self) {
        while let Some(packet) = self.device.tx.pop_front() {
            let Some(tcp) = Tcp::read(&packet) else {
                continue;
            };
            let Some(c) = self.conns.get(&tcp.to.port()) else {
                continue;
            };
            (self.answer)(packet, &c.addr);
        }
    }
}

/// A connection to the launcher's gate, for one of a game's. Two threads wait
/// for it, one for each way, so that the stack never has to.
struct Relay {
    link: Arc<Link>,
    /// Gone once the game has said everything.
    to_gate: Option<SyncSender<Vec<u8>>>,
    /// What there was no room for in `to_gate`.
    left: Vec<u8>,
    from_gate: Receiver<Vec<u8>>,
    /// What the game had no room for, and how much of it is passed on.
    rest: (Vec<u8>, usize),
    gate_closed: bool,
}

/// What the stack and the two threads know of a relay.
#[derive(Default)]
struct Link {
    /// Whether the connection is over, and the connection once it is made.
    stream: Mutex<(bool, Option<TcpStream>)>,
    /// It broke, other than by its end.
    failed: AtomicBool,
    /// The stack waits until the gate can take more.
    full: AtomicBool,
}

impl Relay {
    /// Connect to the launcher's gate of the game in `sid` and say that the
    /// game meant to go to `to`.
    fn open(gates: &Gates, sid: &str, to: SocketAddr, events: &Sender<Event>) -> io::Result<Self> {
        let gate = {
            let gates = gates.lock().unwrap_or_else(PoisonError::into_inner);
            gates.get(sid).cloned()
        };
        let gate = gate.ok_or_else(|| io::Error::other("no gate"))?;
        let pieces = BUFFER / PIECE;
        let (to_gate, from_game) = sync_channel(pieces);
        let (to_game, from_gate) = sync_channel(pieces);
        let link = Arc::new(Link::default());
        let ours = link.clone();
        let events = events.clone();
        std::thread::Builder::new()
            .name("to the gate".into())
            .spawn(move || {
                go_first();
                if link.carry(&gate, to, &from_game, to_game, &events).is_err() {
                    link.failed.store(true, Ordering::SeqCst);
                    let _ = events.send(Event::Relay);
                }
            })?;
        Ok(Relay {
            link: ours,
            to_gate: Some(to_gate),
            left: Vec::new(),
            from_gate,
            rest: (Vec::new(), 0),
            gate_closed: false,
        })
    }

    /// Pass on what the game and the gate said, as far as there is room.
    fn pass_on(&mut self, socket: &mut tcp::Socket) {
        if self.link.failed.load(Ordering::SeqCst) {
            socket.abort();
            return;
        }
        while let Some(to_gate) = &self.to_gate {
            if self.left.is_empty() && socket.can_recv() {
                let _ = socket.recv(|b| {
                    self.left = b[..b.len().min(PIECE)].to_vec();
                    (self.left.len(), ())
                });
            }
            if self.left.is_empty() {
                if !socket.may_recv() {
                    self.to_gate = None;
                }
                break;
            }
            if let Err(TrySendError::Full(left)) = to_gate.try_send(std::mem::take(&mut self.left))
            {
                self.link.full.store(true, Ordering::SeqCst);
                // It may have become empty before that was said.
                if let Err(TrySendError::Full(left)) = to_gate.try_send(left) {
                    self.left = left;
                    break;
                }
            }
        }
        while !self.gate_closed && socket.can_send() {
            let (piece, at) = &mut self.rest;
            if *at == piece.len() {
                match self.from_gate.try_recv() {
                    Ok(next) => (*piece, *at) = (next, 0),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.gate_closed = true;
                        socket.close();
                        break;
                    }
                }
            }
            match socket.send_slice(&piece[*at..]) {
                Ok(n) => *at += n,
                Err(_) => break,
            }
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        // Both threads wait on the connection or on a channel to here.
        let mut stream = (self.link.stream.lock()).unwrap_or_else(PoisonError::into_inner);
        stream.0 = true;
        if let Some(stream) = stream.1.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Link {
    /// Make the connection and carry what the game says to the gate, until
    /// the game has said everything. Another thread carries the answers.
    fn carry(
        self: &Arc<Self>,
        gate: &Gate,
        to: SocketAddr,
        from_game: &Receiver<Vec<u8>>,
        to_game: SyncSender<Vec<u8>>,
        events: &Sender<Event>,
    ) -> io::Result<()> {
        let mut stream = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, gate.port)),
            Duration::from_secs(2),
        )?;
        stream.set_nodelay(true)?;
        {
            let mut shared = self.stream.lock().unwrap_or_else(PoisonError::into_inner);
            if shared.0 {
                return Ok(());
            }
            shared.1 = Some(stream.try_clone()?);
        }
        stream.write_all(format!("{} {} {}\n", gate.key, to.ip(), to.port()).as_bytes())?;
        let answers = stream.try_clone()?;
        let (link, woken) = (self.clone(), events.clone());
        std::thread::Builder::new()
            .name("from the gate".into())
            .spawn(move || {
                go_first();
                if link.carry_back(answers, &to_game, &woken).is_err() {
                    link.failed.store(true, Ordering::SeqCst);
                }
                // The stack sees the end of the channel when it is woken.
                drop(to_game);
                let _ = woken.send(Event::Relay);
            })?;
        for piece in from_game {
            stream.write_all(&piece)?;
            if self.full.swap(false, Ordering::SeqCst) {
                let _ = events.send(Event::Relay);
            }
        }
        // Over already if the gate has ended it.
        let _ = stream.shutdown(Shutdown::Write);
        Ok(())
    }

    fn carry_back(
        &self,
        mut from: TcpStream,
        to_game: &SyncSender<Vec<u8>>,
        events: &Sender<Event>,
    ) -> io::Result<()> {
        let mut buffer = vec![0; PIECE];
        loop {
            let n = from.read(&mut buffer)?;
            // Nobody takes it when the game's connection is gone.
            if n == 0 || to_game.send(buffer[..n].to_vec()).is_err() {
                return Ok(());
            }
            let _ = events.send(Event::Relay);
        }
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

    /// The game's side of a connection through the stack, with a TCP of its
    /// own, as Windows has it.
    struct Game {
        device: Queues,
        iface: Interface,
        sockets: SocketSet<'static>,
        socket: SocketHandle,
        to_stack: Sender<Event>,
        from_stack: Receiver<Vec<u8>>,
        started: Instant,
    }

    impl Game {
        /// Connect to a server whose place `gate` takes.
        fn connect(gate: impl FnOnce(TcpStream) + Send + 'static) -> Game {
            let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_nodelay(true).unwrap();
                let mut line = Vec::new();
                while line.last() != Some(&b'\n') {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    line.push(byte[0]);
                }
                assert_eq!(line, b"key 192.0.2.7 25565\n");
                gate(stream);
            });
            let gates = Gates::default();
            let key = "key".to_owned();
            gates
                .lock()
                .unwrap()
                .insert("sid".into(), Gate { port, key });
            let (to_stack, events) = channel();
            let (answers, from_stack) = channel();
            let woken = to_stack.clone();
            std::thread::spawn(move || {
                let answer = move |packet, _: &Address| drop(answers.send(packet));
                Stack::new(answer, gates, woken).run(&events).unwrap();
            });

            let mut device = Queues::default();
            let config = Config::new(HardwareAddress::Ip);
            let start = smoltcp::time::Instant::from_micros(0);
            let mut iface = Interface::new(config, &mut device, start);
            let me = Ipv4Addr::new(10, 0, 0, 2);
            iface.update_ip_addrs(|a| a.push(IpCidr::new(me.into(), 24)).unwrap());
            iface.routes_mut().add_default_ipv4_route(me).unwrap();
            let buffer = || tcp::SocketBuffer::new(vec![0; 64 * 1024]);
            let mut socket = tcp::Socket::new(buffer(), buffer());
            socket.set_nagle_enabled(false);
            // As long as Windows waits before it says that something came.
            socket.set_ack_delay(Some(smoltcp::time::Duration::from_millis(40)));
            let server = (Ipv4Addr::new(192, 0, 2, 7), 25565);
            socket.connect(iface.context(), server, 50000).unwrap();
            let mut sockets = SocketSet::new(Vec::new());
            let socket = sockets.add(socket);
            Game {
                device,
                iface,
                sockets,
                socket,
                to_stack,
                from_stack,
                started: Instant::now(),
            }
        }

        /// Go on until `done` gives something.
        fn until<T>(&mut self, mut done: impl FnMut(&mut tcp::Socket) -> Option<T>) -> T {
            let begun = Instant::now();
            loop {
                assert!(begun.elapsed() < Duration::from_secs(30), "it stands still");
                if let Some(done) = done(self.sockets.get_mut(self.socket)) {
                    self.exchange();
                    return done;
                }
                self.exchange();
                if let Ok(packet) = self.from_stack.recv_timeout(Duration::from_millis(1)) {
                    self.device.rx.push_back(packet);
                    self.device.rx.extend(self.from_stack.try_iter());
                }
            }
        }

        fn exchange(&mut self) {
            let now = self.started.elapsed().as_micros() as i64;
            let now = smoltcp::time::Instant::from_micros(now);
            (self.iface).poll(now, &mut self.device, &mut self.sockets);
            for packet in self.device.tx.drain(..) {
                // SAFETY: plain C struct.
                let addr = unsafe { std::mem::zeroed() };
                let packet = (packet, addr, "sid".to_owned());
                self.to_stack.send(Event::Packet(packet)).unwrap();
            }
        }

        fn say(&mut self, what: &[u8]) {
            let mut said = 0;
            self.until(|s| {
                said += match s.can_send() {
                    true => s.send_slice(&what[said..]).unwrap(),
                    false => 0,
                };
                (said == what.len()).then_some(())
            });
        }

        fn hear(&mut self, length: usize) -> Vec<u8> {
            let mut heard = Vec::new();
            self.until(|s| {
                if s.can_recv() {
                    s.recv(|b| (b.len(), heard.extend_from_slice(b))).unwrap();
                }
                (heard.len() >= length).then_some(())
            });
            heard
        }
    }

    #[test]
    fn small_packets_do_not_wait() {
        // A server that says two things for each that it hears, one after the
        // other, as games do.
        let mut game = Game::connect(|mut gate| {
            let mut byte = [0];
            while gate.read_exact(&mut byte).is_ok() {
                gate.write_all(&byte).unwrap();
                std::thread::sleep(Duration::from_millis(1));
                gate.write_all(&byte).unwrap();
            }
        });
        let mut took = Vec::new();
        for n in 0..100 {
            // Not in step with the clock that wakes sleeping threads.
            std::thread::sleep(Duration::from_millis(n % 7));
            let asked = Instant::now();
            game.say(&[n as u8]);
            assert_eq!(game.hear(2), [n as u8; 2]);
            took.push(asked.elapsed());
        }
        took.sort();
        println!("{:?}, {:?}, {:?}", took[0], took[50], took[99]);
        assert!(took[50] < Duration::from_millis(25), "{took:?}");
    }

    #[test]
    fn everything_comes_through_until_both_have_ended() {
        let long: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
        let expected = long.clone();
        let mut game = Game::connect(move |mut gate| {
            // It reads late, so that both ways fill up.
            std::thread::sleep(Duration::from_millis(300));
            let mut said = vec![0; expected.len()];
            gate.read_exact(&mut said).unwrap();
            assert!(said == expected);
            gate.write_all(&said).unwrap();
            // The game's end comes after what it said.
            assert_eq!(gate.read(&mut [0]).unwrap(), 0);
            gate.write_all(b"bye").unwrap();
        });
        game.say(&long);
        std::thread::sleep(Duration::from_millis(300));
        assert!(game.hear(long.len()) == long);
        game.until(|s| {
            s.close();
            Some(())
        });
        assert_eq!(game.hear(3), b"bye");
        game.until(|s| (!s.may_recv()).then_some(()));
    }

    #[test]
    fn a_connection_that_the_gate_ends_ends_for_the_game() {
        let mut game = Game::connect(drop);
        game.until(|s| s.may_send().then_some(()));
        game.until(|s| (!s.may_recv()).then_some(()));
    }

    #[test]
    fn a_connection_that_breaks_at_the_gate_breaks_for_the_game() {
        // A blocked one ends so when the game has already said something.
        let mut game = Game::connect(|gate| {
            std::thread::sleep(Duration::from_millis(100));
            drop(gate);
        });
        game.say(b"hello");
        game.until(|s| (s.state() == tcp::State::Closed).then_some(()));
    }
}
