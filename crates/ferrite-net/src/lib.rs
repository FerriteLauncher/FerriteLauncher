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
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Body::Empty,
        }
    }

    pub fn post(url: impl Into<String>, body: Body) -> Self {
        Self {
            method: Method::Post,
            url: url.into(),
            headers: Vec::new(),
            body,
        }
    }

    pub fn put(url: impl Into<String>, body: Body) -> Self {
        Self {
            method: Method::Put,
            url: url.into(),
            headers: Vec::new(),
            body,
        }
    }

    pub fn delete(url: impl Into<String>) -> Self {
        Self {
            method: Method::Delete,
            url: url.into(),
            headers: Vec::new(),
            body: Body::Empty,
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

pub struct Response {
    pub status: u16,
    pub body: Box<dyn Read + Send>,
}

impl Response {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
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
        let result = match request.method {
            Method::Get | Method::Delete => {
                let mut b = if request.method == Method::Get {
                    self.agent.get(&request.url)
                } else {
                    self.agent.delete(&request.url)
                };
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
                };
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
        let reader = response.into_body().into_reader();
        Ok(Response {
            status,
            body: Box::new(reader),
        })
    }
}
