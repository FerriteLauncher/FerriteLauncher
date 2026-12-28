//! In-memory transport for tests.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Mutex;

use crate::{NetError, Request, Response, Transport};

/// Serves canned responses by URL and records every request.
type Routes = HashMap<String, Vec<(u16, Vec<u8>)>>;

#[derive(Default)]
pub struct MemoryTransport {
    routes: Mutex<Routes>,
    requests: Mutex<Vec<Request>>,
}

impl MemoryTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Always answer `url` with `status` and `body`.
    pub fn route(&self, url: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.routes
            .lock()
            .unwrap()
            .insert(url.to_owned(), vec![(status, body.into())]);
    }

    /// Answer `url` with each response in turn; the last one repeats.
    pub fn route_sequence(&self, url: &str, responses: Vec<(u16, Vec<u8>)>) {
        assert!(!responses.is_empty());
        self.routes
            .lock()
            .unwrap()
            .insert(url.to_owned(), responses);
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    pub fn request_count(&self, url: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.url == url)
            .count()
    }
}

impl Transport for MemoryTransport {
    fn send(&self, request: Request) -> Result<Response, NetError> {
        let url = request.url.clone();
        self.requests.lock().unwrap().push(request);
        let mut routes = self.routes.lock().unwrap();
        let Some(queue) = routes.get_mut(&url) else {
            return Ok(Response {
                status: 404,
                headers: Vec::new(),
                body: Box::new(Cursor::new(Vec::new())),
            });
        };
        let (status, body) = if queue.len() > 1 {
            queue.remove(0)
        } else {
            queue[0].clone()
        };
        Ok(Response {
            status,
            headers: Vec::new(),
            body: Box::new(Cursor::new(body)),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Body, Client};

    #[test]
    fn serves_routes_and_404() {
        let t = Arc::new(MemoryTransport::new());
        t.route("http://a/x", 200, b"{\"k\":1}".to_vec());
        let c = Client::new(t.clone());
        let v: serde_json::Value = c.get_json("http://a/x").unwrap();
        assert_eq!(v["k"], 1);
        assert!(matches!(
            c.get_bytes("http://a/missing"),
            Err(NetError::Status { status: 404, .. })
        ));
        assert_eq!(t.request_count("http://a/x"), 1);
    }

    #[test]
    fn json_response_keeps_error_status() {
        let t = Arc::new(MemoryTransport::new());
        t.route(
            "http://a/p",
            400,
            b"{\"error\":\"authorization_pending\"}".to_vec(),
        );
        let c = Client::new(t);
        let r = c
            .send_json(Request::post("http://a/p", Body::Form(vec![])))
            .unwrap();
        assert_eq!(r.status, 400);
        assert_eq!(r.value["error"], "authorization_pending");
    }

    #[test]
    fn sequences_advance() {
        let t = Arc::new(MemoryTransport::new());
        t.route_sequence("u", vec![(500, vec![]), (200, b"ok".to_vec())]);
        let c = Client::new(t);
        assert!(c.get_bytes("u").is_err());
        assert_eq!(c.get_bytes("u").unwrap(), b"ok");
        assert_eq!(c.get_bytes("u").unwrap(), b"ok");
    }
}
