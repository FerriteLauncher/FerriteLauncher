//! A small, blocking HTTP abstraction.
//!
//! Every networked crate talks to a [`Client`], which wraps a
//! [`Transport`]. The default transport uses `ureq`; tests use
//! [`memory::MemoryTransport`] so that no crate needs real network access
//! to be tested.
//!
//! * [`download`] - many files at once, with checksums, onto the disk.
//! * [`url`] - percent-encoding and query strings.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;

pub mod disk;
pub mod download;
pub mod memory;
pub mod url;

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("request to {url} failed: {message}")]
    Transport { url: String, message: String },
    #[error("request to {url} returned HTTP {status}")]
    Status { url: String, status: u16 },
    #[error("failed to read response from {url}")]
    Read {
        url: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid JSON from {url}")]
    Json {
        url: String,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Empty,
    /// Serialized JSON; sent with `Content-Type: application/json`.
    Json(Vec<u8>),
    /// `application/x-www-form-urlencoded` fields.
    Form(Vec<(String, String)>),
    /// Bytes sent as they are with their own `Content-Type`, for example a
    /// `multipart/form-data` body built by the caller.
    Raw {
        content_type: String,
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// Whether an answer that points to another address is followed there.
    pub follows_redirects: bool,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Body::Empty,
            follows_redirects: true,
        }
    }

    pub fn post(url: impl Into<String>, body: Body) -> Self {
        Self {
            method: Method::Post,
            url: url.into(),
            headers: Vec::new(),
            body,
            follows_redirects: true,
        }
    }

    pub fn put(url: impl Into<String>, body: Body) -> Self {
        Self {
            method: Method::Put,
            url: url.into(),
            headers: Vec::new(),
            body,
            follows_redirects: true,
        }
    }

    pub fn delete(url: impl Into<String>) -> Self {
        Self {
            method: Method::Delete,
            url: url.into(),
            headers: Vec::new(),
            body: Body::Empty,
            follows_redirects: true,
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Give an answer that points to another address back as it is, so that
    /// what the request carries goes nowhere else.
    pub fn without_redirects(mut self) -> Self {
        self.follows_redirects = false;
        self
    }
}

pub struct Response {
    pub status: u16,
    /// Names are in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Box<dyn Read + Send>,
}

impl Response {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The value of the header `name`, given in lower case.
    pub fn header(&self, name: &str) -> Option<&str> {
        let (_, value) = self.headers.iter().find(|(n, _)| n == name)?;
        Some(value)
    }
}

/// Sends a request. Non-2xx statuses are *not* errors at this level.
pub trait Transport: Send + Sync {
    fn send(&self, request: Request) -> Result<Response, NetError>;
}

/// A response whose body was parsed as JSON regardless of status.
#[derive(Debug, Clone)]
pub struct JsonResponse {
    pub status: u16,
    pub value: serde_json::Value,
}

impl JsonResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Cheaply clonable HTTP client.
#[derive(Clone)]
pub struct Client {
    transport: Arc<dyn Transport>,
}

impl Client {
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Self { transport }
    }

    /// Client using the default `ureq` transport.
    pub fn default_with_user_agent(user_agent: &str) -> Self {
        Self::new(Arc::new(UreqTransport::new(user_agent)))
    }

    pub fn send(&self, request: Request) -> Result<Response, NetError> {
        self.transport.send(request)
    }

    /// GET a URL and return a reader over the body. Non-2xx is an error.
    pub fn open(&self, url: &str) -> Result<Box<dyn Read + Send>, NetError> {
        let response = self.send(Request::get(url))?;
        if !response.is_success() {
            return Err(NetError::Status {
                url: url.to_owned(),
                status: response.status,
            });
        }
        Ok(response.body)
    }

    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>, NetError> {
        let mut body = self.open(url)?;
        let mut buf = Vec::new();
        body.read_to_end(&mut buf)
            .map_err(|source| NetError::Read {
                url: url.to_owned(),
                source,
            })?;
        Ok(buf)
    }

    pub fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, NetError> {
        let bytes = self.get_bytes(url)?;
        serde_json::from_slice(&bytes).map_err(|source| NetError::Json {
            url: url.to_owned(),
            source,
        })
    }

    /// Send a request and parse the body as JSON whatever the status.
    /// An empty body parses as `null`.
    pub fn send_json(&self, request: Request) -> Result<JsonResponse, NetError> {
        let url = request.url.clone();
        let mut response = self.send(request)?;
        let mut buf = Vec::new();
        response
            .body
            .read_to_end(&mut buf)
            .map_err(|source| NetError::Read {
                url: url.clone(),
                source,
            })?;
        let value = if buf.iter().all(u8::is_ascii_whitespace) {
            serde_json::Value::Null
        } else {
            match serde_json::from_slice(&buf) {
                Ok(v) => v,
                // Error pages are not always JSON; keep them as text.
                Err(_) if !response.is_success() => {
                    serde_json::Value::String(String::from_utf8_lossy(&buf).into_owned())
                }
                Err(source) => return Err(NetError::Json { url, source }),
            }
        };
        Ok(JsonResponse {
            status: response.status,
            value,
        })
    }
}

/// Default transport based on `ureq`, using the platform certificate
/// verifier and proxy settings from the environment.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new(user_agent: &str) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(user_agent)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .tls_config(tls)
            .build()
            .into();
        Self { agent }
    }
}

