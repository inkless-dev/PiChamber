//! Minimal WHATWG-style URL handling for saved hosts.
//!
//! Ports `normalizeHostUrl` (`packages/electron/main.mjs`),
//! `resolveDesktopHostUrl` and `redactSensitiveUrl`
//! (`packages/ui/src/lib/desktopHosts.ts`) without a URL dependency.
//!
//! Handled like `new URL(..).toString()`: lowercase scheme and host,
//! default port dropped, empty path becomes `/`, dot segments resolved,
//! fragment dropped, userinfo and query kept. Deliberately stricter than the
//! browser: embedded whitespace and non-ASCII hosts (IDN, which a browser
//! would punycode) are rejected rather than re-encoded.

/// A parsed `http`, `https`, `ws` or `wss` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParsedUrl {
    pub scheme: String,
    pub userinfo: Option<String>,
    /// Lowercase; IPv6 keeps its brackets.
    pub host: String,
    pub port: Option<u16>,
    /// Always starts with `/`.
    pub path: String,
    pub query: Option<String>,
}

impl ParsedUrl {
    /// `scheme://host[:port]` (no userinfo), like `URL.origin`.
    pub fn origin(&self) -> String {
        let mut out = format!("{}://{}", self.scheme, self.host);
        if let Some(port) = self.port {
            out.push_str(&format!(":{port}"));
        }
        out
    }

    pub fn serialize(&self) -> String {
        let mut out = format!("{}://", self.scheme);
        if let Some(userinfo) = &self.userinfo {
            out.push_str(userinfo);
            out.push('@');
        }
        out.push_str(&self.host);
        if let Some(port) = self.port {
            out.push_str(&format!(":{port}"));
        }
        out.push_str(&self.path);
        if let Some(query) = &self.query {
            out.push('?');
            out.push_str(query);
        }
        out
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    }
}

fn valid_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
    }
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~'))
}

fn normalize_path(path: &str) -> String {
    if path.is_empty() {
        return "/".to_owned();
    }
    let segments: Vec<&str> = path.split('/').collect();
    let last = segments.len() - 1;
    let mut out: Vec<&str> = Vec::new();
    for (index, segment) in segments.iter().enumerate().skip(1) {
        match *segment {
            "." => {
                if index == last {
                    out.push("");
                }
            }
            ".." => {
                out.pop();
                if index == last {
                    out.push("");
                }
            }
            other => out.push(other),
        }
    }
    format!("/{}", out.join("/"))
}

/// Parse `raw` (trimmed); only `http`, `https`, `ws` and `wss`.
pub(super) fn parse(raw: &str) -> Option<ParsedUrl> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or("");
    let (before_query, query) = match rest.split_once('?') {
        Some((head, query)) => (head, Some(query.to_owned())),
        None => (rest, None),
    };
    let before_query = before_query.replace('\\', "/");
    let (authority, path) = match before_query.find('/') {
        Some(index) => (&before_query[..index], &before_query[index..]),
        None => (before_query.as_str(), ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo.to_owned()), hostport),
        None => (None, authority),
    };
    let (host, port_text) = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        let tail = &hostport[end + 1..];
        let port = match tail {
            "" => "",
            _ => tail.strip_prefix(':')?,
        };
        (&hostport[..=end], port)
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) => (host, port),
            None => (hostport, ""),
        }
    };
    let host = host.to_ascii_lowercase();
    if !valid_host(&host) {
        return None;
    }
    let port = if port_text.is_empty() {
        None
    } else if port_text.chars().all(|c| c.is_ascii_digit()) {
        Some(port_text.parse::<u16>().ok()?)
    } else {
        return None;
    };
    let port = port.filter(|p| Some(*p) != default_port(&scheme));
    Some(ParsedUrl {
        scheme,
        userinfo,
        host,
        port,
        path: normalize_path(path),
        query,
    })
}

