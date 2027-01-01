//! The player's rules for the network as filters of the Windows Filtering
//! Platform for one game's container ([`super::wfp`]).
//!
//! Windows looks up names for the game in a service of its own, out of
//! Ferrite's sight, and the filters see only addresses. So the launcher
//! looks up the names of the rules itself:
//!
//! - When what no rule is about is blocked, the game gets a hosts file
//!   (`-Djdk.net.hosts.file`) with only the allowed names and the addresses
//!   found for them, and the filters let only those addresses through. That
//!   is followed as on Linux.
//! - When the rest is allowed, the addresses found for a blocked name are
//!   blocked. A server that gives the game other addresses than it gave
//!   Ferrite gets through.
//!
//! Rules about all names below one (`*.example.com`) and about paths cannot
//! be followed this way ([`NotHere`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::IpAddr;

use ferrite_sandbox::network::{
    GAME_SERVICES, NetworkAccess, NetworkRule, NetworkRules, NetworkSettings, Protocol,
};

/// `IPPROTO_TCP` and `IPPROTO_UDP`.
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;

/// One filter: what it is about and whether it lets through. Of the filters
/// that are about a connection, the heaviest decides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Filter {
    pub weight: u8,
    pub permit: bool,
    /// No address: every address.
    pub remote: Option<IpAddr>,
    pub port: Option<u16>,
    pub protocol: Option<u8>,
}

/// The filters and hosts file for one set of rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub filters: Vec<Filter>,
    /// The names that the game may look up, with their addresses; `None`
    /// when the game looks up names itself.
    pub hosts: Option<BTreeMap<String, Vec<IpAddr>>>,
    /// The names found for each address, for the log.
    pub names: BTreeMap<IpAddr, Vec<String>>,
}

/// A rule that the filters cannot follow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotHere {
    #[error(
        "the rule for {0} is about all names below one, which Windows does not let Ferrite see; write each name as a rule of its own"
    )]
    Below(String),
    #[error(
        "the rule for {0} is about a path, which the sandbox of Windows cannot see; write the rule for the whole site"
    )]
    Path(String),
}

/// Weight of the filter that blocks everything when that is the default.
const BLOCK_REST: u8 = 0;
/// Weight of the services of the game, which a rule can still block.
const SERVICES: u8 = 1;
/// The game's own computer: the launcher's doorway into the sandbox, which
/// is the only address on it that Windows lets the game reach anyway.
const THIS_COMPUTER: u8 = 15;

/// The filter that blocks everything when that is the default.
const THE_REST: Filter = Filter {
    weight: BLOCK_REST,
    permit: false,
    remote: None,
    port: None,
    protocol: None,
};

fn this_computer() -> impl Iterator<Item = Filter> {
    ["127.0.0.1", "::1"].into_iter().map(|local| Filter {
        weight: THIS_COMPUTER,
        permit: true,
        remote: local.parse().ok(),
        port: None,
        protocol: None,
    })
}

/// Filters that let nothing out of this computer. The game's Java needs
/// connections to itself, or it would not even notice.
pub fn nothing() -> Vec<Filter> {
    std::iter::once(THE_REST).chain(this_computer()).collect()
}

/// The rules that `settings` come to, when they are not to block everything.
pub fn rules_in(settings: &NetworkSettings) -> Option<NetworkRules> {
    match settings.access {
        NetworkAccess::Allowed => Some(NetworkRules::default()),
        NetworkAccess::Rules => Some(settings.rules.clone()),
        NetworkAccess::Blocked => None,
    }
}

/// The filters and hosts file for `settings`, of a game with a gate or
/// without.
pub fn plan_for(
    settings: &NetworkSettings,
    gated: bool,
    resolve: &dyn Fn(&str) -> Vec<IpAddr>,
) -> Result<Plan, NotHere> {
    match rules_in(settings) {
        None => Ok(Plan {
            filters: nothing(),
            ..Plan::default()
        }),
        Some(rules) if gated => Ok(plan_gated(&rules, resolve)),
        Some(rules) => plan(&rules, resolve),
    }
}

