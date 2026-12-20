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

use std::collections::BTreeMap;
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
    /// Sanitized extra headers (never `Authorization`), sent on every request.
    headers: BTreeMap<String, String>,
    /// Set once the server answered 401: the credentials stopped working.
    rejected: std::sync::atomic::AtomicBool,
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
            .field("extra_headers", &self.inner.headers.len())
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
        Self::with_headers(base, token, BTreeMap::new())
    }

    /// [`HttpClient::new`] plus extra request headers (e.g. Cloudflare Access
    /// service-token headers) sent on every request this client or its event
    /// stream makes. They pass through
    /// [`crate::hosts::sanitize_request_headers`], so `Authorization` and
    /// malformed names or values are dropped and can never override the
    /// bearer token.
    pub fn with_headers(
        base: impl Into<String>,
        token: Option<Secret>,
        headers: BTreeMap<String, String>,
    ) -> Self {
        let mut base = base.into();
        while base.ends_with('/') {
            base.pop();
        }
        Self {
            inner: Arc::new(Inner {
                base,
                agent: build_agent(CONNECT_TIMEOUT),
                token: RwLock::new(token),
                headers: crate::hosts::sanitize_request_headers(&headers),
                rejected: Default::default(),
            }),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.inner.base
    }

    /// Whether the server has answered a request with 401 (the token is missing, expired or
    /// revoked).
    pub fn auth_rejected(&self) -> bool {
        self.inner
            .rejected
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The shared ureq agent, for calls `attempt` cannot make (raw uploads).
    pub(crate) fn agent(&self) -> &ureq::Agent {
        &self.inner.agent
    }

    /// The sanitized extra headers (proxy or service-token headers) sent with every request.
    pub fn request_headers(&self) -> &BTreeMap<String, String> {
        &self.inner.headers
    }

    /// The sanitized extra headers, for requests built outside `attempt`.
    pub(crate) fn extra_headers(&self) -> &BTreeMap<String, String> {
        &self.inner.headers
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
                for (name, value) in &self.inner.headers {
                    b = b.header(name.as_str(), value.as_str());
                }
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
        if status == 401 {
            self.inner
                .rejected
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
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
        // Client headers first; the caller's validators follow.
        let all_headers: Vec<(&str, &str)> = self
            .inner
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .chain(headers.iter().copied())
            .collect();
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
                &all_headers,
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

    use std::io::Write as _;
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    /// Serve one connection with `status`/`body`; the thread returns the
    /// request head, lowercased.
    fn serve_head(status: &'static str, body: &'static str) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            String::from_utf8_lossy(&raw).to_ascii_lowercase()
        });
        (url, handle)
    }

    fn cf_headers() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("CF-Access-Client-Id".to_owned(), "id.access".to_owned()),
            ("CF-Access-Client-Secret".to_owned(), "s3cret".to_owned()),
        ])
    }

    fn header_count(head: &str, name: &str) -> usize {
        head.lines()
            .filter(|l| l.starts_with(&format!("{name}:")))
            .count()
    }

    #[test]
    fn json_request_carries_extra_headers() {
        let (url, server) = serve_head("200 OK", "{}");
        let client = HttpClient::with_headers(url, Some(Secret::new("tok")), cf_headers());
        let _: serde_json::Value = client
            .json(Method::Get, "/x", &[], None::<&()>, CallOptions::default())
            .unwrap();
        let head = server.join().unwrap();
        assert!(head.contains("cf-access-client-id: id.access"));
        assert!(head.contains("cf-access-client-secret: s3cret"));
        assert!(head.contains("authorization: bearer tok"));
    }

    #[test]
    fn get_bytes_carries_extra_and_caller_headers() {
        let (url, server) = serve_head("200 OK", "{}");
        let client = HttpClient::with_headers(url, None, cf_headers());
        client
            .get_bytes(
                "/x",
                &[],
                &[("If-None-Match", "\"v1\"")],
                1024,
                CallOptions::default(),
            )
            .unwrap();
        let head = server.join().unwrap();
        assert!(head.contains("cf-access-client-id: id.access"));
        assert!(head.contains("if-none-match: \"v1\""));
    }

    #[test]
    fn forbidden_headers_are_dropped_and_the_token_wins() {
        let (url, server) = serve_head("200 OK", "{}");
        let mut headers = cf_headers();
        headers.insert("Authorization".to_owned(), "Bearer evil".to_owned());
        headers.insert("bad\nname".to_owned(), "v".to_owned());
        let client = HttpClient::with_headers(url, Some(Secret::new("tok")), headers);
        assert_eq!(client.extra_headers().len(), 2);
        let _: serde_json::Value = client
            .json(Method::Get, "/x", &[], None::<&()>, CallOptions::default())
            .unwrap();
        let head = server.join().unwrap();
        assert_eq!(header_count(&head, "authorization"), 1);
        assert!(head.contains("authorization: bearer tok"));
        assert!(!head.contains("evil"));
    }

    #[test]
    fn debug_shows_only_the_header_count() {
        let client = HttpClient::with_headers("http://127.0.0.1:1", None, cf_headers());
        let text = format!("{client:?}");
        assert!(text.contains("extra_headers: 2"));
        assert!(!text.contains("CF-Access"));
        assert!(!text.contains("s3cret"));
    }

    #[test]
    fn upload_carries_extra_headers() {
        let (url, server) = serve_head("201 Created", "{}");
        let client = HttpClient::with_headers(url, None, cf_headers());
        let _ = client.upload_attachment(
            std::io::Cursor::new(Vec::new()),
            0,
            "a.txt",
            "text/plain",
            &mut |_, _| {},
            &std::sync::atomic::AtomicBool::new(false),
        );
        let head = server.join().unwrap();
        assert!(head.contains("cf-access-client-id: id.access"));
    }

    #[test]
    fn event_stream_carries_extra_headers() {
        use crate::inbox::Inbox;
        use crate::stream::{EventStream, ResumePoint, StreamConfig};
        let (url, server) = serve_head("401 Unauthorized", "{}");
        let client = HttpClient::with_headers(url, Some(Secret::new("tok")), cf_headers());
        let stream = EventStream::start(
            client,
            std::sync::Arc::new(Inbox::<()>::new()),
            std::sync::Arc::new(ResumePoint::default),
            StreamConfig::default(),
        );
        let head = server.join().unwrap();
        stream.stop();
        assert!(head.contains("cf-access-client-id: id.access"));
        assert!(head.contains("authorization: bearer tok"));
    }
}
