//! Saved servers ("desktop hosts"): storage, editing, boot choice, probing
//! and the list view model. Pure logic, no UI; port of the Electron desktop
//! (`packages/electron/main.mjs`, `packages/ui/src/lib/desktopHosts.ts`,
//! `packages/ui/src/components/servers/useDesktopServers.ts`).
//!
//! - [`store`]: `settings.json` / `runtime-state.json` access shared with
//!   Electron ([`read_hosts`], [`write_hosts`]).
//! - [`HostsConfig`]: add, update, remove, set default, pin a server id.
//! - [`boot_target`]: which server to open at start.
//! - [`probe_host`]: reachability, auth and identity check.
//! - [`view`]: [`ServerListItem`] rows and their sort.
//!
//! Relay transport is out of scope. A host's `relay` descriptor is kept as
//! opaque JSON and written back untouched (after the same shape check
//! Electron applies), so relay hosts saved by Electron survive. A relay-only
//! host (no direct address) is listed but cannot be probed, edited or
//! booted into.

mod login;
mod pairing;
mod probe;
mod store;
mod url;
mod view;

#[cfg(test)]
mod pairing_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::secret::Secret;

pub use login::{LoginOutcome, password_login};
pub use pairing::{
    PairingCandidate, PairingError, PairingPayload, RedeemedHost, parse_pairing_link,
    parse_pairing_link_at, redeem_pairing,
};
pub use probe::{ProbeResult, ProbeStatus, classify_version_payload, probe_host};
pub use store::{SettingsPaths, mutate_settings_root, read_hosts, read_settings_root, write_hosts};
pub use url::{
    HostUrlKind, HostUrlResolution, normalize_host_url, redact_sensitive_url, resolve_host_url,
};
pub use view::{
    ListContext, ProbeSnapshot, RouteKind, ServerListItem, ServerRoute, ServerStatus, StatusTone,
    classify_direct_route, host_to_list_item, local_host, probe_status_to_server_status,
    server_list_items, sort_server_list_items,
};

/// The built-in local server's id; never stored.
pub const LOCAL_HOST_ID: &str = "local";
/// Id of the synthetic host [`boot_target`] returns for `PICHAMBER_SERVER_URL`.
pub const ENV_HOST_ID: &str = "env";

const MAX_SERVER_ID_CHARS: usize = 256;
const BOOT_PROBE_FIRST: Duration = Duration::from_secs(2);
const BOOT_PROBE_RETRY: Duration = Duration::from_secs(10);

/// One saved server (`DesktopHost`).
#[derive(Debug, Clone, PartialEq)]
pub struct DesktopHost {
    pub id: String,
    pub label: String,
    /// The address as the user knows it. `relay://<serverId>` for a
    /// relay-only host (display only, never fetched).
    pub url: String,
    /// API endpoint; `None` for a relay-only host.
    pub api_url: Option<String>,
    /// `oc_client_…` bearer; only ever on the wire and in the settings file.
    pub client_token: Option<Secret>,
    /// Extra request headers (never `Authorization`).
    pub request_headers: BTreeMap<String, String>,
    /// Pinned server identity (trust on first use).
    pub server_id: Option<String>,
    /// Relay descriptor `{relayUrl, serverId, hostEncPubJwk}`, kept opaque.
    pub relay: Option<Value>,
}

impl DesktopHost {
    /// Where API calls go: `apiUrl`, else `url` (`getDesktopHostApiUrl`).
    /// `None` for a relay-only host.
    pub fn direct_url(&self) -> Option<&str> {
        match (&self.api_url, self.relay.is_some()) {
            (Some(api), _) => Some(api),
            (None, false) => Some(&self.url),
            (None, true) => None,
        }
    }

    fn relay_server_id(&self) -> Option<&str> {
        self.relay.as_ref()?.get("serverId")?.as_str()
    }

    /// The identity a probe must verify before sending the bearer.
    pub fn expected_server_id(&self) -> Option<&str> {
        self.server_id.as_deref().or(self.relay_server_id())
    }

    /// Probe this host's direct address with its own credentials.
    /// `Ok(None)` for a relay-only host.
    pub fn probe(&self, timeout: Duration) -> Result<Option<ProbeResult>, crate::ClientError> {
        let Some(url) = self.direct_url() else {
            return Ok(None);
        };
        probe_host(
            url,
            self.client_token.as_ref(),
            &self.request_headers,
            self.expected_server_id(),
            timeout,
        )
        .map(Some)
    }

