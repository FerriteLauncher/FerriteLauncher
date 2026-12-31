//! The player's rules for the network, kept for one running game through
//! the network helper ([`super::helper`]): the filters before the game
//! starts, a new set when the rules change or the addresses of a name do,
//! and a line for each connection the game starts, allowed or not.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use ferrite_sandbox::Authority;
use ferrite_sandbox::access::{Attempt, Target};
use ferrite_sandbox::network::{Connection, NetworkAccess, NetworkSettings, Protocol, Verdict};

use super::helper::{self, Guard};
use super::network::{self, Filter, NotHere, UDP};
use crate::gate::{Expected, Judge};

/// How often the names of the rules are looked up again while the game runs.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// When the names were looked up less long ago, that is not done again for a
/// connection to an address that none of them had.
const FRESH: Duration = Duration::from_secs(5);
/// A connection that the game makes again is told at most this often.
const TELL_AGAIN: Duration = Duration::from_secs(5);

/// What a game's rules need before it starts.
#[derive(Debug, Clone)]
pub struct Setup {
    pub settings: NetworkSettings,
    /// The hosts file that the game's Java reads instead of asking Windows,
    /// when what no rule is about is blocked and there is no gate.
    pub hosts: Option<PathBuf>,
    /// Whether the game's TCP connections go to the gate, which sees their
    /// names and paths ([`super::stack`]).
    pub gated: bool,
    /// What the game trusts, when a rule is about a path of `https`.
    pub authority: Option<Authority>,
}

/// Check that the rules can be followed here and give what the game needs:
/// the JVM argument for the hosts file, if there is one. With `gated`,
/// every rule can.
pub fn setup(
    settings: &NetworkSettings,
    private_root: PathBuf,
    gated: bool,
    authority: Option<Authority>,
) -> Result<(Setup, Vec<String>), NotHere> {
    let hosts = match gated {
        true => None,
        // Without looking anything up: only whether the rules can be followed.
        false => network::plan_for(settings, false, &|_| Vec::new())?.hosts,
    };
    let hosts = hosts.map(|_| private_root.join("hosts"));
    let args = hosts
        .iter()
        .map(|p| format!("-Djdk.net.hosts.file={}", p.display()))
        .collect();
    let setup = Setup {
        settings: settings.clone(),
        hosts,
        gated,
        authority,
    };
    Ok((setup, args))
}

/// The rules of one running game.
pub struct Live {
    container: String,
    guard: Guard,
    settings: NetworkSettings,
    hosts: Option<PathBuf>,
    filters: Vec<Filter>,
    found: Found,
    looked_up: Option<Instant>,
    names: BTreeMap<IpAddr, Vec<String>>,
    reports: Option<File>,
    tried: HashMap<Target, Tried>,
    /// What the gate goes by, for a game with one.
    watcher: Option<Arc<Watcher>>,
}

struct Tried {
    times: u64,
    allowed: bool,
    told: Option<(u64, Instant)>,
}

/// What [`start`] gives: the state to keep with the game's process, and the
/// launcher's ends of the pipes.
pub struct Started {
    pub live: Arc<Mutex<Live>>,
    pub reports: File,
    pub control: File,
}

/// Put the filters of `setup` in place for the container `container`,
/// before the game starts. Nothing is started when that fails.
pub fn start(container: &str, setup: &Setup) -> io::Result<Started> {
    let (reports, reports_in) = pipe()?;
    let (control_out, control) = pipe()?;
    let guard = Guard::new(container, Vec::new()).map_err(|e| {
        io::Error::other(format!(
            "the network helper of the sandbox did not take the game ({e}); turn \"Network rules on Windows\" off and on again in Ferrite's settings"
        ))
    })?;
    let live = Live {
        container: container.to_owned(),
        guard,
        settings: setup.settings.clone(),
        hosts: setup.hosts.clone(),
        filters: Vec::new(),
        found: Found::default(),
        looked_up: None,
        names: BTreeMap::new(),
        reports: Some(reports_in),
        tried: HashMap::new(),
        watcher: None,
    };
    let live = Arc::new(Mutex::new(live));
    // The filters for a gate are put in place only with it.
    let gate = match setup.gated {
        true => {
            let watcher = Arc::new(Watcher {
                settings: RwLock::new(setup.settings.clone()),
                names: RwLock::default(),
                authority: setup.authority.clone(),
                client: OnceLock::new(),
                live: Arc::downgrade(&live),
            });
            let gate = watcher.clone().open_gate()?;
            lock(&live).watcher = Some(watcher);
            Some(gate)
        }
        false => None,
    };
    Live::look_up(&live)?;
    if let Some((port, key)) = gate {
        lock(&live).guard.gate(port, &key)?;
    }
    follow_orders(Arc::downgrade(&live), control_out)?;
    look_again(Arc::downgrade(&live))?;
    Ok(Started {
        live,
        reports,
        control,
    })
}

