//! Blocking HTTP client for one server.
//!
//! - Sends `Authorization: Bearer <token>` when a token is set, and never an
//!   `Origin` header (a request with no `Origin` is not a browser page's, so
//!   the server's cross-site checks pass; WebSockets are different, see
//!   `PLAN.md` §4.3).
//! - Non-2xx answers become [`ClientError::Server`] from the error envelope.
//! - Like `jsonRequest` in `client.ts`: a 30 s default deadline, and one
//!   transient retry after 300 ms for a network failure or a 503
//!   `DAEMON_UNAVAILABLE`/`DAEMON_TIMEOUT`, unless the call opts out
//!   (sends must; see `send.rs`).
//!
//! Every method blocks. Run them on [`crate::Workers`], never on the UI
//! thread.

use std::fmt;
use std::io::Read;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::ClientError;
use crate::secret::Secret;

/// `DEFAULT_REQUEST_TIMEOUT_MS`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// `SANDBOX_START_REQUEST_TIMEOUT_MS`: calls that may start a sandbox daemon.
pub const SANDBOX_START_TIMEOUT: Duration = Duration::from_secs(60);
/// `TRANSIENT_RETRY_DELAY_MS`.
pub const TRANSIENT_RETRY_DELAY: Duration = Duration::from_millis(300);
/// TCP connect deadline for REST calls (the SSE stream uses its own 2 s).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Error bodies are read up to this size.
const ERROR_BODY_LIMIT: u64 = 64 * 1024;
/// JSON bodies are read up to this size (session details can be large).
const JSON_BODY_LIMIT: u64 = 256 * 1024 * 1024;

/// HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

/// Per-call options.
#[derive(Debug, Clone, Copy)]
pub struct CallOptions {
    pub timeout: Duration,
    /// Allow the one transient retry.
    pub retry: bool,
}

impl Default for CallOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            retry: true,
        }
    }
}

impl CallOptions {
    pub fn timeout(timeout: Duration) -> Self {
        Self {
            timeout,
            ..Self::default()
        }
    }

    pub fn no_retry(mut self) -> Self {
        self.retry = false;
        self
    }
}

struct Inner {
    base: String,
    agent: ureq::Agent,
    token: RwLock<Option<Secret>>,
}

/// A cheap-to-clone handle to one server.
#[derive(Clone)]
pub struct HttpClient {
    inner: Arc<Inner>,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("base", &self.inner.base)
            .field("has_token", &self.token().is_some())
            .finish()
    }
}

/// The ureq agent every client and stream shares the configuration of:
/// rustls with the ring provider and the platform verifier, statuses as
/// values (not errors), no redirects (a redirect is a login wall).
/// `ring` is deprecated in rustls 0.23.48+ only because it lacks
/// post-quantum key exchange; it avoids aws-lc-rs's C/cmake build on
/// Windows and is already in the workspace. Revisit with the GPUI upgrade.
pub(crate) fn build_agent(connect: Duration) -> ureq::Agent {
    build_agent_with(connect, 0, None)
}

/// [`build_agent`] with redirects and an overall timeout.
#[allow(deprecated)]
pub(crate) fn build_agent_with(
    connect: Duration,
    redirects: u32,
    global: Option<Duration>,
) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(redirects)
        .timeout_connect(Some(connect))
        .timeout_global(global)
        .user_agent(concat!("pichamber-native/", env!("CARGO_PKG_VERSION")))
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

pub(crate) fn map_ureq_error(error: ureq::Error) -> ClientError {
    match error {
        ureq::Error::Timeout(_) => ClientError::Timeout,
        ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => ClientError::Timeout,
        ureq::Error::BadUri(uri) => ClientError::Invalid(format!("bad url {uri}")),
        other => ClientError::Network(other.to_string()),
    }
}

/// Seconds from a `Retry-After` header (delta-seconds form only).
pub(crate) fn retry_after_header(headers: &ureq::http::HeaderMap) -> Option<f64> {
    headers
        .get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
}

/// Encode one query component (RFC 3986 unreserved set kept).
pub fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `?a=1&b=2` for the non-empty pairs, or `""`.
pub fn query_string(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (key, value) in pairs {
        out.push(if out.is_empty() { '?' } else { '&' });
        out.push_str(&encode_component(key));
        out.push('=');
        out.push_str(&encode_component(value));
    }
    out
}

/// A binary answer from [`HttpClient::get_bytes`] or [`fetch_bytes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BytesResponse {
    /// 2xx or 304 (other statuses are errors).
    pub status: u16,
    /// `Content-Type` without parameters, lowercased.
    pub content_type: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// At most `limit` bytes; see `oversized`.
    pub body: Vec<u8>,
    /// The body was longer than `limit` (the rest was not read).
    pub oversized: bool,
}

