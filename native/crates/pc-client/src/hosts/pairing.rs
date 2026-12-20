//! Pairing-link import: port of `importDesktopHostPairing`
//! (`packages/ui/src/lib/desktopHosts.ts`), `parsePairingConnectionPayload`
//! (`packages/ui/src/lib/connectionPayload.ts`) and the error text of
//! `useDesktopServers.importPairingLink`.
//!
//! Accepted link form (the only one the React parser accepts):
//! `pichamber://connect?v=2&p=<base64url(JSON)>` (scheme and host are case
//! insensitive, an optional `/` after `connect`, a `#fragment` is ignored).
//! The JSON is `{v: 2, pairingId, secret, label?, fingerprint?, expiresAt?,
//! candidates: [...]}`; candidates of type `lan`, `tunnel`, `tailscale`
//! (an `http`/`https` `url`) and `relay` (`relayUrl` `ws`/`wss`, `serverId`,
//! `hostEncPubJwk` EC P-256) are kept, unknown or malformed ones dropped.
//!
//! Direct transport only: relay candidates are parsed (so a link that has
//! only relay candidates gets a clear error, and a relay descriptor next to a
//! redeemed direct address is saved like Electron does) but never contacted.
//!
//! Secrets: the pairing secret and the returned token are [`Secret`]s;
//! nothing here prints them. Redirects are not followed for the redeem POST,
//! so the secret cannot be replayed to another origin.

use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::url::{self, endpoint_url};
use super::{
    DesktopHost, HostsConfig, new_host_id, normalize_host_url, redact_sensitive_url, sanitize_relay,
};
use crate::http::{CONNECT_TIMEOUT, build_agent_with};
use crate::secret::Secret;

const MAX_PAIRING_PAYLOAD_LENGTH: usize = 16_384;
const BODY_LIMIT: u64 = 1024 * 1024;
/// Bound on the credential-free `/health` identity read
/// (`DESKTOP_HOST_HEALTH_PIN_TIMEOUT_MS`).
const HEALTH_PIN_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_CLIENT_LABEL: &str = "PiChamber Desktop";

/// One way to reach the server named by a pairing link.
#[derive(Debug, Clone, PartialEq)]
pub enum PairingCandidate {
    /// `lan`, `tunnel` or `tailscale`: a normalized `http(s)` URL.
    Direct { url: String },
    /// Relay descriptor `{relayUrl, serverId, hostEncPubJwk}` (the one-time
    /// `grant` is dropped; it is never persisted).
    Relay(Value),
}

/// A validated pairing link (`PairingConnectionPayload`).
#[derive(Clone, PartialEq)]
pub struct PairingPayload {
    pub pairing_id: String,
    pub secret: Secret,
    pub label: Option<String>,
    pub fingerprint: Option<String>,
    pub expires_at: Option<String>,
    /// Never empty.
    pub candidates: Vec<PairingCandidate>,
}

impl std::fmt::Debug for PairingPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingPayload")
            .field("pairing_id", &self.pairing_id)
            .field("secret", &"<redacted>")
            .field("label", &self.label)
            .field("candidates", &self.candidates.len())
            .finish()
    }
}

impl PairingPayload {
    fn direct_urls(&self) -> impl Iterator<Item = &str> {
        self.candidates.iter().filter_map(|c| match c {
            PairingCandidate::Direct { url } => Some(url.as_str()),
            PairingCandidate::Relay(_) => None,
        })
    }

    fn relay(&self) -> Option<&Value> {
        self.candidates.iter().find_map(|c| match c {
            PairingCandidate::Relay(value) => Some(value),
            PairingCandidate::Direct { .. } => None,
        })
    }
}

/// Why a pairing import failed. Texts are `INVALID_LINK_ERROR` and
/// `INVALID_URL_ERROR` of `useDesktopServers.ts`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    /// `invalid-connect-link`.
    #[error("Invalid PiChamber connection link.")]
    InvalidLink,
    /// The link only offers relay transport (no relay support here).
    #[error("This connection link only works over a relay, which this app does not support yet.")]
    RelayUnsupported,
    /// `pairing-redeem-failed`: no candidate returned a client token.
    /// React shows its generic URL error for this.
    #[error("Invalid URL (must be http/https)")]
    RedeemFailed,
}

impl PairingError {
    /// The user-facing text (same as `Display`).
    pub fn message(&self) -> String {
        self.to_string()
    }
}

