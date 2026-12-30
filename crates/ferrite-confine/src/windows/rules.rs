//! The player's rules for the network, kept for one running game through
//! the network helper ([`super::helper`]): the filters before the game
//! starts, a new set when the rules change or the addresses of a name do,
//! and a line for each connection the game starts, allowed or not.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use ferrite_sandbox::access::{Attempt, Target};
use ferrite_sandbox::network::{NetworkRules, Protocol};

use super::helper::{self, Guard};
use super::network::{self, Filter, NotHere, UDP};

/// How often the names of the rules are looked up again while the game runs.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// A connection that the game makes again is told at most this often.
const TELL_AGAIN: Duration = Duration::from_secs(5);

/// What a game's rules need before it starts.
#[derive(Debug, Clone)]
pub struct Setup {
    pub rules: NetworkRules,
    /// The hosts file that the game's Java reads instead of asking Windows,
    /// when what no rule is about is blocked.
    pub hosts: Option<PathBuf>,
}

/// Check that the rules can be followed here and give what the game needs:
/// the JVM argument for the hosts file, if there is one.
pub fn setup(rules: &NetworkRules, private_root: PathBuf) -> Result<(Setup, Vec<String>), NotHere> {
    // Without looking anything up: only whether the rules can be followed.
    let plan = network::plan(rules, &|_| Vec::new())?;
    let hosts = plan.hosts.map(|_| private_root.join("hosts"));
    let args = hosts
        .iter()
        .map(|p| format!("-Djdk.net.hosts.file={}", p.display()))
        .collect();
    Ok((
        Setup {
            rules: rules.clone(),
            hosts,
        },
        args,
    ))
}

/// The rules of one running game.
pub struct Live {
    container: String,
    guard: Guard,
    rules: NetworkRules,
    hosts: Option<PathBuf>,
    filters: Vec<Filter>,
    names: BTreeMap<IpAddr, Vec<String>>,
    reports: Option<File>,
    tried: HashMap<Target, Tried>,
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
            "the network helper of the sandbox did not answer ({e}); turn it on again in Ferrite's settings"
        ))
    })?;
    let mut live = Live {
        container: container.to_owned(),
        guard,
        rules: setup.rules.clone(),
        hosts: setup.hosts.clone(),
        filters: Vec::new(),
        names: BTreeMap::new(),
        reports: Some(reports_in),
        tried: HashMap::new(),
    };
    live.apply()?;
    let live = Arc::new(Mutex::new(live));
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
        helper::watch_tried(&container, move |remote, port, protocol, allowed| {
            if let Some(live) = weak.upgrade() {
                lock(&live).tried(remote, port, protocol, allowed);
            }
        })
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

    /// Look the names up again and put the filters that follow in place.
    fn apply(&mut self) -> io::Result<()> {
        let plan = match network::plan(&self.rules, &look_up) {
            Ok(plan) => plan,
            Err(e) => {
                self.tell(&format!("the new rules are not followed: {e}"));
                return Ok(());
            }
        };
        if let (Some(path), Some(hosts)) = (&self.hosts, &plan.hosts) {
            let mut text = network::hosts_file(hosts);
            // Java looks up the computer's own name now and then.
            if let Some(me) = std::env::var_os("COMPUTERNAME") {
                text.push_str(&format!("127.0.0.1 {}\n", me.to_string_lossy()));
            }
            std::fs::write(path, text)?;
        } else if self.hosts.is_some() {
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
        let protocol = match (protocol, port) {
            (UDP, _) => Protocol::Udp,
            (_, 443) => Protocol::Https,
            (_, 80) => Protocol::Http,
            _ => Protocol::Tcp,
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
                let mut live = lock(&live);
                match serde_json::from_str::<NetworkRules>(&line) {
                    Ok(rules) => {
                        live.rules = rules;
                        if let Err(e) = live.apply() {
                            live.tell(&format!("the new rules are not followed: {e}"));
                        }
                    }
                    Err(e) => live.tell(&format!("rules that could not be read: {e}")),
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
                let mut live = lock(&live);
                if live.reports.is_none() {
                    return;
                }
                let _ = live.apply();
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
