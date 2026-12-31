//! Decides where a watched game may connect to, and how.
//!
//! [`super::connect`] asks for the way of each connection ([`Network::way`]).
//! Most go straight to where they were meant. One that the rules cannot
//! decide by its address goes to the gate ([`super::gate`]), and questions
//! about names go to [`super::names`]. Both listen on ports of this computer
//! that only the connections that the runner makes get through.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use ferrite_sandbox::access::Target;
use ferrite_sandbox::network::{Connection, NetworkSettings, Protocol, Verdict};
use ferrite_sandbox::{Authority, Watch};

use super::names::Names;
use super::report::Reporter;
use crate::gate::{self, Expected, Judge};

/// The port on which names are looked up.
const NAMES_PORT: u16 = 53;
/// The runner tells of a connection right after it has made it.
const ANNOUNCED_WITHIN: Duration = Duration::from_secs(5);

pub struct Network {
    settings: RwLock<NetworkSettings>,
    direct: Vec<SocketAddr>,
    authority: Option<Authority>,
    names: Names,
    reporter: Arc<Reporter>,
    /// Where the gate and the names are.
    gate: SocketAddr,
    lookups: SocketAddr,
    /// What comes to the gate, by the port it comes from.
    expected: Mutex<HashMap<u16, Expected>>,
    announced: Condvar,
    client: OnceLock<Arc<rustls::ClientConfig>>,
}

/// Where a connection goes.
#[derive(Debug, PartialEq, Eq)]
pub enum Way {
    To(SocketAddr),
    /// To the gate, which has to know what it was meant for:
    /// [`Network::announce`].
    ToGate(SocketAddr, Expected),
    Refused,
}

impl PartialEq for Expected {
    fn eq(&self, other: &Self) -> bool {
        (self.to, &self.names) == (other.to, &other.names)
    }
}
impl Eq for Expected {}

