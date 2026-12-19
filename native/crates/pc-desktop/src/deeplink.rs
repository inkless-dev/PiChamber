//! `pichamber://` deep links.
//!
//! Two vocabularies exist in the React/Electron app, and both are parsed here
//! into typed values; anything else is rejected.
//!
//! - [`parse`] is the desktop shell's vocabulary (`main.mjs` `parseDeepLink`
//!   plus `dispatchDeepLink`): `connect`, `focus`, `session/<id>`,
//!   `host/<id>`. These arrive through the OS protocol handler and the
//!   single-instance argv.
//! - [`parse_intent`] / [`build_intent`] are the shared UI vocabulary
//!   (`packages/ui/src/apps/deepLinks.ts`) used by notification taps and
//!   widgets: session, new session, sessions list, status, settings,
//!   changes and a few views.
//!
//! The URL is untrusted input from any web page or chat. Both parsers are
//! stricter than the originals: they refuse whitespace/control characters,
//! userinfo and ports in the authority, bad percent escapes, path traversal
//! in file paths, and over-long URLs (see `README.md`).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::url::{self, ParsedUrl};

pub const SCHEME: &str = "pichamber";

/// Longest accepted session/host id.
pub const MAX_ID_LEN: usize = 256;

/// Why a link was rejected (never the link itself: `connect` links carry a
/// one-time secret that must stay out of logs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeepLinkError {
    /// Not a well-formed `pichamber:` URL.
    Malformed,
    /// Well formed, but not a route this client handles.
    UnknownRoute,
    /// A route that needs an id/value did not carry a valid one.
    BadValue,
    /// `connect` link with a bad version, payload, or candidates.
    BadPairing,
    /// `connect` link whose `expiresAt` has passed.
    Expired,
}

impl fmt::Display for DeepLinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed deep link",
            Self::UnknownRoute => "unknown deep-link route",
            Self::BadValue => "invalid deep-link value",
            Self::BadPairing => "invalid connect pairing payload",
            Self::Expired => "connect pairing link has expired",
        })
    }
}

impl std::error::Error for DeepLinkError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CandidateKind {
    Lan,
    Tunnel,
    Tailscale,
    Relay,
}

/// One address a pairing server can be reached at.
#[derive(Debug, Clone, PartialEq)]
pub struct PairingCandidate {
    pub kind: CandidateKind,
    /// http(s) URL with the fragment removed.
    pub url: String,
    pub priority: f64,
}

/// Decoded `pichamber://connect?v=2&p=<base64url json>` payload.
#[derive(Clone, PartialEq)]
pub struct ConnectPairing {
    pub pairing_id: String,
    /// One-time pairing secret. Never log it; `Debug` redacts it.
    pub secret: String,
    pub label: String,
    pub fingerprint: String,
    pub expires_at: Option<String>,
    /// Sorted by ascending priority (stable).
    pub candidates: Vec<PairingCandidate>,
}

impl fmt::Debug for ConnectPairing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectPairing")
            .field("pairing_id", &self.pairing_id)
            .field("secret", &"<redacted>")
            .field("label", &self.label)
            .field("fingerprint", &self.fingerprint)
            .field("expires_at", &self.expires_at)
            .field("candidates", &self.candidates)
            .finish()
    }
}

/// A desktop-shell deep-link action.
#[derive(Debug, Clone, PartialEq)]
pub enum DeepLink {
    /// Add and switch to a remote server. The shell must ask the user to
    /// confirm before contacting or storing anything.
    Connect(ConnectPairing),
    /// Bring the app to the front (MCP OAuth callback). `reason` is the
    /// optional path value.
    Focus { reason: Option<String> },
    /// Open a session (`pichamber:open-session`).
    Session { session_id: String },
    /// Switch to a configured host (`local` or a host id).
    Host { host_id: String },
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_LEN
        && !value
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
}

/// Free-form values (directories, agent names): anything printable.
fn valid_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