impl Live {
    /// The game is `pid`: its filters stay until it has ended, and what they
    /// block is told.
    pub fn watch(this: &Arc<Mutex<Live>>, pid: u32) -> io::Result<()> {
        let container = {
            let mut live = lock(this);
            live.guard.watch(pid)?;
            live.container.clone()
        };
        let weak = Arc::downgrade(this);
        let told = move |remote, port, protocol, allowed| {
            if let Some(live) = weak.upgrade() {
                lock(&live).tried(remote, port, protocol, allowed);
            }
        };
        // The helper is gone, and with it what looks at the game's
        // connections: the game goes too.
        let gone = move || stop_if_running(pid);
        helper::watch_tried(&container, told, gone)
    }

    /// The game has ended: tell the last counts and close the reports.
    pub fn end(&mut self) {
        let lines: Vec<String> = (self.tried.iter())
            .filter(|(_, t)| t.told.is_none_or(|(n, _)| n != t.times))
            .map(|(target, t)| line(target, t.times, t.allowed))
            .collect();
        for l in lines {
            self.tell(&l);
        }
        self.reports = None;
    }

    /// Look the names of the rules up and put the filters that follow in
    /// place. The game's connections do not wait for the names.
    fn look_up(this: &Mutex<Live>) -> io::Result<()> {
        let rules = network::rules_in(&lock(this).settings).unwrap_or_default();
        let names = network::names_in(&rules);
        let fresh: Vec<_> = names.map(|name| (name, look_up(name))).collect();
        let mut live = lock(this);
        for (name, addresses) in fresh {
            live.found.add(name, addresses);
        }
        live.looked_up = Some(Instant::now());
        live.apply()
    }

    /// Put the filters in place that follow from the rules and from what was
    /// found for their names.
    fn apply(&mut self) -> io::Result<()> {
        let found = |name: &str| self.found.of(name);
        let plan = match network::plan_for(&self.settings, self.watcher.is_some(), &found) {
            Ok(plan) => plan,
            Err(e) => {
                self.tell(&format!("the new rules are not followed: {e}"));
                return Ok(());
            }
        };
        if let Some(watcher) = &self.watcher {
            *write(&watcher.settings) = self.settings.clone();
            *write(&watcher.names) = plan.names.clone();
        }
        if let (Some(path), Some(hosts)) = (&self.hosts, &plan.hosts) {
            let mut text = network::hosts_file(hosts);
            // Java looks up the computer's own name now and then.
            if let Some(me) = std::env::var_os("COMPUTERNAME") {
                text.push_str(&format!("127.0.0.1 {}\n", me.to_string_lossy()));
            }
            std::fs::write(path, text)?;
        } else if self.hosts.is_some() && self.settings.access != NetworkAccess::Blocked {
            self.tell(
                "the game keeps looking up only the names that the rules allow until it is started again",
            );
        }
        self.names = plan.names;
        if plan.filters != self.filters {
            self.guard.set(plan.filters.clone())?;
            self.filters = plan.filters;
        }
        Ok(())
    }

    fn tried(&mut self, remote: IpAddr, port: u16, protocol: u8, allowed: bool) {
        let protocol = match protocol {
            UDP => Protocol::Udp,
            _ => Protocol::usual_for(port),
        };
        let host = (self.names.get(&remote))
            .and_then(|n| n.first().cloned())
            .unwrap_or_else(|| remote.to_string());
        let target = Target::Network {
            protocol,
            host,
            port,
            path: None,
        };
        self.told(target, allowed);
    }

    /// Tell that the game tried `target`, but not each time.
    fn told(&mut self, target: Target, allowed: bool) {
        let now = Instant::now();
        let tried = self.tried.entry(target.clone()).or_insert(Tried {
            times: 0,
            allowed,
            told: None,
        });
        // The rules may have changed since.
        if tried.allowed != allowed {
            tried.allowed = allowed;
            tried.told = None;
        }
        tried.times += 1;
        if tried
            .told
            .is_some_and(|(_, at)| now.duration_since(at) < TELL_AGAIN)
        {
            return;
        }
        tried.told = Some((tried.times, now));
        let l = line(&target, tried.times, allowed);
        self.tell(&l);
    }

    fn tell(&mut self, line: &str) {
        if let Some(out) = &mut self.reports
            && writeln!(out, "{line}").is_err()
        {
            self.reports = None;
        }
    }
}

fn line(target: &Target, times: u64, allowed: bool) -> String {
    Attempt {
        target: target.clone(),
        allowed,
        times,
    }
    .to_line()
}

