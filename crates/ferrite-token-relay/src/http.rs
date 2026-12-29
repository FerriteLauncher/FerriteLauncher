//! As much of an HTTP server as the game's requests need: one request per
//! connection, its body with a stated length.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

const HEAD_LIMIT: usize = 64 * 1024;
const BODY_LIMIT: usize = 8 * 1024 * 1024;
/// Requests answered at the same time; more are turned away.
const CONNECTIONS: usize = 64;
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The path, and the query if there is one.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let (_, value) = self
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))?;
        Some(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    /// An answer of the relay's own, in the form of the services' errors.
    pub fn error(status: u16, message: &str) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::json!({"error": message, "errorMessage": message})
                .to_string()
                .into_bytes(),
        }
    }

    fn write(&self, stream: &mut impl Write) -> io::Result<()> {
        // The words after the number mean nothing to anyone.
        let mut out = format!("HTTP/1.1 {} -\r\nConnection: close\r\n", self.status);
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        let has_body = self.status >= 200 && self.status != 204 && self.status != 304;
        if has_body {
            out.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        }
        out.push_str("\r\n");
        stream.write_all(out.as_bytes())?;
        if has_body {
            stream.write_all(&self.body)?;
        }
        stream.flush()
    }
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Read one request.
fn read(stream: &mut impl Read) -> io::Result<Request> {
    let mut got = Vec::new();
    let mut chunk = [0; 4096];
    let end = loop {
        if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if got.len() > HEAD_LIMIT {
            return Err(bad("the head is too long"));
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        got.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&got[..end]).map_err(|_| bad("the head is not text"))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(bad("not a request"));
    };
    if !version.starts_with("HTTP/1.")
        || !target.starts_with('/')
        || head
            .bytes()
            .any(|b| b.is_ascii_control() && b != b'\r' && b != b'\n' && b != b'\t')
    {
        return Err(bad("not a request"));
    }
    let mut headers = Vec::new();
    for line in lines {
        // A line end by itself would split a header in two further on.
        let (name, value) = line.split_once(':').ok_or_else(|| bad("not a header"))?;
        if name.is_empty() || line.contains(['\r', '\n']) || name.contains([' ', '\t']) {
            return Err(bad("not a header"));
        }
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    let mut request = Request {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        body: got.split_off(end + 4),
    };
    if request.header("transfer-encoding").is_some() {
        return Err(bad("the body has no length"));
    }
    let length = match request.header("content-length") {
        Some(l) => l.parse().map_err(|_| bad("not a length"))?,
        None => 0,
    };
    if length > BODY_LIMIT || request.body.len() > length {
        return Err(bad("the body is too long"));
    }
    let have = request.body.len();
    request.body.resize(length, 0);
    stream.read_exact(&mut request.body[have..])?;
    Ok(request)
}

/// Answers requests from this computer until it is dropped.
pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    accepting: Option<JoinHandle<()>>,
}

impl Server {
    /// Listen on `port` of this computer's own address (0 picks a free one).
    /// `answer` is also given the port.
    pub fn start(
        port: u16,
        answer: impl Fn(u16, &Request) -> Answer + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let answer = Arc::new(answer);
        let busy = Arc::new(AtomicUsize::new(0));
        let accepting = std::thread::Builder::new()
            .name("token relay".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(stream) = stream else {
                        // Out of files, for example: that passes.
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    };
                    if busy.fetch_add(1, Ordering::SeqCst) >= CONNECTIONS {
                        busy.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let (answer, done) = (answer.clone(), Done(busy.clone()));
                    let _ = std::thread::Builder::new()
                        .name("token relay request".into())
                        .spawn(move || {
                            let _done = done;
                            let _ = serve(stream, port, &*answer);
                        });
                }
            })?;
        Ok(Self {
            port,
            stop,
            accepting: Some(accepting),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Counts a connection as over, also when its answer panicked.
struct Done(Arc<AtomicUsize>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread that waits for connections.
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let woken = TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok();
        if let Some(thread) = self.accepting.take().filter(|_| woken) {
            let _ = thread.join();
        }
    }
}

fn serve(
    mut stream: TcpStream,
    port: u16,
    answer: &dyn Fn(u16, &Request) -> Answer,
) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    serve_stream(&mut stream, port, answer)
}

/// Answer the one request that comes on `stream`, which the game sent to
/// `port` of this computer.
pub fn serve_stream(
    stream: &mut (impl Read + Write),
    port: u16,
    answer: &dyn Fn(u16, &Request) -> Answer,
) -> io::Result<()> {
    let answer = match read(stream) {
        // A web page can make a browser send requests here, but not under
        // this name.
        Ok(request) if !is_for(&request, port) => Answer::error(403, "not a request of the game"),
        Ok(request) => answer(port, &request),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Answer::error(400, &e.to_string()),
        Err(e) => return Err(e),
    };
    answer.write(stream)
}

fn is_for(request: &Request, port: u16) -> bool {
    let host = request.header("host").unwrap_or_default();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> io::Result<Request> {
        read(&mut text.as_bytes())
    }

    #[test]
    fn reads_requests() {
        let r = parse("POST /a/b?c=d HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n\r\nabc").unwrap();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/a/b"));
        assert_eq!(r.target, "/a/b?c=d");
        assert_eq!(r.header("content-length"), Some("3"));
        assert_eq!(r.body, b"abc");
        assert!(parse("GET / HTTP/1.1\r\n\r\n").unwrap().body.is_empty());
    }

    #[test]
    fn refuses_what_is_not_a_plain_request() {
        for text in [
            "GET http://a.example/ HTTP/1.1\r\n\r\n",
            "GET /a b HTTP/1.1\r\n\r\n",
            "GET / HTTP/2\r\n\r\n",
            "GET / HTTP/1.1\r\nno header\r\n\r\n",
            "GET / HTTP/1.1\r\nA: b\nC: d\r\n\r\n",
            "GET / HTTP/1.1\r\nA: b\0\r\n\r\n",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 1\r\n\r\nabc",
        ] {
            let kind = parse(text).unwrap_err().kind();
            assert_eq!(kind, io::ErrorKind::InvalidData, "{text}");
        }
        assert!(parse("GET / HTTP/1.1\r\n").is_err());
        assert!(parse("POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\nabc").is_err());
    }

    fn ask(port: u16, text: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        let mut got = String::new();
        stream.read_to_string(&mut got).unwrap();
        got
    }

    #[test]
    fn answers_until_it_is_dropped() {
        let server = Server::start(0, |_, r| Answer {
            status: 200,
            headers: Vec::new(),
            body: r.path().as_bytes().to_vec(),
        })
        .unwrap();
        let port = server.port();
        let got = ask(
            port,
            &format!("GET /x HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert!(got.starts_with("HTTP/1.1 200 "), "{got}");
        assert!(got.ends_with("Content-Length: 2\r\n\r\n/x"), "{got}");
        // As a page of a website that has this computer's address asks.
        let got = ask(
            port,
            &format!("GET /x HTTP/1.1\r\nHost: a.example:{port}\r\n\r\n"),
        );
        assert!(got.starts_with("HTTP/1.1 403 "), "{got}");
        drop(server);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