    /// `buildStoredHostEntry`: `None` for entries that cannot be stored
    /// (no id, the reserved `local`, or no usable transport).
    pub fn from_json(entry: &Value) -> Option<Self> {
        let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::trim);
        let id = text("id").filter(|s| !s.is_empty())?;
        if id == LOCAL_HOST_ID {
            return None;
        }
        let client_token = text("clientToken").and_then(sanitize_client_token);
        let request_headers = entry
            .get("requestHeaders")
            .and_then(Value::as_object)
            .map(|map| {
                sanitize_request_headers(
                    &map.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                        .collect(),
                )
            })
            .unwrap_or_default();
        let label = text("label").filter(|s| !s.is_empty());
        let relay = entry.get("relay").and_then(sanitize_relay);
        let direct_url = text("url").and_then(normalize_host_url);

        if let Some(direct) = direct_url {
            let api_url = text("apiUrl")
                .and_then(normalize_host_url)
                .unwrap_or_else(|| direct.clone());
            let server_id = text("serverId")
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(MAX_SERVER_ID_CHARS).collect::<String>());
            return Some(Self {
                id: id.to_owned(),
                label: label.map_or_else(|| direct.clone(), str::to_owned),
                url: direct,
                api_url: Some(api_url),
                client_token,
                request_headers,
                server_id,
                relay,
            });
        }
        let relay = relay?;
        let url = format!("relay://{}", relay.get("serverId")?.as_str()?);
        Some(Self {
            id: id.to_owned(),
            label: label.map_or_else(|| url.clone(), str::to_owned),
            url,
            api_url: None,
            client_token,
            request_headers,
            server_id: None,
            relay: Some(relay),
        })
    }

    /// The stored JSON shape, field order as Electron writes it. Contains
    /// the bearer token: for the settings file only.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("id".into(), self.id.clone().into());
        map.insert("label".into(), self.label.clone().into());
        map.insert("url".into(), self.url.clone().into());
        if let Some(api) = &self.api_url {
            map.insert("apiUrl".into(), api.clone().into());
        }
        if let Some(token) = &self.client_token {
            map.insert("clientToken".into(), token.expose().into());
        }
        if !self.request_headers.is_empty() {
            let headers: Map<String, Value> = self
                .request_headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone().into()))
                .collect();
            map.insert("requestHeaders".into(), headers.into());
        }
        if let Some(relay) = &self.relay {
            map.insert("relay".into(), relay.clone());
        }
        if let Some(server_id) = &self.server_id {
            map.insert("serverId".into(), server_id.clone().into());
        }
        Value::Object(map)
    }

    /// Sanitised copy as it would be stored (`None` if it would be dropped).
    pub fn sanitized(&self) -> Option<Self> {
        Self::from_json(&self.to_json())
    }
}

/// `sanitizeClientTokenForStorage`: trimmed, `None` when empty.
pub fn sanitize_client_token(raw: &str) -> Option<Secret> {
    let token = raw.trim();
    (!token.is_empty()).then(|| Secret::new(token))
}

/// `sanitizeRuntimeRequestHeaders`: trimmed name and value, no empty
/// ones, no CR/LF in either, no `:` in the name, never `Authorization`.
pub fn sanitize_request_headers(headers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    headers
        .iter()
        .filter_map(|(raw_name, raw_value)| {
            let name = raw_name.trim();
            let value = raw_value.trim();
            let bad = name.is_empty()
                || value.is_empty()
                || name.contains(['\r', '\n', ':'])
                || value.contains(['\r', '\n'])
                || name.eq_ignore_ascii_case("authorization");
            (!bad).then(|| (name.to_owned(), value.to_owned()))
        })
        .collect()
}

/// `sanitizeHostRelayForStorage`: a well-formed descriptor, rebuilt with
/// only its three known fields; `None` if malformed.
pub fn sanitize_relay(value: &Value) -> Option<Value> {
    let relay_url = value.get("relayUrl")?.as_str()?.trim();
    let server_id = value.get("serverId")?.as_str()?.trim();
    let jwk = value.get("hostEncPubJwk")?.as_object()?;
    if relay_url.is_empty() || server_id.is_empty() {
        return None;
    }
    for key in ["kty", "crv", "x"] {
        jwk.get(key)?.as_str()?;
    }
    let parsed = url::parse(relay_url)?;
    if !matches!(parsed.scheme.as_str(), "ws" | "wss") {
        return None;
    }
    Some(serde_json::json!({
        "relayUrl": relay_url,
        "serverId": server_id,
        "hostEncPubJwk": jwk,
    }))
}

/// Random lowercase hex of `bytes` bytes. Identifiers and temp-file
/// suffixes only, not a secret.
pub(crate) fn random_hex(bytes: usize) -> String {
    let mut out = String::with_capacity(bytes * 2);
    let mut counter = 0u64;
    while out.len() < bytes * 2 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(counter);
        hasher.write_u32(std::process::id());
        if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            hasher.write_u128(now.as_nanos());
        }
        out.push_str(&format!("{:016x}", hasher.finish()));
        counter += 1;
    }
    out.truncate(bytes * 2);
    out
}