/// The addresses that names had since the game started. Servers with many
/// give a few of them at a time, and the game may use one from before.
#[derive(Default)]
struct Found(BTreeMap<String, Vec<IpAddr>>);

impl Found {
    /// How many are kept of one name.
    const MOST: usize = 100;

    fn add(&mut self, name: &str, addresses: Vec<IpAddr>) {
        let all = self.0.entry(name.to_owned()).or_default();
        // Those seen last are at the end.
        all.retain(|ip| !addresses.contains(ip));
        all.extend(addresses);
        let too_many = all.len().saturating_sub(Self::MOST);
        all.drain(..too_many);
    }

    fn of(&self, name: &str) -> Vec<IpAddr> {
        self.0.get(name).cloned().unwrap_or_default()
    }
}

fn look_up(name: &str) -> Vec<IpAddr> {
    let mut found: Vec<IpAddr> = (name, 0)
        .to_socket_addrs()
        .map(|a| a.map(|a| a.ip()).collect())
        .unwrap_or_default();
    found.sort();
    found.dedup();
    found
}

/// New rules from the launcher, one line of JSON each, until it lets go.
fn follow_orders(live: Weak<Mutex<Live>>, orders: File) -> io::Result<()> {
    std::thread::Builder::new()
        .name("network rules".into())
        .spawn(move || {
            for line in BufReader::new(orders).lines() {
                let Ok(line) = line else { return };
                let Some(live) = live.upgrade() else { return };
                match serde_json::from_str::<NetworkSettings>(&line) {
                    Ok(settings) => {
                        {
                            let mut live = lock(&live);
                            // For the gate they count before the names are
                            // looked up.
                            if let Some(watcher) = &live.watcher {
                                *write(&watcher.settings) = settings.clone();
                            }
                            live.settings = settings;
                        }
                        if let Err(e) = Live::look_up(&live) {
                            lock(&live).tell(&format!("the new rules are not followed: {e}"));
                        }
                    }
                    Err(e) => lock(&live).tell(&format!("rules that could not be read: {e}")),
                }
            }
        })?;
    Ok(())
}

/// Look the names up again now and then: servers change their addresses.
fn look_again(live: Weak<Mutex<Live>>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("network names".into())
        .spawn(move || {
            loop {
                std::thread::sleep(LOOK_AGAIN);
                let Some(live) = live.upgrade() else { return };
                if lock(&live).reports.is_none() {
                    return;
                }
                let _ = Live::look_up(&live);
            }
        })?;
    Ok(())
}

fn pipe() -> io::Result<(File, File)> {
    let (read, write) = super::sys::pipe()?;
    Ok((File::from(read), File::from(write)))
}

fn lock(live: &Mutex<Live>) -> std::sync::MutexGuard<'_, Live> {
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

/// End the process `pid` if it still runs.
fn stop_if_running(pid: u32) {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };
    // SAFETY: plain calls; the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return;
        }
        if WaitForSingleObject(process, 0) == WAIT_TIMEOUT {
            TerminateProcess(process, 1);
        }
        CloseHandle(process);
    }
}

/// What the gate of a game goes by: the rules, the names that Ferrite found
/// for addresses, and where to tell what the game tried.
struct Watcher {
    settings: RwLock<NetworkSettings>,
    names: RwLock<BTreeMap<IpAddr, Vec<String>>>,
    authority: Option<Authority>,
    client: OnceLock<Arc<rustls::ClientConfig>>,
    live: Weak<Mutex<Live>>,
}

/// How long the helper may take to say where a connection was meant to go.
const HEADER_WITHIN: Duration = Duration::from_secs(5);