/// Parse a desktop-shell deep link. `now_ms` (epoch ms) is only used to
/// reject expired `connect` links.
pub fn parse(raw: &str, now_ms: f64) -> Result<DeepLink, DeepLinkError> {
    let parsed = url::parse(raw, SCHEME).ok_or(DeepLinkError::Malformed)?;
    // Electron: `type = url.hostname`; an empty one is rejected.
    if parsed.host.is_empty() {
        return Err(DeepLinkError::Malformed);
    }
    let segments = parsed.segments().ok_or(DeepLinkError::BadValue)?;
    // Electron joins every path segment with `/` after decoding.
    let value = segments.join("/");
    match parsed.host.as_str() {
        "connect" => parse_connect(&parsed, now_ms).map(DeepLink::Connect),
        "focus" => {
            if !value.is_empty() && !valid_text(&value) {
                return Err(DeepLinkError::BadValue);
            }
            Ok(DeepLink::Focus {
                reason: (!value.is_empty()).then_some(value),
            })
        }
        "session" => {
            if segments.len() != 1 || !valid_id(&value) {
                return Err(DeepLinkError::BadValue);
            }
            Ok(DeepLink::Session { session_id: value })
        }
        "host" => {
            if segments.len() != 1 || !valid_id(&value) {
                return Err(DeepLinkError::BadValue);
            }
            Ok(DeepLink::Host { host_id: value })
        }
        _ => Err(DeepLinkError::UnknownRoute),
    }
}

/// `parse`, with every rejection collapsed to `None`.
pub fn parse_opt(raw: &str, now_ms: f64) -> Option<DeepLink> {
    parse(raw, now_ms).ok()
}

/// `normalizeHostUrl`: http(s) only, fragment dropped. (No canonicalisation
/// beyond that; the server URL is re-validated when the host is stored.)
fn normalize_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    // Userinfo would let a link smuggle credentials or disguise the host.
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(format!("{}://{rest}", scheme.to_ascii_lowercase()))
}

fn trimmed_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim)
}

fn parse_connect(parsed: &ParsedUrl, now_ms: f64) -> Result<ConnectPairing, DeepLinkError> {
    if parsed.param("v") != Some("2") {
        return Err(DeepLinkError::BadPairing);
    }
    let encoded = parsed.param("p").unwrap_or("").trim();
    if encoded.is_empty() {
        return Err(DeepLinkError::BadPairing);
    }
    let bytes = url::base64url_decode(encoded).ok_or(DeepLinkError::BadPairing)?;
    let payload: Value = serde_json::from_slice(&bytes).map_err(|_| DeepLinkError::BadPairing)?;
    let payload = payload.as_object().ok_or(DeepLinkError::BadPairing)?;
    if payload.get("v").and_then(Value::as_f64) != Some(2.0) {
        return Err(DeepLinkError::BadPairing);
    }
    let pairing_id = trimmed_str(payload.get("pairingId")).unwrap_or("");
    let secret = trimmed_str(payload.get("secret")).unwrap_or("");
    if pairing_id.is_empty() || secret.is_empty() {
        return Err(DeepLinkError::BadPairing);
    }
    let mut candidates: Vec<PairingCandidate> = payload
        .get("candidates")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(candidate_from_json).collect())
        .unwrap_or_default();
    if candidates.is_empty() {
        return Err(DeepLinkError::BadPairing);
    }
    let expires_at = trimmed_str(payload.get("expiresAt")).unwrap_or("");
    if !expires_at.is_empty() {
        let expires_ms = chrono::DateTime::parse_from_rfc3339(expires_at)
            .map_err(|_| DeepLinkError::Expired)?
            .timestamp_millis() as f64;
        if expires_ms <= now_ms {
            return Err(DeepLinkError::Expired);
        }
    }
    candidates.sort_by(|a, b| a.priority.total_cmp(&b.priority));
    let non_empty = |key: &str, default: &str| {
        trimmed_str(payload.get(key))
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_owned()
    };
    Ok(ConnectPairing {
        pairing_id: pairing_id.to_owned(),
        secret: secret.to_owned(),
        label: non_empty("label", "PiChamber"),
        fingerprint: non_empty("fingerprint", ""),
        expires_at: (!expires_at.is_empty()).then(|| expires_at.to_owned()),
        candidates,
    })
}