/// A successful redeem, ready for [`HostsConfig::import_paired`].
#[derive(Debug, Clone, PartialEq)]
pub struct RedeemedHost {
    pub token: Secret,
    /// The candidate URL that accepted the pairing.
    pub direct_url: String,
    /// The link's relay descriptor, kept next to the direct address.
    pub relay: Option<Value>,
    pub label: Option<String>,
    /// Server identity from the credential-free `GET /health` (trust on
    /// first use); `None` when unreadable.
    pub reported_server_id: Option<String>,
}

// ---------------------------------------------------------------- parsing

/// `parsePairingConnectionPayload`: `None` for anything invalid or expired.
pub fn parse_pairing_link(link: &str) -> Option<PairingPayload> {
    parse_pairing_link_at(link, now_ms())
}

/// [`parse_pairing_link`] with an explicit clock (ms since the epoch).
pub fn parse_pairing_link_at(link: &str, now_ms: i64) -> Option<PairingPayload> {
    let trimmed = link.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_PAIRING_PAYLOAD_LENGTH {
        return None;
    }
    let (scheme, rest) = trimmed.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("pichamber") {
        return None;
    }
    let rest = rest.strip_prefix("//")?;
    let rest = rest.split('#').next().unwrap_or("");
    let (authority_path, query) = rest.split_once('?')?;
    let authority = authority_path.split('/').next().unwrap_or("");
    if !authority.eq_ignore_ascii_case("connect") {
        return None;
    }
    let mut version = None;
    let mut encoded = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match form_decode(key).as_deref() {
            Some("v") if version.is_none() => version = Some(form_decode(value)?),
            Some("p") if encoded.is_none() => encoded = Some(form_decode(value)?),
            _ => {}
        }
    }
    if version.as_deref() != Some("2") {
        return None;
    }
    let encoded =
        encoded.filter(|e| !e.is_empty() && e.chars().count() <= MAX_PAIRING_PAYLOAD_LENGTH)?;
    let decoded = String::from_utf8(base64url_decode(&encoded)?).ok()?;
    if decoded.is_empty() || decoded.chars().count() > MAX_PAIRING_PAYLOAD_LENGTH {
        return None;
    }
    normalize_payload(&serde_json::from_str(&decoded).ok()?, now_ms)
}