/// `normalizeHostUrl` of `main.mjs`: `http`/`https` only, fragment dropped,
/// serialised like `URL.toString()`. `None` for anything else.
pub fn normalize_host_url(raw: &str) -> Option<String> {
    let parsed = parse(raw)?;
    matches!(parsed.scheme.as_str(), "http" | "https").then(|| parsed.serialize())
}

/// How [`resolve_host_url`] read a typed address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostUrlKind {
    NormalHost,
    /// `/connect?t=…`: save the origin and redeem the link.
    TunnelConnectLink,
}

/// `DesktopHostUrlResolution`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostUrlResolution {
    pub persisted_url: String,
    pub redeem_url: Option<String>,
    pub kind: HostUrlKind,
}

/// `resolveDesktopHostUrl`.
pub fn resolve_host_url(raw: &str) -> Option<HostUrlResolution> {
    let normalized = normalize_host_url(raw)?;
    let parsed = parse(&normalized)?;
    let path = parsed.path.trim_end_matches('/');
    let has_t = parsed.query.as_deref().is_some_and(|q| {
        q.split('&')
            .any(|p| p.split('=').next().is_some_and(|k| form_decode(k) == "t"))
    });
    if path == "/connect" && has_t {
        return Some(HostUrlResolution {
            persisted_url: parsed.origin(),
            redeem_url: Some(normalized),
            kind: HostUrlKind::TunnelConnectLink,
        });
    }
    Some(HostUrlResolution {
        persisted_url: normalized,
        redeem_url: None,
        kind: HostUrlKind::NormalHost,
    })
}

fn form_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `/^(t|.*(?:token|auth|secret|api).*)$/i`.
fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower == "t"
        || ["token", "auth", "secret", "api"]
            .iter()
            .any(|needle| lower.contains(needle))
}

/// `redactSensitiveUrl`: drop userinfo and replace the values of
/// credential-looking query keys with `[REDACTED]`. Unparseable input is
/// returned unchanged.
pub fn redact_sensitive_url(raw: &str) -> String {
    let Some(mut url) = parse(raw).filter(|u| matches!(u.scheme.as_str(), "http" | "https")) else {
        return raw.to_owned();
    };
    url.userinfo = None;
    if let Some(query) = &url.query {
        let mut pairs: Vec<(String, String)> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|pair| match pair.split_once('=') {
                Some((key, value)) => (form_decode(key), form_decode(value)),
                None => (form_decode(pair), String::new()),
            })
            .collect();
        let mut changed = false;
        let mut seen: Vec<String> = Vec::new();
        for (key, _) in pairs.clone() {
            if seen.contains(&key) {
                continue;
            }
            seen.push(key.clone());
            if !is_sensitive_key(&key) {
                continue;
            }
            // URLSearchParams.set: first occurrence replaced, the rest dropped.
            let mut first = true;
            pairs.retain_mut(|(k, v)| {
                if *k != key {
                    return true;
                }
                if first {
                    first = false;
                    *v = "[REDACTED]".to_owned();
                    true
                } else {
                    false
                }
            });
            changed = true;
        }
        if changed {
            let encoded: Vec<String> = pairs
                .iter()
                .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
                .collect();
            url.query = Some(encoded.join("&"));
        }
    }
    url.serialize()
}

/// `<url>/<suffix>` with one trailing slash of the path dropped and the
/// query kept (`buildHealthUrl`, `buildVersionUrl`, `buildSessionStatusUrl`).
pub(super) fn endpoint_url(url: &str, suffix: &str) -> Option<String> {
    let mut parsed = parse(url)?;
    let trimmed = parsed
        .path
        .strip_suffix('/')
        .unwrap_or(&parsed.path)
        .to_owned();
    parsed.path = format!("{trimmed}{suffix}");
    Some(parsed.serialize())
}

/// Hostname (lowercase, no brackets) of a URL.
pub(super) fn hostname(raw: &str) -> Option<String> {
    let parsed = parse(raw)?;
    Some(parsed.host.trim_matches(['[', ']']).to_owned())
}
