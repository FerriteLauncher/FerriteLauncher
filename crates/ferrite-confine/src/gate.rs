//! Lets a connection of a watched game through once it has shown its
//! protocol, and its path where a rule is about one.
//!
//! The game believes to be connected to its server, but is connected to the
//! sandbox (the runner on Linux, the network helper on Windows), which reads
//! what the game sends first:
//!
//! * **TLS** names the server in the clear. That is enough for a rule without
//!   a path, and the connection then goes on unopened. For a rule about a
//!   path the runner answers in the server's place, with a certificate that
//!   only this game trusts ([`Authority`]), and makes a connection of its own
//!   to the server, whose certificate it checks as any browser does;
//! * **HTTP**, also inside such a connection, goes through one request at a
//!   time: each is on a connection that ends after it, so that no second one
//!   can follow unseen;
//! * anything else is only known by its address.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use ferrite_sandbox::Authority;
use ferrite_sandbox::network::{Protocol, Verdict, plain_path};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{PrivateKeyDer, ServerName};
use rustls::server::{Accepted, Acceptor};
use rustls::{ClientConfig, ClientConnection, ServerConfig, StreamOwned};
use rustls_platform_verifier::BuilderVerifierExt as _;

/// What the gate asks of the sandbox's view of the network.
pub trait Judge: Send + Sync {
    fn decide(
        &self,
        host: &str,
        port: u16,
        protocol: Option<Protocol>,
        path: Option<&str>,
    ) -> Verdict;
    fn tell(&self, protocol: Protocol, host: &str, port: u16, path: Option<&str>, allowed: bool);
    /// Whether `name` leads to `ip`. A name that is blocked is not looked up.
    fn leads_to(&self, name: &str, ip: std::net::IpAddr) -> bool;
    /// What a connection that does not name its server may be called.
    fn names(&self, expected: &Expected) -> Vec<String> {
        expected.names.clone()
    }
    fn authority(&self) -> Option<&Authority>;
    fn client_config(&self) -> io::Result<Arc<ClientConfig>>;
}

type Network = dyn Judge;

/// How long the game may take to say something, before it counts as a
/// protocol in which the server speaks first.
const FIRST_WORD: Duration = Duration::from_secs(3);
const CONNECT: Duration = Duration::from_secs(30);
/// How long a request, or the answer to one, may stand still.
const PATIENCE: Duration = Duration::from_secs(300);
/// The most that is read of a request's head, or of the first message of TLS.
const HEAD_LIMIT: usize = 64 * 1024;

/// Where a connection was to go.
#[derive(Debug, Clone)]
pub struct Expected {
    pub to: SocketAddr,
    /// What the game may call it, the likeliest last.
    pub names: Vec<String>,
}

/// Look at the connection `game` and let it through to `expected`, or end it.
pub fn pass(network: &Network, mut game: TcpStream, expected: &Expected) -> io::Result<()> {
    game.set_nodelay(true)?;
    game.set_read_timeout(Some(FIRST_WORD))?;
    let mut said = Vec::new();
    match read_some(&mut game, &mut said) {
        Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
        Ok(0) => return Ok(()),
        _ => {}
    }
    game.set_read_timeout(Some(PATIENCE))?;
    if said.first() == Some(&0x16) {
        if let Some(hello) = read_hello(&mut game, &mut said)? {
            return pass_tls(network, game, expected, hello, &said);
        }
    } else if is_http(&said) {
        let mut game = Said::new(said, game);
        let host = |named: Option<&str>| named_host(network, expected, named);
        return pass_request(
            network,
            &mut game,
            expected.to,
            Protocol::Http,
            &host,
            || connect(expected.to),
        );
    }
    let port = expected.to.port();
    let names = network.names(expected);
    let all_allowed = names
        .iter()
        .all(|name| network.decide(name, port, Some(Protocol::Tcp), None) == Verdict::Allow);
    let host = names.last().map_or("", String::as_str);
    network.tell(Protocol::Tcp, host, port, None, all_allowed);
    match all_allowed {
        true => tunnel(game, expected.to, &said),
        false => Ok(()),
    }
}

