//! Open requests (`session.openUrl`): something on the server machine asked
//! PiChamber to show the person a URL (`lib/pi/open-request.ts`,
//! `OpenRequestAlerts.tsx`, `browserRoute.ts`' loopback rule).
//!
//! Nothing opens by itself: every device asks first, so a page nobody
//! expected never loads unseen. This module makes the decisions; the view
//! shows the prompt and opens the URL.
//!
//! `OpenUrlPayload::attributed` is not read by React either (every request
//! asks); it is carried for the daemon's own bookkeeping.

use std::collections::VecDeque;

use pc_protocol::payloads::OpenUrlPayload;

use crate::js::{slice_utf16, utf16_len};

/// A request older than this (server clock) is not shown at all; it was missed.
pub const OPEN_REQUEST_NOTICE_MS: f64 = 10.0 * 60_000.0;
/// Request ids remembered to show each once (the replay log can resend).
pub const SEEN_LIMIT: usize = 200;
/// How long an info-only prompt (this device cannot open it) stays.
pub const INFO_ONLY_DURATION_MS: u64 = 15_000;

/// Where a request opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRequestTarget {
    /// A server-local address: the PiChamber browser, through the server.
    Panel,
    /// Anything else: the device's own browser.
    External,
}

/// The parts of an http(s) URL the rules read (a subset of WHATWG `URL`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl {
    /// `host[:port]`, lowercase, default port dropped.
    pub host: String,
    /// Lowercase host without the port (`[::1]` keeps its brackets).
    pub hostname: String,
    /// Always starts with `/`.
    pub pathname: String,
}

/// Parse an `http:` or `https:` URL; `None` for anything else or for a
/// malformed authority (empty host, bad port, spaces).
pub fn parse_http_url(url: &str) -> Option<HttpUrl> {
    let colon = url.find(':')?;
    let scheme = url[..colon].to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = url[colon + 1..].trim_start_matches(['/', '\\']);
    // The WHATWG parser accepts any number of slashes after a special scheme.
    if url[colon + 1..].len() == rest.len() {
        return None;
    }
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let tail = &rest[end..];
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let (hostname, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let close = stripped.find(']')?;
        let host = &authority[..close + 2];
        let after = &stripped[close + 1..];
        (host.to_owned(), after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_owned(), Some(p)),
            None => (authority.to_owned(), None),
        }
    };
    let hostname = hostname.to_ascii_lowercase();
    if hostname.is_empty()
        || hostname.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '^' | '%')
        })
    {
        return None;
    }
    let port = match port {
        None | Some("") => None,
        Some(p) => {
            if !p.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n: u32 = p.parse().ok()?;
            if n > 65_535 {
                return None;
            }
            let default = if scheme == "http" { 80 } else { 443 };
            (n != default).then_some(n)
        }
    };
    let host = match port {
        Some(n) => format!("{hostname}:{n}"),
        None => hostname.clone(),
    };
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    let path = tail[..path_end].replace('\\', "/");
    Some(HttpUrl {
        host,
        hostname,
        pathname: if path.is_empty() {
            "/".to_owned()
        } else {
            path
        },
    })
}

/// `isLoopbackBrowserUrl`: reaches only something on the machine that
/// resolves it (localhost and friends).
pub fn is_loopback_url(url: &str) -> bool {
    parse_http_url(url).is_some_and(|u| {
        matches!(
            u.hostname.as_str(),
            "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "[::1]"
        )
    })
}

/// `resolveOpenRequestTarget`.
pub fn resolve_open_request_target(url: &str) -> OpenRequestTarget {
    if is_loopback_url(url) {
        OpenRequestTarget::Panel
    } else {
        OpenRequestTarget::External
    }
}

/// The decision for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenRequestDecision {
    pub show_notice: bool,
    pub target: OpenRequestTarget,
}