impl Transport for UreqTransport {
    fn send(&self, request: Request) -> Result<Response, NetError> {
        let url = request.url.clone();
        let map_err = |e: ureq::Error| NetError::Transport {
            url: url.clone(),
            message: e.to_string(),
        };
        let redirects = if request.follows_redirects { 10 } else { 0 };
        let result = match request.method {
            Method::Get | Method::Delete => {
                let mut b = if request.method == Method::Get {
                    self.agent.get(&request.url)
                } else {
                    self.agent.delete(&request.url)
                }
                .config()
                .max_redirects(redirects)
                .build();
                for (k, v) in &request.headers {
                    b = b.header(k, v);
                }
                b.call()
            }
            Method::Post | Method::Put => {
                let mut b = if request.method == Method::Post {
                    self.agent.post(&request.url)
                } else {
                    self.agent.put(&request.url)
                }
                .config()
                .max_redirects(redirects)
                .build();
                for (k, v) in &request.headers {
                    b = b.header(k, v);
                }
                match request.body {
                    Body::Empty => b.send_empty(),
                    Body::Json(bytes) => b
                        .header("Content-Type", "application/json")
                        .send(&bytes[..]),
                    Body::Form(fields) => b.send_form(fields),
                    Body::Raw {
                        content_type,
                        bytes,
                    } => b.header("Content-Type", &content_type).send(&bytes[..]),
                }
            }
        };
        let response = result.map_err(map_err)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        let reader = response.into_body().into_reader();
        Ok(Response {
            status,
            headers,
            body: Box::new(reader),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;

    /// A server that answers every request with a redirect to itself and
    /// says how many it got.
    fn redirecting() -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tell, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| !l.unwrap().is_empty()) {}
                let _ = stream.write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /next\r\nX-Test: Yes\r\n\
                      Content-Length: 0\r\nConnection: close\r\n\r\n",
                );
                if tell.send(first).is_err() {
                    return;
                }
            }
        });
        (base, asked)
    }

    #[test]
    fn a_redirect_can_be_given_back_as_it_is() {
        let (base, asked) = redirecting();
        let client = Client::default_with_user_agent("test");
        let request = Request::get(format!("{base}/first")).without_redirects();
        let response = client.send(request).unwrap();
        assert_eq!(response.status, 302);
        assert_eq!(response.header("location"), Some("/next"));
        assert_eq!(response.header("x-test"), Some("Yes"));
        assert_eq!(asked.recv().unwrap(), "GET /first HTTP/1.1");
        assert!(asked.try_recv().is_err());
    }
}