fn read_some(from: &mut impl Read, to: &mut Vec<u8>) -> io::Result<usize> {
    let mut chunk = [0; 4096];
    let n = from.read(&mut chunk)?;
    to.extend_from_slice(&chunk[..n]);
    Ok(n)
}

fn connect(to: SocketAddr) -> io::Result<TcpStream> {
    let server = TcpStream::connect_timeout(&to, CONNECT)?;
    server.set_nodelay(true)?;
    Ok(server)
}

/// Pass everything on, in both directions, until both sides are done.
pub(crate) fn tunnel(game: TcpStream, to: SocketAddr, said: &[u8]) -> io::Result<()> {
    let mut server = connect(to)?;
    game.set_nodelay(true)?;
    game.set_read_timeout(None)?;
    server.write_all(said)?;
    let (mut from_game, mut to_server) = (game.try_clone()?, server.try_clone()?);
    #[cfg(windows)]
    crate::windows::stack::go_first();
    let there = std::thread::Builder::new().spawn(move || {
        #[cfg(windows)]
        crate::windows::stack::go_first();
        let _ = io::copy(&mut from_game, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    })?;
    let _ = io::copy(&mut &server, &mut &game);
    let _ = game.shutdown(Shutdown::Write);
    let _ = there.join();
    Ok(())
}

/// The name that a connection gives itself, if it leads to where the game
/// connected: a mod could name one server and connect to another.
fn named_host(network: &Network, expected: &Expected, named: Option<&str>) -> Option<String> {
    let Some(named) = named else {
        // It can only be one.
        return match expected.names.as_slice() {
            [name] => Some(name.clone()),
            _ => None,
        };
    };
    let named = named.trim_end_matches('.').to_ascii_lowercase();
    let known = expected.names.contains(&named)
        || named.parse() == Ok(expected.to.ip())
        || network.leads_to(&named, expected.to.ip());
    known.then_some(named)
}

// ---- TLS ----------------------------------------------------------------

/// Read the first message of TLS. What was read is in `said` too. `None` if
/// it is something else.
fn read_hello(game: &mut TcpStream, said: &mut Vec<u8>) -> io::Result<Option<Accepted>> {
    let mut acceptor = Acceptor::default();
    let mut seen = 0;
    loop {
        while seen < said.len() {
            seen += acceptor.read_tls(&mut &said[seen..])?;
        }
        match acceptor.accept() {
            Ok(Some(hello)) => return Ok(Some(hello)),
            Err(_) => return Ok(None),
            Ok(None) if said.len() > HEAD_LIMIT => return Ok(None),
            Ok(None) => {}
        }
        if read_some(game, said)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

fn pass_tls(
    network: &Network,
    game: TcpStream,
    expected: &Expected,
    hello: Accepted,
    said: &[u8],
) -> io::Result<()> {
    let port = expected.to.port();
    let named = hello.client_hello().server_name().map(str::to_owned);
    let Some(host) = named_host(network, expected, named.as_deref()) else {
        let host = named.or_else(|| expected.names.last().cloned());
        network.tell(
            Protocol::Https,
            &host.unwrap_or_default(),
            port,
            None,
            false,
        );
        return Ok(());
    };
    let opened = match network.decide(&host, port, Some(Protocol::Https), None) {
        Verdict::Allow => {
            network.tell(Protocol::Https, &host, port, None, true);
            return tunnel(game, expected.to, said);
        }
        Verdict::Block => None,
        Verdict::Depends => network
            .authority()
            .and_then(|a| server_config(a, &host).ok()),
    };
    // Also when the game was started without a certificate to trust: the rule
    // about the path is newer than that.
    let Some(config) = opened else {
        network.tell(Protocol::Https, &host, port, None, false);
        return Ok(());
    };
    let connection = match hello.into_connection(Arc::new(config)) {
        Ok(c) => c,
        Err((e, mut alert)) => {
            let _ = alert.write_all(&mut &game);
            return Err(io::Error::other(e));
        }
    };
    let mut game = StreamOwned::new(connection, game);
    if let Err(e) = game.flush() {
        // Most likely the mod has a list of its own of whom it trusts.
        network.tell(Protocol::Https, &host, port, None, false);
        return Err(e);
    }
    // The name in the request must be the one that the connection was for.
    let same = |named: Option<&str>| {
        let same = named.is_none_or(|n| n.eq_ignore_ascii_case(&host));
        same.then(|| host.clone())
    };
    let mut game = Said::new(Vec::new(), game);
    let passed = pass_request(
        network,
        &mut game,
        expected.to,
        Protocol::Https,
        &same,
        || {
            let name = ServerName::try_from(host.clone()).map_err(io::Error::other)?;
            let connection =
                ClientConnection::new(network.client_config()?, name).map_err(io::Error::other)?;
            Ok(StreamOwned::new(connection, connect(expected.to)?))
        },
    );
    // An answer without a length ends with this.
    game.stream.conn.send_close_notify();
    game.stream.flush().and(passed)
}

/// What the certificates of the runner say about who signed them.
fn authority_params() -> CertificateParams {
    let mut params = CertificateParams::default();
    params
        .distinguished_name
        .push(DnType::CommonName, "Ferrite sandbox of this game");
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    params
}

/// Make a new [`Authority`].
pub fn authority() -> io::Result<Authority> {
    let key = KeyPair::generate().map_err(io::Error::other)?;
    let certificate = authority_params()
        .self_signed(&key)
        .map_err(io::Error::other)?;
    Ok(Authority {
        certificate: certificate.pem(),
        key: key.serialize_pem(),
    })
}

fn server_config(authority: &Authority, host: &str) -> io::Result<ServerConfig> {
    let make = || -> Result<_, rcgen::Error> {
        let issuer = Issuer::new(authority_params(), KeyPair::from_pem(&authority.key)?);
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::new(vec![host.to_owned()])?;
        params.distinguished_name.push(DnType::CommonName, host);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        Ok((params.signed_by(&key, &issuer)?, key))
    };
    let (certificate, key) = make().map_err(io::Error::other)?;
    let key = PrivateKeyDer::try_from(key.serialize_der()).map_err(io::Error::other)?;
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], key)
        .map_err(io::Error::other)
}

/// How the runner connects to servers: it trusts whom the system trusts.
pub fn client_config() -> io::Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_platform_verifier())
        .map_err(io::Error::other)?
        .with_no_client_auth())
}