fn normalize_payload(value: &Value, now_ms: i64) -> Option<PairingPayload> {
    let record = value.as_object()?;
    if record.get("v").and_then(Value::as_f64) != Some(2.0) {
        return None;
    }
    let text = |key: &str| {
        record
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let pairing_id = text("pairingId")?;
    let secret = text("secret")?;
    let candidates: Vec<PairingCandidate> = record
        .get("candidates")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(normalize_candidate)
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let expires_at = text("expiresAt");
    if let Some(expires) = &expires_at {
        let at = parse_iso_ms(expires)?;
        if at <= now_ms {
            return None;
        }
    }
    Some(PairingPayload {
        pairing_id,
        secret: Secret::new(secret),
        label: text("label"),
        fingerprint: text("fingerprint"),
        expires_at,
        candidates,
    })
}

fn normalize_candidate(value: &Value) -> Option<PairingCandidate> {
    let record = value.as_object()?;
    match record.get("type")?.as_str()? {
        "lan" | "tunnel" | "tailscale" => {
            let parsed = url::parse(record.get("url")?.as_str()?)?;
            if !matches!(parsed.scheme.as_str(), "http" | "https") {
                return None;
            }
            Some(PairingCandidate::Direct {
                url: parsed.serialize().trim_end_matches('/').to_owned(),
            })
        }
        "relay" => {
            let parsed = url::parse(record.get("relayUrl")?.as_str()?)?;
            if !matches!(parsed.scheme.as_str(), "ws" | "wss") {
                return None;
            }
            let server_id = record.get("serverId")?.as_str()?.trim();
            if server_id.is_empty() {
                return None;
            }
            let jwk = record.get("hostEncPubJwk")?.as_object()?;
            if jwk.get("kty")?.as_str()? != "EC" || jwk.get("crv")?.as_str()? != "P-256" {
                return None;
            }
            let coord = |key: &str| jwk.get(key)?.as_str().filter(|s| !s.is_empty());
            let (x, y) = (coord("x")?, coord("y")?);
            Some(PairingCandidate::Relay(json!({
                "relayUrl": parsed.serialize(),
                "serverId": server_id,
                "hostEncPubJwk": {"kty": "EC", "crv": "P-256", "x": x, "y": y},
            })))
        }
        _ => None,
    }
}

/// `application/x-www-form-urlencoded` component: `+` is a space, `%XX`
/// decodes; `None` for a bad escape or invalid UTF-8.
fn form_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = raw.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Base64 with the URL-safe or standard alphabet, padding optional.
fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in input.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    (input.trim_end_matches('=').len() % 4 != 1).then_some(out)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `Date.parse` for the ISO forms servers emit: `YYYY-MM-DD` optionally
/// followed by `T`/space `HH:MM[:SS[.fff]]` and `Z` or `±HH:MM`. A missing
/// offset is read as UTC (JS reads it as local time). `None` otherwise.
pub(super) fn parse_iso_ms(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let (date, time) = match raw.find(['T', ' ']) {
        Some(i) => (&raw[..i], Some(&raw[i + 1..])),
        None => (raw, None),
    };
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut seconds_of_day = 0i64;
    let mut millis = 0i64;
    let mut offset_min = 0i64;
    if let Some(time) = time {
        let (clock, zone) = match time.find(['Z', 'z', '+', '-']) {
            Some(i) => (&time[..i], &time[i..]),
            None => (time, ""),
        };
        let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
        let mut it = hms.split(':');
        let h: i64 = it.next()?.parse().ok()?;
        let m: i64 = it.next()?.parse().ok()?;
        let s: i64 = it.next().map_or(Some(0), |s| s.parse().ok())?;
        if it.next().is_some() || h > 24 || m > 59 || s > 59 {
            return None;
        }
        seconds_of_day = h * 3600 + m * 60 + s;
        if !frac.is_empty() {
            if !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let padded = format!("{frac:0<3}");
            millis = padded[..3].parse().ok()?;
        }
        if !zone.is_empty() && !zone.eq_ignore_ascii_case("z") {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (oh, om) = zone[1..].split_once(':').unwrap_or((&zone[1..], "00"));
            offset_min = sign * (oh.parse::<i64>().ok()? * 60 + om.parse::<i64>().ok()?);
        }
    }
    // days_from_civil (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + seconds_of_day - offset_min * 60) * 1000) + millis)
}

// ----------------------------------------------------------------- redeem

pub(crate) fn platform_name() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("macos")
    } else if cfg!(target_os = "windows") {
        Some("windows")
    } else if cfg!(target_os = "linux") {
        Some("linux")
    } else {
        None
    }
}

fn redeem_body(payload: &PairingPayload, install_id: Option<&str>) -> String {
    let mut body = json!({
        "pairingId": payload.pairing_id,
        "secret": payload.secret.expose(),
        "clientLabel": payload.label.as_deref().unwrap_or(DEFAULT_CLIENT_LABEL),
        "clientKind": "desktop",
        "deviceName": DEFAULT_CLIENT_LABEL,
    });
    if let Some(platform) = platform_name() {
        body["devicePlatform"] = platform.into();
    }
    if let Some(id) = install_id.map(str::trim).filter(|s| !s.is_empty()) {
        body["dedupeKey"] = format!("desktop:{id}").into();
    }
    body.to_string()
}