fn candidate_from_json(value: &Value) -> Option<PairingCandidate> {
    let object = value.as_object()?;
    let kind = match object.get("type")?.as_str()? {
        "lan" => CandidateKind::Lan,
        "tunnel" => CandidateKind::Tunnel,
        "tailscale" => CandidateKind::Tailscale,
        "relay" => CandidateKind::Relay,
        _ => return None,
    };
    let url = normalize_http_url(object.get("url")?.as_str()?)?;
    let priority = object
        .get("priority")
        .and_then(Value::as_f64)
        .filter(|p| p.is_finite())
        .unwrap_or(100.0);
    Some(PairingCandidate {
        kind,
        url,
        priority,
    })
}

// ---------------------------------------------------------------------------
// Shared UI vocabulary (`deepLinks.ts`).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionsFilter {
    All,
    Attention,
    Recent,
}

impl SessionsFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Attention => "attention",
            Self::Recent => "recent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewTarget {
    Files,
    Mcp,
    Instances,
    Update,
}

impl ViewTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Mcp => "mcp",
            Self::Instances => "instances",
            Self::Update => "update",
        }
    }
}

/// `DeepLinkIntent`: every navigable destination exposed to the outside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Intent {
    Session {
        session_id: String,
        directory: Option<String>,
    },
    NewSession {
        directory: Option<String>,
        project_id: Option<String>,
        agent: Option<String>,
        model: Option<String>,
    },
    Sessions {
        filter: Option<SessionsFilter>,
    },
    Status,
    Settings {
        section: Option<String>,
    },
    Changes {
        path: Option<String>,
        staged: bool,
    },
    View {
        target: ViewTarget,
    },
}

fn optional_text(parsed: &ParsedUrl, key: &str) -> Result<Option<String>, DeepLinkError> {
    match parsed.param(key) {
        None => Ok(None),
        Some(v) if valid_text(v) => Ok(Some(v.to_owned())),
        // `?dir=` is the same as absent in the app (`?? undefined` keeps ''
        // but every consumer treats it as unset).
        Some("") => Ok(None),
        Some(_) => Err(DeepLinkError::BadValue),
    }
}

/// A repo-relative path from a link: no absolute paths, no `..`, no NUL.
fn valid_relative_path(path: &str) -> bool {
    valid_text(path)
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.split('/').any(|part| part == "..")
}