fn header_string(headers: &ureq::http::HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// One GET returning raw bytes. `auth` is sent as `Authorization` when set
/// (only ever for the server's own origin). 304 is returned as a success
/// with an empty body; other non-2xx answers become errors. No retry.
pub(crate) fn fetch_bytes(
    agent: &ureq::Agent,
    url: &str,
    auth: Option<&str>,
    headers: &[(&str, &str)],
    limit: u64,
    timeout: Duration,
) -> Result<BytesResponse, ClientError> {
    let mut builder = agent
        .get(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Accept", "image/*,*/*;q=0.8");
    if let Some(auth) = auth {
        builder = builder.header("Authorization", auth);
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let mut response = builder.call().map_err(map_ureq_error)?;
    let status = response.status().as_u16();
    let head = response.headers();
    let retry_after = retry_after_header(head);
    let content_type = header_string(head, "content-type").map(|v| {
        v.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    });
    let etag = header_string(head, "etag");
    let last_modified = header_string(head, "last-modified");
    if status != 304 && !(200..300).contains(&status) {
        let text = read_limited(response.body_mut().as_reader(), ERROR_BODY_LIMIT);
        return Err(ClientError::from_response(status, &text, retry_after));
    }
    let mut body = Vec::new();
    if status != 304 && status != 204 {
        response
            .body_mut()
            .as_reader()
            .take(limit.saturating_add(1))
            .read_to_end(&mut body)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut {
                    ClientError::Timeout
                } else {
                    ClientError::Network(e.to_string())
                }
            })?;
    }
    let oversized = body.len() as u64 > limit;
    if oversized {
        body.truncate(limit as usize);
    }
    Ok(BytesResponse {
        status,
        content_type,
        etag,
        last_modified,
        body,
        oversized,
    })
}

/// A raw successful answer.
pub(crate) struct RawResponse {
    pub status: u16,
    pub body: String,
}

impl HttpClient {
    /// `base` is the server origin, e.g. `http://127.0.0.1:3902` (a trailing
    /// slash is dropped).
    pub fn new(base: impl Into<String>, token: Option<Secret>) -> Self {
        let mut base = base.into();
        while base.ends_with('/') {
            base.pop();
        }
        Self {
            inner: Arc::new(Inner {
                base,
                agent: build_agent(CONNECT_TIMEOUT),
                token: RwLock::new(token),
            }),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.inner.base
    }

    /// The shared ureq agent, for calls `attempt` cannot make (raw uploads).
    pub(crate) fn agent(&self) -> &ureq::Agent {
        &self.inner.agent
    }

    /// Whether the base URL names this machine (`127.0.0.0/8`, `::1`,
    /// `localhost`). Loopback servers get the short reconnect delays.
    pub fn is_loopback(&self) -> bool {
        is_loopback_url(&self.inner.base)
    }

    pub fn token(&self) -> Option<Secret> {
        self.inner
            .token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Replace the bearer token (after login, pairing or a local restart).
    pub fn set_token(&self, token: Option<Secret>) {
        *self
            .inner
            .token
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = token;
    }

    pub(crate) fn url(&self, path: &str, query: &[(&str, &str)]) -> String {
        format!("{}{}{}", self.inner.base, path, query_string(query))
    }

    /// One attempt; the body is JSON when `body` is set.
    fn attempt(
        &self,
        method: Method,
        url: &str,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<RawResponse, ClientError> {
        let agent = &self.inner.agent;
        let auth = self.token().map(|t| format!("Bearer {}", t.expose()));
        macro_rules! prepare {
            ($builder:expr) => {{
                let mut b = $builder
                    .config()
                    .timeout_global(Some(timeout))
                    .build()
                    .header("Accept", "application/json");
                if let Some(auth) = &auth {
                    b = b.header("Authorization", auth.as_str());
                }
                b
            }};
        }
        let result = match (method, body) {
            (Method::Get, _) => prepare!(agent.get(url)).call(),
            // Some DELETE routes (Git branches, remotes, worktrees) read a JSON body.
            (Method::Delete, Some(b)) => {
                send(prepare!(agent.delete(url)).force_send_body(), Some(b))
            }
            (Method::Delete, None) => prepare!(agent.delete(url)).call(),
            (Method::Post, b) => send(prepare!(agent.post(url)), b),
            (Method::Put, b) => send(prepare!(agent.put(url)), b),
            (Method::Patch, b) => send(prepare!(agent.patch(url)), b),
        };
        let mut response = result.map_err(map_ureq_error)?;
        let status = response.status().as_u16();
        let retry_after = retry_after_header(response.headers());
        if !(200..300).contains(&status) {
            let text = read_limited(response.body_mut().as_reader(), ERROR_BODY_LIMIT);
            return Err(ClientError::from_response(status, &text, retry_after));
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(JSON_BODY_LIMIT)
            .read_to_end(&mut bytes)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut {
                    ClientError::Timeout
                } else {
                    ClientError::Network(e.to_string())
                }
            })?;
        let body =
            String::from_utf8(bytes).map_err(|_| ClientError::protocol("body is not UTF-8"))?;
        Ok(RawResponse { status, body })
    }

    /// Request with the transient retry policy.
    pub(crate) fn raw(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&[u8]>,
        options: CallOptions,
    ) -> Result<RawResponse, ClientError> {
        let url = self.url(path, query);
        let attempts = if options.retry { 2 } else { 1 };
        let mut last = None;
        for attempt in 0..attempts {
            if attempt > 0 {
                std::thread::sleep(TRANSIENT_RETRY_DELAY);
            }
            match self.attempt(method, &url, body, options.timeout) {
                Ok(response) => return Ok(response),
                Err(error) if error.is_transient() => last = Some(error),
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or(ClientError::Timeout))
    }

    /// JSON request returning a typed body.
    pub fn json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&B>,
        options: CallOptions,
    ) -> Result<T, ClientError> {
        let encoded = encode_body(body)?;
        let response = self.raw(method, path, query, encoded.as_deref(), options)?;
        if response.status == 204 || response.body.is_empty() {
            return serde_json::from_str("null").map_err(|_| ClientError::protocol("empty body"));
        }
        serde_json::from_str(&response.body).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// GET returning raw bytes and validators, with the server's auth and
    /// the transient retry policy. `headers` are extra request headers
    /// (`If-None-Match`, `If-Modified-Since`). 304 is a success with an
    /// empty body. Bodies past `limit` set `oversized`.
    pub fn get_bytes(
        &self,
        path: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        limit: u64,
        options: CallOptions,
    ) -> Result<BytesResponse, ClientError> {
        let url = self.url(path, query);
        let attempts = if options.retry { 2 } else { 1 };
        let mut last = None;
        for attempt in 0..attempts {
            if attempt > 0 {
                std::thread::sleep(TRANSIENT_RETRY_DELAY);
            }
            let auth = self.token().map(|t| format!("Bearer {}", t.expose()));
            match fetch_bytes(
                &self.inner.agent,
                &url,
                auth.as_deref(),
                headers,
                limit,
                options.timeout,
            ) {
                Ok(response) => return Ok(response),
                Err(error) if error.is_transient() => last = Some(error),
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or(ClientError::Timeout))
    }

    /// Request whose 2xx body is ignored (204 routes).
    pub fn empty<B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&B>,
        options: CallOptions,
    ) -> Result<(), ClientError> {
        let encoded = encode_body(body)?;
        self.raw(method, path, query, encoded.as_deref(), options)
            .map(|_| ())
    }
}

fn encode_body<B: Serialize + ?Sized>(body: Option<&B>) -> Result<Option<Vec<u8>>, ClientError> {
    body.map(serde_json::to_vec)
        .transpose()
        .map_err(|e| ClientError::Invalid(e.to_string()))
}

fn send(
    builder: ureq::RequestBuilder<ureq::typestate::WithBody>,
    body: Option<&[u8]>,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    match body {
        Some(bytes) => builder
            .header("Content-Type", "application/json")
            .send(bytes),
        None => builder.send_empty(),
    }
}

fn read_limited(reader: impl Read, limit: u64) -> String {
    let mut bytes = Vec::new();
    let _ = reader.take(limit).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Host part of `scheme://host[:port]/...`, without brackets.
pub fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    if let Some(stripped) = authority.strip_prefix('[') {
        return stripped.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

/// See [`HttpClient::is_loopback`].
pub fn is_loopback_url(url: &str) -> bool {
    let host = url_host(url).to_ascii_lowercase();
    host == "localhost"
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding() {
        assert_eq!(query_string(&[]), "");
        assert_eq!(
            query_string(&[("directory", "/a b/ü"), ("limit", "5")]),
            "?directory=%2Fa%20b%2F%C3%BC&limit=5"
        );
    }

    #[test]
    fn loopback_detection() {
        assert!(is_loopback_url("http://127.0.0.1:3902"));
        assert!(is_loopback_url("http://localhost/"));
        assert!(is_loopback_url("http://[::1]:80/x"));
        assert!(!is_loopback_url("https://example.com"));
        assert!(!is_loopback_url("http://192.168.1.4:3000"));
        assert_eq!(url_host("https://u:p@h.example:443/p"), "h.example");
    }

    #[test]
    fn debug_hides_token() {
        let client = HttpClient::new("http://127.0.0.1:1/", Some(Secret::new("oc_client_x")));
        assert_eq!(client.base_url(), "http://127.0.0.1:1");
        assert!(!format!("{client:?}").contains("oc_client"));
    }
}