/// A random version-4 UUID string, like `crypto.randomUUID()`.
pub fn new_host_id() -> String {
    let hex = random_hex(16);
    let variant = ['8', '9', 'a', 'b'][usize::from(hex.as_bytes()[16] % 4)];
    format!(
        "{}-{}-4{}-{variant}{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

/// `hosts` + default + the first-run flag.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HostsConfig {
    pub hosts: Vec<DesktopHost>,
    /// `None` and `Some("local")` both mean the local server.
    pub default_host_id: Option<String>,
    pub initial_host_choice_completed: bool,
}

/// Fields of the add/edit server form (`ManualServerInput`).
#[derive(Debug, Clone, Default)]
pub struct ManualHostInput {
    pub label: String,
    pub url: String,
    pub token: String,
    pub headers: BTreeMap<String, String>,
}

/// Result of [`HostsConfig::add_host`] / [`HostsConfig::update_host`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedHost {
    pub id: String,
    /// Set when the address was a `/connect?t=…` link: redeem it.
    pub redeem_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostsError {
    #[error("Invalid URL (must be http/https)")]
    InvalidUrl,
    #[error("unknown server")]
    UnknownHost,
    #[error("this server has no editable address")]
    NotEditable,
}

impl HostsConfig {
    /// `readDesktopHostsConfig` from a settings root.
    pub fn from_root(root: &Map<String, Value>) -> Self {
        let hosts = root
            .get("desktopHosts")
            .and_then(Value::as_array)
            .map(|entries| entries.iter().filter_map(DesktopHost::from_json).collect())
            .unwrap_or_default();
        let default_host_id = root
            .get("desktopDefaultHostId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Self {
            hosts,
            default_host_id,
            initial_host_choice_completed: root
                .get("desktopInitialHostChoiceCompleted")
                .and_then(Value::as_bool)
                == Some(true),
        }
    }

    /// `writeDesktopHostsConfig` onto a settings root: only these keys.
    pub fn apply_to_root(&self, root: &mut Map<String, Value>) {
        let hosts: Vec<Value> = self
            .hosts
            .iter()
            .filter_map(DesktopHost::sanitized)
            .map(|h| h.to_json())
            .collect();
        root.insert("desktopHosts".into(), Value::Array(hosts));
        let default = self
            .default_host_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        root.insert(
            "desktopDefaultHostId".into(),
            default.map_or(Value::Null, |s| Value::String(s.to_owned())),
        );
        // Do not introduce the key just to say "false".
        if self.initial_host_choice_completed
            || root.contains_key("desktopInitialHostChoiceCompleted")
        {
            root.insert(
                "desktopInitialHostChoiceCompleted".into(),
                self.initial_host_choice_completed.into(),
            );
        }
    }

    /// Save the token a sign-in got for `id`; `false` for an unknown host.
    pub fn set_client_token(&mut self, id: &str, token: Secret) -> bool {
        match self.hosts.iter_mut().find(|h| h.id == id) {
            Some(host) => {
                host.client_token = Some(token);
                true
            }
            None => false,
        }
    }

    pub fn find(&self, id: &str) -> Option<&DesktopHost> {
        self.hosts.iter().find(|h| h.id == id)
    }

    /// The default's id with an unset default read as local.
    pub fn effective_default_id(&self) -> &str {
        self.default_host_id.as_deref().unwrap_or(LOCAL_HOST_ID)
    }

    /// `addManualServer`: new host first. Marks the first-run choice done.
    pub fn add_host(&mut self, input: &ManualHostInput) -> Result<SavedHost, HostsError> {
        let resolved = resolve_host_url(&input.url).ok_or(HostsError::InvalidUrl)?;
        let url = normalize_host_url(&resolved.persisted_url).unwrap_or(resolved.persisted_url);
        let host = DesktopHost {
            id: new_host_id(),
            label: label_or_url(&input.label, &url),
            url: url.clone(),
            api_url: Some(url),
            client_token: sanitize_client_token(&input.token),
            request_headers: sanitize_request_headers(&input.headers),
            server_id: None,
            relay: None,
        };
        let id = host.id.clone();
        self.hosts.insert(0, host);
        self.initial_host_choice_completed = true;
        Ok(SavedHost {
            id,
            redeem_url: resolved.redeem_url,
        })
    }

    /// `updateServer` with `withEditedDesktopHostUrl`: the pinned server id
    /// belongs to the old address, so it is dropped when the address
    /// changes. Token and headers are replaced by the form's values.
    pub fn update_host(
        &mut self,
        id: &str,
        input: &ManualHostInput,
    ) -> Result<SavedHost, HostsError> {
        let resolved = resolve_host_url(&input.url).ok_or(HostsError::InvalidUrl)?;
        let url = normalize_host_url(&resolved.persisted_url).unwrap_or(resolved.persisted_url);
        let host = self
            .hosts
            .iter_mut()
            .find(|h| h.id == id)
            .ok_or(HostsError::UnknownHost)?;
        let old = host.direct_url().ok_or(HostsError::NotEditable)?;
        let moved = normalize_host_url(old) != normalize_host_url(&url);
        if moved {
            host.server_id = None;
        }
        host.url = url.clone();
        host.api_url = Some(url.clone());
        host.label = label_or_url(&input.label, &url);
        host.client_token = sanitize_client_token(&input.token);
        host.request_headers = sanitize_request_headers(&input.headers);
        self.initial_host_choice_completed = true;
        Ok(SavedHost {
            id: id.to_owned(),
            redeem_url: resolved.redeem_url,
        })
    }

    /// `removeServer`: a removed default falls back to local.
    pub fn remove_host(&mut self, id: &str) -> bool {
        let before = self.hosts.len();
        self.hosts.retain(|h| h.id != id);
        let removed = self.hosts.len() != before;
        if removed {
            if self.default_host_id.as_deref() == Some(id) {
                self.default_host_id = Some(LOCAL_HOST_ID.to_owned());
            }
            self.initial_host_choice_completed = true;
        }
        removed
    }

    /// `setDefaultServer`: `local` or a saved id.
    pub fn set_default(&mut self, id: &str) -> Result<(), HostsError> {
        if id != LOCAL_HOST_ID && self.find(id).is_none() {
            return Err(HostsError::UnknownHost);
        }
        self.default_host_id = Some(id.to_owned());
        self.initial_host_choice_completed = true;
        Ok(())
    }

    /// Trust on first use (`main.mjs` boot): a verified response from a
    /// host without a pin learns the server id it reported. Returns whether
    /// the config changed (the caller then writes it).
    pub fn learn_server_id(&mut self, host_id: &str, result: &ProbeResult) -> bool {
        let verified = matches!(
            result.status,
            ProbeStatus::Ok | ProbeStatus::Auth | ProbeStatus::UpdateRecommended
        );
        let Some(reported) = result.reported_server_id.as_deref().filter(|_| verified) else {
            return false;
        };
        let Some(host) = self.hosts.iter_mut().find(|h| h.id == host_id) else {
            return false;
        };
        if host.expected_server_id().is_some() {
            return false;
        }
        host.server_id = Some(reported.chars().take(MAX_SERVER_ID_CHARS).collect());
        true
    }
}

fn label_or_url(label: &str, url: &str) -> String {
    let label = label.trim();
    if label.is_empty() {
        redact_sensitive_url(url)
    } else {
        label.to_owned()
    }
}

/// Which server to open at start.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // built once at boot
pub enum BootTarget {
    Local,
    Remote(DesktopHost),
}

/// The boot choice of `main.mjs`: a valid `PICHAMBER_SERVER_URL` wins (a
/// synthetic, tokenless host with id [`ENV_HOST_ID`]), then a saved default
/// host that has a direct address, else local. A relay-only default falls
/// back to local because relay transport is not supported here.
pub fn boot_target(config: &HostsConfig, env_server_url: Option<&str>) -> BootTarget {
    if let Some(url) = env_server_url.and_then(normalize_host_url) {
        return BootTarget::Remote(DesktopHost {
            id: ENV_HOST_ID.to_owned(),
            label: redact_sensitive_url(&url),
            url: url.clone(),
            api_url: Some(url),
            client_token: None,
            request_headers: BTreeMap::new(),
            server_id: None,
            relay: None,
        });
    }
    let default = config.default_host_id.as_deref();
    if let Some(id) = default.filter(|id| *id != LOCAL_HOST_ID)
        && let Some(host) = config.find(id)
        && host.direct_url().is_some()
    {
        return BootTarget::Remote(host.clone());
    }
    BootTarget::Local
}

/// Boot probe: 2 s, then once more with 10 s if unreachable. `Err` for an
/// unusable address.
pub fn probe_boot_host(host: &DesktopHost) -> Result<ProbeResult, crate::ClientError> {
    let first = host.probe(BOOT_PROBE_FIRST)?;
    let Some(first) = first else {
        return Err(crate::ClientError::Invalid(
            "relay-only host has no direct address".to_owned(),
        ));
    };
    if first.status != ProbeStatus::Unreachable {
        return Ok(first);
    }
    Ok(host.probe(BOOT_PROBE_RETRY)?.unwrap_or(first))
}