// ---- HTTP ---------------------------------------------------------------

fn is_http(said: &[u8]) -> bool {
    let method = said.iter().take_while(|b| b.is_ascii_uppercase()).count();
    (3..=16).contains(&method) && matches!(said.get(method), None | Some(b' '))
}

/// A stream of which something was read ahead.
struct Said<S> {
    ahead: Vec<u8>,
    at: usize,
    stream: S,
}

impl<S: Read> Said<S> {
    fn new(ahead: Vec<u8>, stream: S) -> Self {
        Said {
            ahead,
            at: 0,
            stream,
        }
    }

    /// Everything until an empty line, with it.
    fn head(&mut self) -> io::Result<Vec<u8>> {
        loop {
            let have = &self.ahead[self.at..];
            if let Some(end) = have.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = have[..end + 4].to_vec();
                self.at += end + 4;
                return Ok(head);
            }
            self.more(have.len())?;
        }
    }

    /// Everything until the end of a line, with it.
    fn line(&mut self) -> io::Result<Vec<u8>> {
        loop {
            let have = &self.ahead[self.at..];
            if let Some(end) = have.windows(2).position(|w| w == b"\r\n") {
                let line = have[..end + 2].to_vec();
                self.at += end + 2;
                return Ok(line);
            }
            self.more(have.len())?;
        }
    }

    fn more(&mut self, have: usize) -> io::Result<()> {
        if have > HEAD_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.ahead.drain(..self.at);
        self.at = 0;
        match read_some(&mut self.stream, &mut self.ahead)? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(()),
        }
    }
}