/// The names that [`plan`] asks for with `rules`.
pub fn names_in(rules: &NetworkRules) -> impl Iterator<Item = &str> {
    let services = GAME_SERVICES.iter().copied();
    let services = services.filter(|_| rules.block_others);
    let named = (rules.rules.iter().map(|r| &r.site))
        .filter(|s| s.path.is_none() && !s.below && s.host.parse::<IpAddr>().is_err())
        .map(|s| s.host.as_str());
    let names: std::collections::BTreeSet<&str> = services.chain(named).collect();
    names.into_iter()
}

/// The filters and hosts file for `rules`. `resolve` looks up a name.
pub fn plan(rules: &NetworkRules, resolve: &dyn Fn(&str) -> Vec<IpAddr>) -> Result<Plan, NotHere> {
    let mut out = Plan::default();
    let add_names = |out: &mut Plan, name: &str| -> Vec<IpAddr> {
        let found = resolve(name);
        for ip in &found {
            let names = out.names.entry(*ip).or_default();
            if !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        }
        found
    };
    out.filters.extend(this_computer());
    let mut hosts: BTreeMap<String, Vec<IpAddr>> = BTreeMap::new();
    if rules.block_others {
        out.filters.push(THE_REST);
        for name in GAME_SERVICES {
            let found = add_names(&mut out, name);
            for ip in &found {
                out.filters.push(Filter {
                    weight: SERVICES,
                    permit: true,
                    remote: Some(*ip),
                    port: None,
                    protocol: None,
                });
            }
            hosts.insert((*name).to_owned(), found);
        }
    }
    for rule in &rules.rules {
        let site = &rule.site;
        if site.path.is_some() {
            return Err(NotHere::Path(site.to_string()));
        }
        if site.below {
            // Blocked anyway.
            if rules.block_others && !rule.allow {
                continue;
            }
            return Err(NotHere::Below(site.to_string()));
        }
        let protocol = site.protocol.map(|p| match p {
            Protocol::Udp => UDP,
            _ => TCP,
        });
        let port = site
            .port
            .or_else(|| site.protocol.and_then(Protocol::usual_port));
        let weight = weight(rule, port.is_some(), protocol.is_some());
        let addresses = match site.host.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => {
                let found = add_names(&mut out, &site.host);
                let whole = port.is_none() && protocol.is_none();
                match (rule.allow, rules.block_others) {
                    (true, true) => {
                        hosts
                            .entry(site.host.clone())
                            .or_insert_with(|| found.clone());
                    }
                    // A name that is blocked as a whole is not even looked up
                    // by the game.
                    (false, true) if whole => {
                        hosts.remove(&site.host);
                    }
                    _ => {}
                }
                found
            }
        };
        for ip in addresses {
            out.filters.push(Filter {
                weight,
                permit: rule.allow,
                remote: Some(ip),
                port,
                protocol,
            });
        }
    }
    if rules.block_others {
        // A block of the whole name came after an allow of part of it.
        for rule in &rules.rules {
            let site = &rule.site;
            if !rule.allow && site.port.is_none() && site.protocol.is_none() {
                hosts.remove(&site.host);
            }
        }
        out.hosts = Some(hosts);
    }
    out.filters.sort();
    out.filters.dedup();
    Ok(out)
}

/// Weight of the filter that lets every TCP connection of a game with a gate
/// through to the gate, which decides.
const TO_THE_GATE: u8 = 14;

/// The filters for `rules` when the game's TCP connections go to the gate
/// ([`super::stack`]): those decide TCP, and the filters decide the rest
/// (UDP), as far as addresses can. Rules about all names below one or about
/// paths count only for TCP then. No hosts file: the game looks up names
/// as it likes, and the gate sees them in the connections.
pub fn plan_gated(rules: &NetworkRules, resolve: &dyn Fn(&str) -> Vec<IpAddr>) -> Plan {
    let by_address = NetworkRules {
        rules: (rules.rules.iter())
            .filter(|r| r.site.path.is_none() && !r.site.below)
            .cloned()
            .collect(),
        ..rules.clone()
    };
    let mut plan = plan(&by_address, resolve).unwrap_or_default();
    plan.hosts = None;
    plan.filters.push(Filter {
        weight: TO_THE_GATE,
        permit: true,
        remote: None,
        port: None,
        protocol: Some(TCP),
    });
    plan.filters.sort();
    plan
}