impl Network {
    pub fn start(watch: &Watch, reporter: Arc<Reporter>) -> io::Result<Arc<Self>> {
        let listen = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0));
        let (gate, lookups) = (listen()?, listen()?);
        let network = Arc::new(Network {
            settings: RwLock::new(watch.network.clone()),
            direct: watch.direct.clone(),
            authority: watch.authority.clone(),
            names: Names::default(),
            reporter,
            gate: gate.local_addr()?,
            lookups: lookups.local_addr()?,
            expected: Mutex::default(),
            announced: Condvar::new(),
            client: OnceLock::new(),
        });
        answer(gate, network.clone(), |network, stream| {
            let from = stream.peer_addr()?.port();
            match network.expected_from(from) {
                Some(expected) => gate::pass(network, stream, &expected),
                None => Ok(()),
            }
        })?;
        answer(lookups, network.clone(), |network, stream| {
            let blocked = |name: &str| !network.may_reach(name);
            network.names.serve(stream, &blocked)
        })?;
        Ok(network)
    }

    /// Go by other settings from now on. Connections that are open stay.
    pub fn change(&self, settings: NetworkSettings) {
        *(self.settings.write()).unwrap_or_else(PoisonError::into_inner) = settings;
    }

    pub fn decide(
        &self,
        host: &str,
        port: u16,
        protocol: Option<Protocol>,
        path: Option<&str>,
    ) -> Verdict {
        self.ask(&Connection {
            host,
            port: Some(port),
            protocol,
            path,
        })
    }

    fn ask(&self, connection: &Connection<'_>) -> Verdict {
        let settings = (self.settings.read()).unwrap_or_else(PoisonError::into_inner);
        settings.decide(connection)
    }

    /// Whether something at `host` may be allowed.
    fn may_reach(&self, host: &str) -> bool {
        let anything = Connection {
            host,
            port: None,
            protocol: None,
            path: None,
        };
        self.ask(&anything) != Verdict::Block
    }

    /// Whether `name` leads to `ip`. A name that is blocked is not looked up.
    pub fn leads_to(&self, name: &str, ip: IpAddr) -> bool {
        self.may_reach(name) && (self.names.look_up(name)).is_ok_and(|found| found.contains(&ip))
    }

    pub fn authority(&self) -> Option<&Authority> {
        self.authority.as_ref()
    }

    pub fn client_config(&self) -> io::Result<Arc<rustls::ClientConfig>> {
        if let Some(config) = self.client.get() {
            return Ok(config.clone());
        }
        let config = Arc::new(gate::client_config()?);
        Ok(self.client.get_or_init(|| config).clone())
    }

    pub fn tell(
        &self,
        protocol: Protocol,
        host: &str,
        port: u16,
        path: Option<&str>,
        allowed: bool,
    ) {
        let target = Target::Network {
            protocol,
            host: host.to_owned(),
            port,
            path: path.map(str::to_owned),
        };
        self.reporter.tried(target, allowed);
    }

    /// The way of a TCP connection to `to`.
    pub fn way(&self, to: SocketAddr) -> Way {
        if self.direct.contains(&to) {
            return Way::To(to);
        }
        if to.port() == NAMES_PORT {
            return Way::To(self.lookups);
        }
        // The game has no business there by itself.
        if to == self.gate {
            return Way::Refused;
        }
        let Some((to, names)) = self.meant(to) else {
            return Way::Refused;
        };
        let host = names.last().cloned().unwrap_or_default();
        let protocol = Protocol::usual_for(to.port());
        match self.verdict(to, &names) {
            Verdict::Depends => Way::ToGate(self.gate, Expected { to, names }),
            verdict => {
                let allowed = verdict == Verdict::Allow;
                self.tell(protocol, &host, to.port(), None, allowed);
                match allowed {
                    true => Way::To(to),
                    false => Way::Refused,
                }
            }
        }
    }

    /// Whether a UDP socket may be connected to `to`. Most programs send
    /// without that, which nobody here sees.
    pub fn udp(&self, to: SocketAddr) -> bool {
        // Names, and a way to find this computer's own address.
        if to.port() == NAMES_PORT || to.port() == 0 {
            return true;
        }
        let Some((to, names)) = self.meant(to) else {
            return false;
        };
        let allowed = self.verdict(to, &names) != Verdict::Block;
        let host = names.last().cloned().unwrap_or_default();
        self.tell(Protocol::Udp, &host, to.port(), None, allowed);
        allowed
    }

    /// The real address and the names behind the one that the game has.
    /// `None`, and told, when that one leads nowhere.
    fn meant(&self, to: SocketAddr) -> Option<(SocketAddr, Vec<String>)> {
        let ip = to.ip();
        if let Some(name) = self.names.blocked_name(ip) {
            // Allowed since the game asked for it.
            let found = match self.may_reach(&name) {
                true => self.names.look_up(&name).unwrap_or_default(),
                false => Vec::new(),
            };
            let first = found.iter().find(|ip| ip.is_ipv4()).or(found.first());
            let Some(ip) = first else {
                let protocol = Protocol::usual_for(to.port());
                self.tell(protocol, &name, to.port(), None, false);
                return None;
            };
            return Some((SocketAddr::new(*ip, to.port()), vec![name]));
        }
        let is_named = |host: &str| {
            let settings = (self.settings.read()).unwrap_or_else(PoisonError::into_inner);
            (settings.rules.rules.iter()).any(|r| r.site.is_about_host(host))
        };
        let names = match is_named(&ip.to_string()) {
            true => Vec::new(),
            false => self.names.of(ip, &is_named),
        };
        Some((
            to,
            match names.is_empty() {
                true => vec![ip.to_string()],
                false => names,
            },
        ))
    }

    fn verdict(&self, to: SocketAddr, names: &[String]) -> Verdict {
        let mut verdicts = names.iter().map(|n| self.decide(n, to.port(), None, None));
        let first = verdicts.next().unwrap_or(Verdict::Block);
        match verdicts.all(|v| v == first) {
            true => first,
            false => Verdict::Depends,
        }
    }

    /// Tell the gate what the connection from `port` is meant for.
    pub fn announce(&self, port: u16, expected: Expected) {
        let mut all = self.expected.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert(port, expected);
        self.announced.notify_all();
    }

    fn expected_from(&self, port: u16) -> Option<Expected> {
        let all = self.expected.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut all, _) = self
            .announced
            .wait_timeout_while(all, ANNOUNCED_WITHIN, |all| !all.contains_key(&port))
            .unwrap_or_else(PoisonError::into_inner);
        all.remove(&port)
    }
}

/// Answer each connection to `listener` in a thread of its own.
fn answer(
    listener: TcpListener,
    network: Arc<Network>,
    answer: fn(&Network, TcpStream) -> io::Result<()>,
) -> io::Result<()> {
    std::thread::Builder::new().spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Out of files, for example: that passes.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let network = network.clone();
            // What fails here fails for the game too, which tells it.
            let _ = std::thread::Builder::new().spawn(move || answer(&network, stream));
        }
    })?;
    Ok(())
}

impl Judge for Network {
    fn decide(
        &self,
        host: &str,
        port: u16,
        protocol: Option<Protocol>,
        path: Option<&str>,
    ) -> Verdict {
        Network::decide(self, host, port, protocol, path)
    }

    fn tell(&self, protocol: Protocol, host: &str, port: u16, path: Option<&str>, allowed: bool) {
        Network::tell(self, protocol, host, port, path, allowed);
    }

    fn leads_to(&self, name: &str, ip: IpAddr) -> bool {
        Network::leads_to(self, name, ip)
    }

    fn authority(&self) -> Option<&Authority> {
        Network::authority(self)
    }

    fn client_config(&self) -> io::Result<Arc<rustls::ClientConfig>> {
        Network::client_config(self)
    }
}