impl Watcher {
    /// Take the game's connections from the helper on a port of this
    /// computer: each starts with a line of the key, and the address that
    /// the game meant.
    fn open_gate(self: Arc<Self>) -> io::Result<(u16, String)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let key = new_key()?;
        let expected = key.clone();
        let weak = Arc::downgrade(&self);
        drop(self);
        std::thread::Builder::new()
            .name("gate".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Some(watcher) = weak.upgrade() else {
                        return;
                    };
                    let Ok(stream) = stream else { continue };
                    let key = expected.clone();
                    let _ = std::thread::Builder::new().spawn(move || {
                        let _ = watcher.take(stream, &key);
                    });
                }
            })?;
        Ok((port, key))
    }

    fn take(&self, mut stream: TcpStream, key: &str) -> io::Result<()> {
        stream.set_read_timeout(Some(HEADER_WITHIN))?;
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while line.len() < 200 {
            if stream.read(&mut byte)? == 0 {
                return Ok(());
            }
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
        }
        let line = String::from_utf8_lossy(&line);
        let mut parts = line.split(' ');
        if parts.next() != Some(key) {
            return Ok(());
        }
        let (Some(Ok(ip)), Some(Ok(port))) = (
            parts.next().map(str::parse::<IpAddr>),
            parts.next().map(str::parse::<u16>),
        ) else {
            return Ok(());
        };
        stream.set_read_timeout(None)?;
        self.route(stream, SocketAddr::new(ip, port))
    }

    /// Let the connection through, end it, or look at it first, as on Linux.
    fn route(&self, game: TcpStream, to: SocketAddr) -> io::Result<()> {
        let known = read(&self.names).get(&to.ip()).cloned();
        let names = known.clone().unwrap_or_else(|| vec![to.ip().to_string()]);
        let host = names.last().cloned().unwrap_or_default();
        let mut verdicts = names.iter().map(|n| self.decide(n, to.port(), None, None));
        let first = verdicts.next().unwrap_or(Verdict::Block);
        let mut verdict = match verdicts.all(|v| v == first) {
            true => first,
            false => Verdict::Depends,
        };
        // A name that Ferrite did not look up may still be in the connection.
        let about_names = {
            let settings = read(&self.settings);
            settings.access == NetworkAccess::Rules
                && (settings.rules.rules.iter()).any(|r| r.site.host.parse::<IpAddr>().is_err())
        };
        if known.is_none() && about_names {
            verdict = Verdict::Depends;
        }
        let protocol = Protocol::usual_for(to.port());
        match verdict {
            Verdict::Depends => crate::gate::pass(self, game, &Expected { to, names }),
            Verdict::Allow => {
                self.tell(protocol, &host, to.port(), None, true);
                crate::gate::tunnel(game, to, &[])
            }
            Verdict::Block => {
                self.tell(protocol, &host, to.port(), None, false);
                Ok(())
            }
        }
    }
}

impl Watcher {
    /// Look the names up again if that was not just done.
    fn look_again(&self) {
        let Some(live) = self.live.upgrade() else {
            return;
        };
        let last = lock(&live).looked_up;
        if last.is_none_or(|at| at.elapsed() > FRESH) {
            let _ = Live::look_up(&live);
        }
    }
}

impl Judge for Watcher {
    fn names(&self, expected: &Expected) -> Vec<String> {
        let ip = expected.to.ip();
        let known = || read(&self.names).get(&ip).cloned();
        let names = known().or_else(|| {
            self.look_again();
            known()
        });
        names.unwrap_or_else(|| expected.names.clone())
    }

    fn decide(
        &self,
        host: &str,
        port: u16,
        protocol: Option<Protocol>,
        path: Option<&str>,
    ) -> Verdict {
        read(&self.settings).decide(&Connection {
            host,
            port: Some(port),
            protocol,
            path,
        })
    }

    fn tell(&self, protocol: Protocol, host: &str, port: u16, path: Option<&str>, allowed: bool) {
        let target = Target::Network {
            protocol,
            host: host.to_owned(),
            port,
            path: path.map(str::to_owned),
        };
        if let Some(live) = self.live.upgrade() {
            lock(&live).told(target, allowed);
        }
    }

    fn leads_to(&self, name: &str, ip: IpAddr) -> bool {
        let anything = Connection {
            host: name,
            port: None,
            protocol: None,
            path: None,
        };
        read(&self.settings).decide(&anything) != Verdict::Block && look_up(name).contains(&ip)
    }

    fn authority(&self) -> Option<&Authority> {
        self.authority.as_ref()
    }

    fn client_config(&self) -> io::Result<Arc<rustls::ClientConfig>> {
        if let Some(config) = self.client.get() {
            return Ok(config.clone());
        }
        let config = Arc::new(crate::gate::client_config()?);
        Ok(self.client.get_or_init(|| config).clone())
    }
}

/// A key that only the helper learns.
fn new_key() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: a buffer of the length given.
    let ok = unsafe {
        windows_sys::Win32::Security::Cryptography::BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            windows_sys::Win32::Security::Cryptography::BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if ok != 0 {
        return Err(io::Error::other("no random numbers"));
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_from_before_stay() {
        let ip = |n: u8| IpAddr::from([192, 0, 2, n]);
        let mut found = Found::default();
        found.add("a", vec![ip(1), ip(2)]);
        // Nobody answered.
        found.add("a", vec![]);
        found.add("a", vec![ip(3), ip(1)]);
        assert_eq!(found.of("a"), [ip(2), ip(3), ip(1)]);
        assert!(found.of("b").is_empty());
        found.add("a", (100..200).map(ip).collect());
        assert_eq!(found.of("a").len(), Found::MOST);
        assert!(!found.of("a").contains(&ip(1)));
    }
}