/// The narrower a rule, the heavier its filter; of two as narrow, the one
/// that blocks. As [`NetworkRules::decide`] does it, for rules about one
/// address.
fn weight(rule: &NetworkRule, port: bool, protocol: bool) -> u8 {
    2 + 4 * u8::from(port) + 2 * u8::from(protocol) + u8::from(!rule.allow)
}

/// Whether `filters` let a connection through, as the filtering engine
/// decides: the heaviest filter that is about it. No filter: through.
pub fn lets_through<'a>(
    filters: impl IntoIterator<Item = &'a Filter>,
    remote: IpAddr,
    port: u16,
    protocol: u8,
) -> bool {
    filters
        .into_iter()
        .filter(|f| f.remote.is_none_or(|r| r == remote))
        .filter(|f| f.port.is_none_or(|p| p == port))
        .filter(|f| f.protocol.is_none_or(|p| p == protocol))
        .max_by_key(|f| (f.weight, !f.permit))
        .is_none_or(|f| f.permit)
}

/// The hosts file for Java: one line for each address of each name.
pub fn hosts_file(hosts: &BTreeMap<String, Vec<IpAddr>>) -> String {
    let mut text = String::from("127.0.0.1 localhost\n::1 localhost\n");
    for (name, addresses) in hosts {
        for ip in addresses {
            let _ = writeln!(text, "{ip} {name}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(block_others: bool, list: &[(bool, &str)]) -> NetworkRules {
        NetworkRules {
            block_others,
            rules: list
                .iter()
                .map(|(allow, site)| NetworkRule {
                    allow: *allow,
                    site: site.parse().unwrap(),
                })
                .collect(),
            ..NetworkRules::default()
        }
    }

    fn resolve(name: &str) -> Vec<IpAddr> {
        match name {
            "mc.example.com" => vec!["192.0.2.10".parse().unwrap()],
            "ads.example.com" => vec![
                "192.0.2.20".parse().unwrap(),
                "2001:db8::20".parse().unwrap(),
            ],
            _ if GAME_SERVICES.contains(&name) => vec!["198.51.100.1".parse().unwrap()],
            _ => vec![],
        }
    }

    fn has(plan: &Plan, permit: bool, ip: &str, port: Option<u16>) -> bool {
        plan.filters
            .iter()
            .any(|f| f.permit == permit && f.remote == ip.parse().ok() && f.port == port)
    }

    #[test]
    fn with_a_gate_tcp_is_for_the_gate() {
        let r = rules(
            true,
            &[
                (true, "*.example.com"),
                (true, "https://mc.example.com/a"),
                (false, "ads.example.com"),
            ],
        );
        assert!(plan(&r, &resolve).is_err());
        let plan = plan_gated(&r, &resolve);
        assert_eq!(plan.hosts, None);
        let through = |ip: &str, port, protocol| {
            lets_through(&plan.filters, ip.parse().unwrap(), port, protocol)
        };
        // TCP goes to the gate, also where a rule blocks the address.
        assert!(through("203.0.113.9", 443, TCP));
        assert!(through("192.0.2.20", 443, TCP));
        // UDP is still decided by address.
        assert!(!through("203.0.113.9", 443, UDP));
        assert!(!through("192.0.2.20", 53, UDP));
        assert!(through("198.51.100.1", 53, UDP));
    }

    #[test]
    fn the_names_to_look_up() {
        let list = [
            (true, "mc.example.com"),
            (false, "mc.example.com:25566"),
            (true, "192.0.2.1"),
            (true, "*.example.com"),
            (true, "example.com/api"),
        ];
        let open = rules(false, &list);
        assert_eq!(names_in(&open).collect::<Vec<_>>(), ["mc.example.com"]);
        let closed = rules(true, &list);
        assert_eq!(names_in(&closed).count(), 1 + GAME_SERVICES.len());
    }

    #[test]
    fn what_the_filters_let_through() {
        let r = rules(
            true,
            &[(true, "mc.example.com"), (false, "mc.example.com:25566")],
        );
        let plan = plan(&r, &resolve).unwrap();
        let through = |ip: &str, port, protocol| {
            lets_through(&plan.filters, ip.parse().unwrap(), port, protocol)
        };
        assert!(through("192.0.2.10", 25565, TCP));
        assert!(!through("192.0.2.10", 25566, TCP));
        assert!(through("198.51.100.1", 443, TCP));
        assert!(!through("203.0.113.9", 443, TCP));
        assert!(!through("203.0.113.9", 53, UDP));
        assert!(through("127.0.0.1", 8080, TCP));
        assert!(lets_through(&[], "203.0.113.9".parse().unwrap(), 1, TCP));
        assert!(!lets_through(
            &nothing(),
            "192.0.2.10".parse().unwrap(),
            25565,
            TCP
        ));
        assert!(lets_through(
            &nothing(),
            "127.0.0.1".parse().unwrap(),
            1,
            TCP
        ));
    }

    #[test]
    fn only_chosen_servers() {
        let r = rules(
            true,
            &[(true, "mc.example.com:25565"), (true, "203.0.113.5")],
        );
        let plan = plan(&r, &resolve).unwrap();
        assert!(plan.filters.contains(&Filter {
            weight: BLOCK_REST,
            permit: false,
            remote: None,
            port: None,
            protocol: None
        }));
        assert!(has(&plan, true, "192.0.2.10", Some(25565)));
        assert!(has(&plan, true, "203.0.113.5", None));
        assert!(has(&plan, true, "198.51.100.1", None));
        assert!(has(&plan, true, "127.0.0.1", None));
        let hosts = plan.hosts.unwrap();
        assert_eq!(hosts["mc.example.com"], resolve("mc.example.com"));
        assert!(hosts.contains_key("sessionserver.mojang.com"));
        assert_eq!(
            plan.names[&"192.0.2.10".parse().unwrap()],
            ["mc.example.com"]
        );
        let text = hosts_file(&hosts);
        assert!(text.contains("192.0.2.10 mc.example.com\n"));
        assert!(text.starts_with("127.0.0.1 localhost\n"));
    }

    #[test]
    fn blocked_names_with_the_rest_allowed() {
        let r = rules(
            false,
            &[
                (false, "ads.example.com"),
                (true, "https://ads.example.com"),
            ],
        );
        let plan = plan(&r, &resolve).unwrap();
        assert_eq!(plan.hosts, None);
        assert!(has(&plan, false, "192.0.2.20", None));
        assert!(has(&plan, false, "2001:db8::20", None));
        // The narrower rule is heavier.
        let block = plan
            .filters
            .iter()
            .find(|f| !f.permit && f.port.is_none() && f.remote.is_some())
            .unwrap();
        let allow = plan
            .filters
            .iter()
            .find(|f| f.permit && f.port == Some(443))
            .unwrap();
        assert!(allow.weight > block.weight);
        assert_eq!(allow.protocol, Some(TCP));
        // Nothing blocks the rest.
        assert!(!plan.filters.iter().any(|f| !f.permit && f.remote.is_none()));
    }

    #[test]
    fn a_service_of_the_game_can_be_blocked() {
        let r = rules(true, &[(false, "api.minecraftservices.com")]);
        let plan = plan(&r, &resolve).unwrap();
        let hosts = plan.hosts.unwrap();
        assert!(!hosts.contains_key("api.minecraftservices.com"));
        assert!(hosts.contains_key("sessionserver.mojang.com"));
        let block = plan
            .filters
            .iter()
            .find(|f| !f.permit && f.remote.is_some())
            .unwrap();
        assert!(block.weight > SERVICES);
    }

    #[test]
    fn what_cannot_be_followed() {
        let below = rules(true, &[(true, "*.example.com")]);
        assert!(matches!(plan(&below, &resolve), Err(NotHere::Below(_))));
        let path = rules(true, &[(true, "https://example.com/api")]);
        assert!(matches!(plan(&path, &resolve), Err(NotHere::Path(_))));
        // Blocking all below one is what happens anyway.
        let blocked = rules(true, &[(false, "*.example.com")]);
        assert!(plan(&blocked, &resolve).is_ok());
    }
}