/// Parse the shared UI vocabulary. Unknown routes are `Err(UnknownRoute)`.
pub fn parse_intent(raw: &str) -> Result<Intent, DeepLinkError> {
    let parsed = url::parse(raw, SCHEME).ok_or(DeepLinkError::Malformed)?;
    let path = parsed.segments().ok_or(DeepLinkError::BadValue)?;
    // `pichamber://session/<id>` puts the route in the host; tolerate the
    // authority-less form where it lands in the path.
    let mut segments: Vec<String> = Vec::with_capacity(path.len() + 1);
    if !parsed.host.is_empty() {
        segments.push(parsed.host.clone());
    }
    segments.extend(path);
    let route = segments
        .first()
        .map_or_else(String::new, |s| s.to_lowercase());
    let rest = segments.get(1..).unwrap_or(&[]);

    match route.as_str() {
        "session" => {
            let from_path = rest.first().map(String::as_str).filter(|s| !s.is_empty());
            let session_id = from_path.or_else(|| parsed.param("id")).unwrap_or("");
            if session_id.is_empty() {
                return Err(DeepLinkError::BadValue);
            }
            if !valid_id(session_id) {
                return Err(DeepLinkError::BadValue);
            }
            Ok(Intent::Session {
                session_id: session_id.to_owned(),
                directory: optional_text(&parsed, "dir")?,
            })
        }
        "new" | "new-session" => Ok(Intent::NewSession {
            directory: optional_text(&parsed, "dir")?,
            project_id: optional_text(&parsed, "project")?,
            agent: optional_text(&parsed, "agent")?,
            model: optional_text(&parsed, "model")?,
        }),
        "sessions" => Ok(Intent::Sessions {
            filter: match parsed.param("filter") {
                Some("all") => Some(SessionsFilter::All),
                Some("attention") => Some(SessionsFilter::Attention),
                Some("recent") => Some(SessionsFilter::Recent),
                _ => None,
            },
        }),
        "status" => Ok(Intent::Status),
        "settings" => {
            let section = rest
                .first()
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| parsed.param("section").filter(|s| !s.is_empty()));
            match section {
                Some(s) if !valid_id(s) => Err(DeepLinkError::BadValue),
                Some(s) => Ok(Intent::Settings {
                    section: Some(s.to_owned()),
                }),
                None => Ok(Intent::Settings { section: None }),
            }
        }
        "changes" => {
            let joined = rest.join("/");
            let path = if joined.is_empty() {
                parsed.param("path").unwrap_or("").to_owned()
            } else {
                joined
            };
            if !path.is_empty() && !valid_relative_path(&path) {
                return Err(DeepLinkError::BadValue);
            }
            Ok(Intent::Changes {
                path: (!path.is_empty()).then_some(path),
                staged: parsed.param("staged") == Some("true"),
            })
        }
        "view" => {
            let target = rest.first().map_or_else(String::new, |s| s.to_lowercase());
            match target.as_str() {
                // `changes` has its own richer intent; the bare view token
                // routes to it.
                "changes" => Ok(Intent::Changes {
                    path: None,
                    staged: false,
                }),
                "files" => Ok(Intent::View {
                    target: ViewTarget::Files,
                }),
                "mcp" => Ok(Intent::View {
                    target: ViewTarget::Mcp,
                }),
                "instances" => Ok(Intent::View {
                    target: ViewTarget::Instances,
                }),
                "update" => Ok(Intent::View {
                    target: ViewTarget::Update,
                }),
                _ => Err(DeepLinkError::UnknownRoute),
            }
        }
        _ => Err(DeepLinkError::UnknownRoute),
    }
}

/// Canonical URL for an intent (`buildDeepLink`).
pub fn build_intent(intent: &Intent) -> String {
    let base = format!("{SCHEME}://");
    let with_query = |path: String, params: &[(&str, Option<&str>)]| {
        let query: Vec<String> = params
            .iter()
            .filter_map(|(k, v)| {
                v.filter(|v| !v.is_empty())
                    .map(|v| format!("{k}={}", url::encode_query_value(v)))
            })
            .collect();
        if query.is_empty() {
            format!("{base}{path}")
        } else {
            format!("{base}{path}?{}", query.join("&"))
        }
    };
    match intent {
        Intent::Session {
            session_id,
            directory,
        } => with_query(
            format!("session/{}", url::encode_component(session_id)),
            &[("dir", directory.as_deref())],
        ),
        Intent::NewSession {
            directory,
            project_id,
            agent,
            model,
        } => with_query(
            "new".to_owned(),
            &[
                ("dir", directory.as_deref()),
                ("project", project_id.as_deref()),
                ("agent", agent.as_deref()),
                ("model", model.as_deref()),
            ],
        ),
        Intent::Sessions { filter } => with_query(
            "sessions".to_owned(),
            &[("filter", filter.map(SessionsFilter::as_str))],
        ),
        Intent::Status => format!("{base}status"),
        Intent::Settings { section } => match section.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => format!("{base}settings/{}", url::encode_component(s)),
            None => format!("{base}settings"),
        },
        Intent::Changes { path, staged } => with_query(
            match path.as_deref().filter(|p| !p.is_empty()) {
                Some(p) => {
                    let encoded: Vec<String> = p.split('/').map(url::encode_component).collect();
                    format!("changes/{}", encoded.join("/"))
                }
                None => "changes".to_owned(),
            },
            &[("staged", staged.then_some("true"))],
        ),
        Intent::View { target } => format!("{base}view/{}", target.as_str()),
    }
}

impl DeepLink {
    /// The intent a link maps to once it is inside the app, for the variants
    /// that navigate (`session`); `None` for shell-only actions.
    pub fn as_intent(&self) -> Option<Intent> {
        match self {
            Self::Session { session_id } => Some(Intent::Session {
                session_id: session_id.clone(),
                directory: None,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