impl<S: Read> Read for Said<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match (&self.ahead[self.at..]).read(buffer)? {
            0 => self.stream.read(buffer),
            n => {
                self.at += n;
                Ok(n)
            }
        }
    }
}

/// The first line and the headers of a request or an answer.
#[derive(Debug)]
struct Head {
    first: String,
    headers: Vec<(String, String)>,
}

/// Headers about this one connection, or that would let more follow it.
const NOT_PASSED_ON: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "upgrade",
    "http2-settings",
    "te",
    "expect",
];

impl Head {
    fn read(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?.strip_suffix("\r\n\r\n")?;
        if text.bytes().any(|b| b == 0) {
            return None;
        }
        let mut lines = text.split("\r\n");
        let first = lines.next()?.to_owned();
        let mut headers = Vec::new();
        for line in lines {
            let (name, value) = line.split_once(':')?;
            if name.is_empty() || line.contains(['\r', '\n']) || name.contains([' ', '\t']) {
                return None;
            }
            headers.push((name.to_owned(), value.trim().to_owned()));
        }
        (!first.contains(['\r', '\n'])).then_some(Head { first, headers })
    }

    /// The value of a header; `Err` if there are several.
    fn one(&self, name: &str) -> Result<Option<&str>, ()> {
        let mut all = (self.headers.iter()).filter(|(n, _)| n.eq_ignore_ascii_case(name));
        match (all.next(), all.next()) {
            (found, None) => Ok(found.map(|(_, v)| v.as_str())),
            _ => Err(()),
        }
    }