/// `decideOpenRequest`: age is on the server's own clock, so device clock
/// skew does not matter.
pub fn decide_open_request(created_at: f64, server_now: f64, url: &str) -> OpenRequestDecision {
    OpenRequestDecision {
        show_notice: (server_now - created_at).max(0.0) <= OPEN_REQUEST_NOTICE_MS,
        target: resolve_open_request_target(url),
    }
}

/// What the notice says on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequestPrompt {
    pub title: String,
    pub description: String,
    /// False when this device cannot show it: the notice only informs (and
    /// goes away after [`INFO_ONLY_DURATION_MS`]); otherwise it stays until
    /// answered, with Open and Dismiss.
    pub can_open: bool,
}

/// `describeOpenRequestPrompt`. `is_mobile`: a phone-sized layout, which has
/// no PiChamber browser.
pub fn describe_open_request_prompt(
    label: &str,
    target: OpenRequestTarget,
    is_mobile: bool,
) -> OpenRequestPrompt {
    if target == OpenRequestTarget::External {
        return OpenRequestPrompt {
            title: "Open this page?".into(),
            description: format!("{label}. Opens in your browser."),
            can_open: true,
        };
    }
    if is_mobile {
        return OpenRequestPrompt {
            title: "A page is ready to view".into(),
            description: format!("{label}. Open PiChamber on a larger screen to view it."),
            can_open: false,
        };
    }
    OpenRequestPrompt {
        title: "Open this page?".into(),
        description: format!("{label}. Opens in the PiChamber browser."),
        can_open: true,
    }
}

/// `describeOpenRequestUrl`: host and path without the query, cut to 80
/// characters with `…`; a URL that does not parse is cut to 80 characters.
pub fn describe_open_request_url(url: &str) -> String {
    match parse_http_url(url) {
        Some(parsed) => {
            let path = if parsed.pathname == "/" {
                ""
            } else {
                parsed.pathname.as_str()
            };
            let label = format!("{}{path}", parsed.host);
            if utf16_len(&label) > 80 {
                format!("{}…", slice_utf16(&label, 79))
            } else {
                label
            }
        }
        None => slice_utf16(url, 80).to_owned(),
    }
}