fn read_body(response: &mut ureq::http::Response<ureq::Body>) -> Option<Value> {
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(BODY_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// POST the redeem to one candidate; the trimmed non-empty `clientToken` of
/// a 2xx JSON answer, else `None`.
fn redeem_at(agent: &ureq::Agent, base: &str, body: &str, timeout: Duration) -> Option<Secret> {
    let target = endpoint_url(base, "/api/client-auth/pairing/redeem")?;
    let mut response = agent
        .post(&target)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .send(body)
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let token = read_body(&mut response)?
        .get("clientToken")?
        .as_str()?
        .trim()
        .to_owned();
    (!token.is_empty()).then(|| Secret::new(token))
}

/// Credential-free `GET /health` identity read; best effort.
fn read_health_server_id(agent: &ureq::Agent, base: &str) -> Option<String> {
    let target = endpoint_url(base, "/health")?;
    let mut response = agent
        .get(&target)
        .config()
        .timeout_global(Some(HEALTH_PIN_TIMEOUT))
        .build()
        .header("Accept", "application/json")
        .call()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let id = read_body(&mut response)?
        .get("serverId")?
        .as_str()?
        .trim()
        .to_owned();
    (!id.is_empty()).then_some(id)
}

/// Redeem the pairing over the first direct candidate that accepts it, then
/// read the server's identity from `/health`. Blocking; run on a worker
/// thread. `timeout` bounds each redeem request. `install_id` becomes the
/// `desktop:<id>` dedupe key.
pub fn redeem_pairing(
    payload: &PairingPayload,
    install_id: Option<&str>,
    timeout: Duration,
) -> Result<RedeemedHost, PairingError> {
    // Relay candidates sort last in Electron and are skipped here, so the
    // direct ones keep their order.
    let direct: Vec<&str> = payload
        .direct_urls()
        .filter_map(|u| normalize_host_url(u).map(|_| u))
        .collect();
    if direct.is_empty() {
        return Err(if payload.relay().is_some() {
            PairingError::RelayUnsupported
        } else {
            PairingError::RedeemFailed
        });
    }
    let body = redeem_body(payload, install_id);
    // No redirects: the secret must not follow a 3xx to another origin.
    let agent = build_agent_with(CONNECT_TIMEOUT.min(timeout), 0, None);
    for candidate in direct {
        let Some(base) = normalize_host_url(candidate) else {
            continue;
        };
        let base = base.trim_end_matches('/').to_owned();
        if let Some(token) = redeem_at(&agent, &base, &body, timeout) {
            let reported_server_id = read_health_server_id(&agent, &base);
            return Ok(RedeemedHost {
                token,
                direct_url: base,
                relay: payload.relay().cloned(),
                label: payload.label.clone(),
                reported_server_id,
            });
        }
    }
    Err(PairingError::RedeemFailed)
}

// ------------------------------------------------------------------ merge

impl HostsConfig {
    /// Merge a redeemed pairing into the list and return the host's id.
    ///
    /// A re-pair of a known server updates its row instead of adding one: a
    /// row matches on its relay server id, on the same direct URL (unless its
    /// pinned server id contradicts the fresh `/health` report, which is a
    /// different server at a reused address), or on a server id the pairing
    /// reports. A matched row keeps its id, headers and pin and gets the new
    /// token and address; the link's label wins over the row's. A new row
    /// goes first. Marks the first-run choice done; the default is unchanged.
    pub fn import_paired(&mut self, redeemed: RedeemedHost) -> String {
        let url = redeemed.direct_url.clone();
        let relay = redeemed.relay.as_ref().and_then(sanitize_relay);
        let relay_server_id = relay
            .as_ref()
            .and_then(|r| r.get("serverId")?.as_str().map(str::to_owned));
        let reported = redeemed.reported_server_id.clone();

        let matches_identity = |host: &DesktopHost| {
            [relay_server_id.as_deref(), reported.as_deref()]
                .into_iter()
                .flatten()
                .any(|id| {
                    host.server_id.as_deref() == Some(id) || host.relay_server_id() == Some(id)
                })
        };
        let position = self.hosts.iter().position(|host| {
            if let Some(id) = &relay_server_id {
                if host.relay_server_id() == Some(id.as_str()) {
                    return true;
                }
            } else if host.relay.is_none()
                && host
                    .direct_url()
                    .and_then(normalize_host_url)
                    .is_some_and(|u| u == url)
            {
                if let (Some(pinned), Some(fresh)) = (&host.server_id, &reported)
                    && pinned != fresh
                {
                    return false;
                }
                return true;
            }
            matches_identity(host)
        });

        let existing = position.map(|i| self.hosts[i].clone());
        let id = existing.as_ref().map_or_else(new_host_id, |h| h.id.clone());
        let mut next = existing.clone().unwrap_or_else(|| DesktopHost {
            id: id.clone(),
            label: String::new(),
            url: String::new(),
            api_url: None,
            client_token: None,
            request_headers: Default::default(),
            server_id: None,
            relay: None,
        });
        next.id = id.clone();
        next.label = redeemed
            .label
            .clone()
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|h| h.label.clone())
                    .filter(|l| !l.is_empty())
            })
            .unwrap_or_else(|| redact_sensitive_url(&url));
        next.url = url.clone();
        next.api_url = Some(url);
        next.client_token = Some(redeemed.token);
        if relay.is_some() {
            next.relay = relay;
        }
        if next.server_id.is_none() {
            next.server_id = reported;
        }
        match position {
            Some(i) => self.hosts[i] = next,
            None => self.hosts.insert(0, next),
        }
        self.initial_host_choice_completed = true;
        id
    }
}