    /// How it goes on, on a connection that ends with it.
    fn passed_on(&self) -> Vec<u8> {
        let mut out = format!("{}\r\n", self.first);
        for (name, value) in &self.headers {
            if !NOT_PASSED_ON.iter().any(|n| name.eq_ignore_ascii_case(n)) {
                out.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        out.push_str("Connection: close\r\n\r\n");
        out.into_bytes()
    }
}

/// What follows the head of a request.
#[derive(Debug, PartialEq, Eq)]
enum Follows {
    Bytes(u64),
    Chunks,
}

/// What a request asks for.
#[derive(Debug)]
struct Asked {
    path: Option<String>,
    host: Option<String>,
    follows: Follows,
}

/// Take a request apart. `None` for one that two servers could read in two
/// ways.
fn asked(head: &Head) -> Option<Asked> {
    let mut words = head.first.split(' ');
    let (_, target, version) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some() || !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return None;
    }
    let host = head.one("host").ok()?.map(|h| {
        let without_port = match h.rsplit_once(':') {
            Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
            _ => h,
        };
        without_port.trim_matches(['[', ']']).to_owned()
    });
    let length = head.one("content-length").ok()?;
    let follows = match (head.one("transfer-encoding").ok()?, length) {
        (None, None) => Follows::Bytes(0),
        (None, Some(n)) if n.bytes().all(|b| b.is_ascii_digit()) => Follows::Bytes(n.parse().ok()?),
        (Some(e), None) if e.eq_ignore_ascii_case("chunked") => Follows::Chunks,
        _ => return None,
    };
    Some(Asked {
        path: plain_path(target),
        host,
        follows,
    })
}

/// Pass one request on, if it is allowed, and the answer back.
fn pass_request<S, T>(
    network: &Network,
    game: &mut Said<S>,
    to: SocketAddr,
    protocol: Protocol,
    host: &dyn Fn(Option<&str>) -> Option<String>,
    server: impl FnOnce() -> io::Result<T>,
) -> io::Result<()>
where
    S: Read + Write,
    T: Read + Write,
{
    let bytes = game.head()?;
    let request = Head::read(&bytes).and_then(|h| Some((asked(&h)?, h)));
    let Some((asked, head)) = request else {
        return refuse(&mut game.stream, "400 Bad Request");
    };
    let port = to.port();
    let path = asked.path.as_deref();
    let allowed = match host(asked.host.as_deref()) {
        Some(host) => {
            // A path that can be read in two ways is as good as none.
            let verdict = network.decide(&host, port, Some(protocol), path);
            let allowed = verdict == Verdict::Allow;
            network.tell(protocol, &host, port, path, allowed);
            allowed
        }
        None => {
            let host = asked.host.as_deref().unwrap_or_default();
            network.tell(protocol, host, port, path, false);
            false
        }
    };
    if !allowed {
        return refuse(&mut game.stream, "403 Forbidden");
    }
    let mut server = match server() {
        Ok(s) => s,
        Err(_) => return refuse(&mut game.stream, "502 Bad Gateway"),
    };
    if let Ok(Some(_)) = head.one("expect") {
        game.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        game.stream.flush()?;
    }
    // The first bytes also make the connection to a server with TLS.
    let begun = server.write_all(&head.passed_on());
    if begun.and_then(|()| server.flush()).is_err() {
        return refuse(&mut game.stream, "502 Bad Gateway");
    }
    pass_body(game, &mut server, &asked.follows)?;
    server.flush()?;

    let mut server = Said::new(Vec::new(), server);
    loop {
        let bytes = match server.head() {
            Ok(b) => b,
            Err(_) => return refuse(&mut game.stream, "502 Bad Gateway"),
        };
        let Some(answer) = Head::read(&bytes) else {
            return refuse(&mut game.stream, "502 Bad Gateway");
        };
        let code = answer.first.split(' ').nth(1).unwrap_or_default();
        // These come before the answer itself. 101 would be the answer to
        // the header `Upgrade`, which was left out.
        if code.starts_with('1') {
            continue;
        }
        game.stream.write_all(&answer.passed_on())?;
        break;
    }
    // Servers may end TLS without saying so.
    match io::copy(&mut server, &mut game.stream) {
        Err(e) if e.kind() != io::ErrorKind::UnexpectedEof => Err(e),
        _ => game.stream.flush(),
    }
}

fn pass_bytes(from: &mut impl Read, to: &mut impl Write, n: u64) -> io::Result<()> {
    match io::copy(&mut from.take(n), to)? {
        copied if copied == n => Ok(()),
        _ => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

fn pass_body<S: Read>(
    game: &mut Said<S>,
    server: &mut impl Write,
    follows: &Follows,
) -> io::Result<()> {
    if let Follows::Bytes(n) = follows {
        return pass_bytes(game, server, *n);
    }
    loop {
        let line = game.line()?;
        let size = std::str::from_utf8(&line)
            .ok()
            .and_then(|l| l.trim_end().split(';').next())
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or(io::ErrorKind::InvalidData)?;
        // Written anew, so that the server reads the same size.
        write!(server, "{size:x}\r\n")?;
        if size == 0 {
            break;
        }
        pass_bytes(game, server, size)?;
        if game.line()? != b"\r\n" {
            return Err(io::ErrorKind::InvalidData.into());
        }
        server.write_all(b"\r\n")?;
    }
    // What may follow the last one is left out.
    while game.line()? != b"\r\n" {}
    server.write_all(b"\r\n")
}

fn refuse(game: &mut impl Write, status: &str) -> io::Result<()> {
    let text = "Ferrite's sandbox did not let this through.\n";
    write!(
        game,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )?;
    game.flush()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread::JoinHandle;

    use ferrite_sandbox::Watch;
    use ferrite_sandbox::access::Attempt;
    use ferrite_sandbox::network::{NetworkRule, NetworkRules, NetworkSettings};
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject as _;

    use super::*;
    use crate::linux::network::Network;
    use crate::linux::report::Reporter;

    /// A server for one connection. Returns what it was sent until the
    /// answer.
    fn server(answer: &'static str, until: &'static [u8]) -> (SocketAddr, JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut said = Vec::new();
            while !said.ends_with(until) && read_some(&mut stream, &mut said).unwrap() > 0 {}
            stream.write_all(answer.as_bytes()).unwrap();
            said
        });
        (address, asked)
    }

    fn only(rules: &[&str]) -> NetworkRules {
        let rule = |r: &&str| NetworkRule {
            allow: true,
            site: r.parse().unwrap(),
        };
        NetworkRules {
            block_others: true,
            rules: rules.iter().map(rule).collect(),
            ..NetworkRules::default()
        }
    }

    fn network(rules: &[&str], authority: Option<Authority>) -> (Arc<Network>, Arc<Reporter>) {
        let reporter = Reporter::new();
        let watch = Watch {
            network: NetworkSettings::following(only(rules)),
            authority,
            ..Watch::default()
        };
        (Network::start(&watch, reporter.clone()).unwrap(), reporter)
    }

    /// Play the game with `said` against `to`, which it calls localhost.
    fn play(network: &Arc<Network>, to: SocketAddr, said: &[u8]) -> String {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut game = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (gate, _) = listener.accept().unwrap();
        let network = network.clone();
        let expected = Expected {
            to,
            names: vec!["localhost".into()],
        };
        let passing = std::thread::spawn(move || drop(pass(&*network, gate, &expected)));
        game.write_all(said).unwrap();
        let mut got = Vec::new();
        let _ = game.read_to_end(&mut got);
        drop(game);
        passing.join().unwrap();
        String::from_utf8_lossy(&got).into_owned()
    }

    fn told(reporter: &Reporter) -> Vec<(String, bool)> {
        reporter
            .waiting()
            .iter()
            .map(|l| Attempt::in_line(l).unwrap())
            .map(|a| (a.target.to_string(), a.allowed))
            .collect()
    }

    #[test]
    fn one_request_goes_through_by_its_path() {
        let answer = "HTTP/1.1 200 OK\r\nKeep-Alive: x\r\nContent-Length: 2\r\n\r\nhi";
        let (to, asked) = server(answer, b"0\r\n\r\n");
        let port = to.port();
        let rule = format!("http://localhost:{port}/api");
        let (network, reporter) = network(&[&rule], None);
        let said = format!(
            "POST /api/x?y HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: keep-alive\r\n\
             Transfer-Encoding: chunked\r\n\r\n3;a=b\r\nabc\r\n0\r\n\r\n\
             GET /secret HTTP/1.1\r\nHost: localhost\r\n\r\n"
        );
        let got = play(&network, to, said.as_bytes());
        assert_eq!(
            got,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
        );
        assert_eq!(
            String::from_utf8(asked.join().unwrap()).unwrap(),
            format!(
                "POST /api/x?y HTTP/1.1\r\nHost: localhost:{port}\r\n\
                 Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n"
            )
        );
        for (target, host) in [
            ("/other", "localhost"),
            ("/api/../other", "localhost"),
            ("/api", "example.com"),
        ] {
            let said = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n");
            let got = play(&network, to, said.as_bytes());
            assert!(got.starts_with("HTTP/1.1 403 "), "{target}: {got}");
        }
        let two = "GET /api HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert!(play(&network, to, two.as_bytes()).starts_with("HTTP/1.1 400 "));
        let at = |path| format!("http://localhost:{port}{path}");
        assert_eq!(
            told(&reporter),
            [
                (at("/api/x"), true),
                (at("/other"), false),
                (at(""), false),
                (format!("http://example.com:{port}/api"), false),
            ]
        );
    }

    #[test]
    fn what_is_neither_tls_nor_http_goes_by_its_address() {
        let (to, asked) = server("pong", b"ping");
        let port = to.port();
        let (open, _) = network(&[&format!("tcp://localhost:{port}")], None);
        assert_eq!(play(&open, to, b"ping"), "pong");
        assert_eq!(asked.join().unwrap(), b"ping");
        let (closed, reporter) = network(&[&format!("https://localhost:{port}")], None);
        assert_eq!(play(&closed, to, b"ping"), "");
        let target = format!("tcp://localhost:{port}");
        assert_eq!(told(&reporter), [(target, false)]);
    }

    /// The game's side of TLS, which trusts only `certificate`.
    fn game_config(certificate: &str) -> ClientConfig {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(certificate.as_bytes()).unwrap())
            .unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth()
    }