/// `text.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, ' ')`: colored output puts
/// an escape right before the URL.
fn replace_csi(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{1b}' && chars.get(i + 1) == Some(&'[') {
            let mut at = i + 2;
            while chars
                .get(at)
                .is_some_and(|c| c.is_ascii_digit() || *c == ';' || *c == '?')
            {
                at += 1;
            }
            while chars.get(at).is_some_and(|c| (' '..='/').contains(c)) {
                at += 1;
            }
            if chars.get(at).is_some_and(|c| ('@'..='~').contains(c)) {
                out.push(' ');
                i = at + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `extractOpenableUrls`: the http(s) URLs in free text (an extension
/// notice), unique, in order, at most `limit`. Escape sequences count as
/// separators, and trailing punctuation unlikely to belong to the URL is
/// dropped.
pub fn extract_openable_urls(text: &str, limit: usize) -> Vec<String> {
    let text = replace_csi(text);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let lower = text.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() && out.len() < limit {
        let (at, _) = chars[i];
        let boundary = i == 0 || !is_word_char(chars[i - 1].1);
        let here = &lower[at..];
        let prefix = if here.starts_with("https://") {
            Some(8)
        } else if here.starts_with("http://") {
            Some(7)
        } else {
            None
        };
        let Some(prefix) = prefix.filter(|_| boundary) else {
            i += 1;
            continue;
        };
        // `[^\s<>"'`\u0000-\u001f]+`
        let mut end = at + prefix;
        let mut j = i + prefix;
        while j < chars.len() {
            let c = chars[j].1;
            if crate::js::is_js_space(c)
                || matches!(c, '<' | '>' | '"' | '\'' | '`')
                || (c as u32) < 32
            {
                break;
            }
            end = chars[j].0 + c.len_utf8();
            j += 1;
        }
        let raw = &text[at..end];
        i = j.max(i + 1);
        let cleaned =
            raw.trim_end_matches([')', ',', '.', ';', ':', '!', '?', '\'', '"', '`', ']']);
        if parse_http_url(cleaned).is_none() || out.iter().any(|u| u == cleaned) {
            continue;
        }
        out.push(cleaned.to_owned());
    }
    out
}

/// Shows each request once and drops the stale ones: the state behind
/// `OpenRequestAlerts`.
#[derive(Debug, Clone, Default)]
pub struct OpenRequests {
    seen: VecDeque<String>,
}

/// A request to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequestNotice {
    /// A stable key for the toast (`open-request:<id>`).
    pub toast_id: String,
    pub url: String,
    pub target: OpenRequestTarget,
    pub prompt: OpenRequestPrompt,
}

impl OpenRequests {
    pub fn new() -> Self {
        Self::default()
    }

    /// One `session.openUrl` event. `None` when it was seen before (the
    /// replay log can resend after a reconnect) or is too old to show.
    pub fn handle(
        &mut self,
        payload: &OpenUrlPayload,
        is_mobile: bool,
    ) -> Option<OpenRequestNotice> {
        if self.seen.iter().any(|id| *id == payload.id) {
            return None;
        }
        self.seen.push_back(payload.id.clone());
        if self.seen.len() > SEEN_LIMIT {
            self.seen.pop_front();
        }
        let decision = decide_open_request(payload.created_at, payload.server_now, &payload.url);
        if !decision.show_notice {
            return None;
        }
        Some(OpenRequestNotice {
            toast_id: format!("open-request:{}", payload.id),
            url: payload.url.clone(),
            target: decision.target,
            prompt: describe_open_request_prompt(
                &describe_open_request_url(&payload.url),
                decision.target,
                is_mobile,
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(id: &str, url: &str, created: f64, now: f64) -> OpenUrlPayload {
        OpenUrlPayload {
            id: id.into(),
            url: url.into(),
            attributed: true,
            created_at: created,
            server_now: now,
        }
    }

    #[test]
    fn parses_http_urls_like_the_url_class() {
        let u = parse_http_url("HTTP://User@Example.COM:80/a/b?q=1#h").unwrap();
        assert_eq!(
            (u.host.as_str(), u.hostname.as_str(), u.pathname.as_str()),
            ("example.com", "example.com", "/a/b")
        );
        let u = parse_http_url("https://localhost:3000").unwrap();
        assert_eq!(
            (u.host.as_str(), u.pathname.as_str()),
            ("localhost:3000", "/")
        );
        assert_eq!(
            parse_http_url("http://[::1]:8080/x").unwrap().hostname,
            "[::1]"
        );
        assert_eq!(parse_http_url("ftp://example.com"), None);
        assert_eq!(parse_http_url("http://"), None);
        assert_eq!(parse_http_url("http://exa mple.com"), None);
        assert_eq!(parse_http_url("http://x:99999"), None);
        assert_eq!(parse_http_url("example.com"), None);
        assert_eq!(parse_http_url("http:example.com"), None);
    }

    #[test]
    fn loopback_hosts_open_in_the_panel() {
        for url in [
            "http://localhost:3000",
            "http://127.0.0.1/x",
            "http://0.0.0.0:80",
            "http://[::1]:5173/",
            "HTTP://LOCALHOST",
        ] {
            assert_eq!(
                resolve_open_request_target(url),
                OpenRequestTarget::Panel,
                "{url}"
            );
        }
        for url in [
            "https://example.com",
            "http://192.168.1.2",
            "file:///x",
            "not a url",
        ] {
            assert_eq!(
                resolve_open_request_target(url),
                OpenRequestTarget::External,
                "{url}"
            );
        }
    }

    #[test]
    fn stale_requests_are_not_shown() {
        assert!(
            decide_open_request(1_000.0, 1_000.0 + OPEN_REQUEST_NOTICE_MS, "https://a.b")
                .show_notice
        );
        assert!(
            !decide_open_request(1_000.0, 1_001.0 + OPEN_REQUEST_NOTICE_MS, "https://a.b")
                .show_notice
        );
        // A request from the server's future (skew) is fresh.
        assert!(decide_open_request(5_000.0, 1_000.0, "https://a.b").show_notice);
    }

    #[test]
    fn prompts_per_target_and_device() {
        let external =
            describe_open_request_prompt("example.com/a", OpenRequestTarget::External, true);
        assert_eq!(external.title, "Open this page?");
        assert_eq!(
            external.description,
            "example.com/a. Opens in your browser."
        );
        assert!(external.can_open);
        let phone = describe_open_request_prompt("localhost:3000", OpenRequestTarget::Panel, true);
        assert_eq!(phone.title, "A page is ready to view");
        assert_eq!(
            phone.description,
            "localhost:3000. Open PiChamber on a larger screen to view it."
        );
        assert!(!phone.can_open);
        let desktop =
            describe_open_request_prompt("localhost:3000", OpenRequestTarget::Panel, false);
        assert_eq!(
            desktop.description,
            "localhost:3000. Opens in the PiChamber browser."
        );
        assert!(desktop.can_open);
    }

    #[test]
    fn describes_urls_without_the_query() {
        assert_eq!(
            describe_open_request_url("https://example.com/"),
            "example.com"
        );
        assert_eq!(
            describe_open_request_url("https://example.com/a/b?secret=1"),
            "example.com/a/b"
        );
        let long = format!("https://example.com/{}", "a".repeat(100));
        let label = describe_open_request_url(&long);
        assert_eq!(label.chars().count(), 80);
        assert!(label.ends_with('…'));
        assert_eq!(describe_open_request_url("nonsense"), "nonsense");
    }

    #[test]
    fn extracts_unique_urls_and_trims_punctuation() {
        let text = "See https://a.com/x, (http://b.com/y) and https://a.com/x again; \u{1b}[32mhttps://c.com/z\u{1b}[0m.";
        assert_eq!(
            extract_openable_urls(text, 3),
            ["https://a.com/x", "http://b.com/y", "https://c.com/z"]
        );
        assert_eq!(extract_openable_urls(text, 1), ["https://a.com/x"]);
        assert!(extract_openable_urls("", 3).is_empty());
        assert!(extract_openable_urls("xhttps://a.com", 3).is_empty());
        assert!(extract_openable_urls("ftp://a.com and https://", 3).is_empty());
    }

    #[test]
    fn each_request_shows_once() {
        let mut requests = OpenRequests::new();
        let first = requests
            .handle(
                &payload("r1", "http://localhost:3000/review", 10.0, 20.0),
                false,
            )
            .unwrap();
        assert_eq!(first.toast_id, "open-request:r1");
        assert_eq!(first.target, OpenRequestTarget::Panel);
        assert_eq!(
            first.prompt.description,
            "localhost:3000/review. Opens in the PiChamber browser."
        );
        assert_eq!(
            requests.handle(
                &payload("r1", "http://localhost:3000/review", 10.0, 20.0),
                false
            ),
            None
        );
        // Too old: marked seen but not shown.
        assert_eq!(
            requests.handle(
                &payload("r2", "https://a.com", 0.0, OPEN_REQUEST_NOTICE_MS + 1.0),
                false
            ),
            None
        );
        assert_eq!(
            requests.handle(&payload("r2", "https://a.com", 0.0, 1.0), false),
            None
        );
    }

    #[test]
    fn the_seen_set_is_bounded() {
        let mut requests = OpenRequests::new();
        for i in 0..(SEEN_LIMIT + 5) {
            requests.handle(&payload(&format!("r{i}"), "https://a.com", 0.0, 0.0), false);
        }
        assert_eq!(requests.seen.len(), SEEN_LIMIT);
        // The oldest was forgotten, so it would show again.
        assert!(
            requests
                .handle(&payload("r0", "https://a.com", 0.0, 0.0), false)
                .is_some()
        );
    }
}