    fn ask_with_tls(network: &Arc<Network>, to: SocketAddr, trusted: &str) -> io::Result<String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let game = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (gate, _) = listener.accept().unwrap();
        let network = network.clone();
        let names = vec!["localhost".into()];
        std::thread::spawn(move || drop(pass(&*network, gate, &Expected { to, names })));
        let name = ServerName::try_from("localhost").unwrap();
        let tls = ClientConnection::new(Arc::new(game_config(trusted)), name).unwrap();
        let mut game = StreamOwned::new(tls, game);
        game.write_all(b"GET /private HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
        let mut got = Vec::new();
        match game.read_to_end(&mut got) {
            Err(e) if got.is_empty() => Err(e),
            _ => Ok(String::from_utf8_lossy(&got).into_owned()),
        }
    }

    #[test]
    fn tls_is_opened_only_for_a_rule_about_a_path() {
        // A server that has a certificate from somebody else.
        let theirs = authority().unwrap();
        let config = Arc::new(server_config(&theirs, "localhost").unwrap());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let to = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let tls = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut stream = StreamOwned::new(tls, stream.unwrap());
                let mut said = Vec::new();
                if read_some(&mut stream, &mut said).is_ok() {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nthe server");
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                }
            }
        });
        let ours = authority().unwrap();
        let port = to.port();

        // The game sees the server's own certificate.
        let whole = format!("https://localhost:{port}");
        let (open, reporter) = network(&[&whole], Some(ours.clone()));
        let got = ask_with_tls(&open, to, &theirs.certificate).unwrap();
        assert!(got.ends_with("the server"), "{got}");
        assert_eq!(told(&reporter), [(whole.clone(), true)]);

        // Here it sees the runner's, and the runner refuses the path.
        let path = format!("https://localhost:{port}/api");
        let (some, reporter) = network(&[&path], Some(ours.clone()));
        let got = ask_with_tls(&some, to, &ours.certificate).unwrap();
        assert!(got.starts_with("HTTP/1.1 403 "), "{got}");
        assert_eq!(told(&reporter), [(format!("{whole}/private"), false)]);
        assert!(ask_with_tls(&some, to, &theirs.certificate).is_err());

        // An allowed path, but nobody the system trusts vouches for the
        // server.
        let path = format!("https://localhost:{port}/private");
        let (allowed, reporter) = network(&[&path], Some(ours.clone()));
        let got = ask_with_tls(&allowed, to, &ours.certificate).unwrap();
        assert!(got.starts_with("HTTP/1.1 502 "), "{got}");
        assert_eq!(told(&reporter), [(path.clone(), true)]);

        // Without a certificate that the game trusts, it stays closed.
        let (closed, _) = network(&[&path], None);
        assert!(ask_with_tls(&closed, to, &ours.certificate).is_err());

        // Nor is it opened once the rules say so, for a game that has trusted
        // the runner since its start. The whole site is blocked, or allowed.
        let (network, reporter) = network(&[&path], Some(ours.clone()));
        let mut rules = only(&[&path]);
        rules.keep_https_closed = true;
        network.change(NetworkSettings::following(rules.clone()));
        assert!(ask_with_tls(&network, to, &ours.certificate).is_err());
        rules.rules.extend(only(&[&whole]).rules);
        network.change(NetworkSettings::following(rules));
        let got = ask_with_tls(&network, to, &theirs.certificate).unwrap();
        assert!(got.ends_with("the server"), "{got}");
        assert_eq!(told(&reporter), [(whole.clone(), false), (whole, true)]);
    }
}
