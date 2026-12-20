//! Host probe: port of `probeHostWithTimeout` and `classifyVersionPayload`
//! (`packages/electron/main.mjs`).
//!
//! Order, as in Electron:
//! 1. With an expected server id: unauthenticated `GET /health`; an explicit
//!    different `serverId` answers `wrong-service` before any bearer leaves
//!    this machine. Failures here are ignored (the next step reports them).
//! 2. `GET /api/version` with `Accept: application/json`, the sanitised
//!    request headers and the bearer. 401/403 is `auth`, other non-2xx is
//!    `unreachable`, otherwise the payload is classified.
//! 3. Only for an `ok` payload: `GET /auth/session` (401/403 `auth`, other
//!    non-2xx `unreachable`).
//!
//! Blocking; run on a worker thread. Redirects are followed (up to 5) like
//! `fetch`; ureq drops the `Authorization` header across a redirect.

use std::collections::BTreeMap;
use std::io::Read;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::sanitize_request_headers;
use super::url::endpoint_url;
use crate::error::ClientError;
use crate::http::{build_agent_with, map_ureq_error};
use crate::secret::Secret;

/// Largest probe body read.
const BODY_LIMIT: u64 = 1024 * 1024;
/// Redirects followed per request.
const MAX_REDIRECTS: u32 = 5;
/// The capability a server must advertise for this client.
const REQUIRED_CAPABILITY: &str = "api.runtime-url.v1";

/// `HostProbeResult['status']`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeStatus {
    Ok,
    /// The server rejected the credential.
    Auth,
    UpdateRecommended,
    Incompatible,
    /// Answered, but not a PiChamber server (or a different one).
    WrongService,
    Unreachable,
}

impl ProbeStatus {
    /// The wire name Electron uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Auth => "auth",
            Self::UpdateRecommended => "update-recommended",
            Self::Incompatible => "incompatible",
            Self::WrongService => "wrong-service",
            Self::Unreachable => "unreachable",
        }
    }

    /// `isBlockedHostStatus`: switching, defaulting or opening is pointless.
    pub fn is_blocked(self) -> bool {
        matches!(
            self,
            Self::Unreachable | Self::WrongService | Self::Incompatible
        )
    }
}

/// `HostProbeResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub status: ProbeStatus,
    pub latency_ms: u64,
    /// Server identity asserted by `/health` or `/api/version`.
    pub reported_server_id: Option<String>,
}

/// `classifyVersionPayload`.
pub fn classify_version_payload(payload: Option<&Value>) -> ProbeStatus {
    let compatibility = payload
        .and_then(|p| p.get("compatibility"))
        .filter(|c| c.is_object());
    let (Some(payload), Some(compatibility)) = (payload, compatibility) else {
        return ProbeStatus::WrongService;
    };
    if payload.get("status").and_then(Value::as_str) != Some("ok") {
        return ProbeStatus::WrongService;
    }
    let has_capability = compatibility
        .get("capabilities")
        .and_then(Value::as_array)
        .is_some_and(|caps| caps.iter().any(|c| c.as_str() == Some(REQUIRED_CAPABILITY)));
    if !has_capability {
        return ProbeStatus::Incompatible;
    }
    let api_version_ok = compatibility
        .get("apiVersion")
        .and_then(Value::as_f64)
        .is_some_and(|v| v == 1.0);
    let min_client_too_new = compatibility
        .get("minClientApiVersion")
        .and_then(Value::as_f64)
        .is_some_and(|v| v > 1.0);
    if !api_version_ok || min_client_too_new {
        return ProbeStatus::UpdateRecommended;
    }
    ProbeStatus::Ok
}

struct Answer {
    status: u16,
    /// `None` when the body was not read or was not JSON.
    json: Option<Value>,
}

fn get(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    timeout: Duration,
    read_json: bool,
) -> Result<Answer, ClientError> {
    let mut builder = agent
        .get(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Accept", "application/json");
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let mut response = builder.call().map_err(map_ureq_error)?;
    let status = response.status().as_u16();
    let json = if read_json && (200..300).contains(&status) {
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(BODY_LIMIT)
            .read_to_end(&mut bytes)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut {
                    ClientError::Timeout
                } else {
                    ClientError::Network(e.to_string())
                }
            })?;
        serde_json::from_slice(&bytes).ok()
    } else {
        None
    };
    Ok(Answer { status, json })
}

fn trimmed_server_id(payload: Option<&Value>) -> Option<String> {
    let id = payload?.get("serverId")?.as_str()?.trim();
    (!id.is_empty()).then(|| id.to_owned())
}

/// Probe `api_url` once. `Err` only for an unusable URL (Electron throws
/// `Invalid URL`); every network outcome is a [`ProbeResult`].
pub fn probe_host(
    api_url: &str,
    token: Option<&Secret>,
    headers: &BTreeMap<String, String>,
    expected_server_id: Option<&str>,
    timeout: Duration,
) -> Result<ProbeResult, ClientError> {
    let invalid = || ClientError::Invalid("Invalid URL".to_owned());
    let version_url = endpoint_url(api_url, "/api/version").ok_or_else(invalid)?;
    let session_url = endpoint_url(api_url, "/auth/session").ok_or_else(invalid)?;

    let agent = build_agent_with(
        crate::http::CONNECT_TIMEOUT.min(timeout),
        MAX_REDIRECTS,
        None,
    );
    let started = Instant::now();
    let elapsed = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut reported: Option<String> = None;

    let expected = expected_server_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(expected) = expected
        && let Some(health_url) = endpoint_url(api_url, "/health")
        && let Ok(answer) = get(&agent, &health_url, &[], timeout, true)
        && (200..300).contains(&answer.status)
    {
        reported = trimmed_server_id(answer.json.as_ref());
        if let Some(id) = &reported
            && id != expected
        {
            return Ok(ProbeResult {
                status: ProbeStatus::WrongService,
                latency_ms: elapsed(),
                reported_server_id: reported,
            });
        }
    }

    let mut request_headers: Vec<(String, String)> = sanitize_request_headers(headers)
        .into_iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("accept"))
        .collect();
    if let Some(token) = token.map(|t| t.expose().trim()).filter(|t| !t.is_empty()) {
        request_headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
    }

    let finish = |status: ProbeStatus, reported: Option<String>| ProbeResult {
        status,
        latency_ms: elapsed(),
        reported_server_id: reported,
    };

    let version = match get(&agent, &version_url, &request_headers, timeout, true) {
        Ok(answer) => answer,
        Err(_) => return Ok(finish(ProbeStatus::Unreachable, None)),
    };
    if matches!(version.status, 401 | 403) {
        return Ok(finish(ProbeStatus::Auth, reported));
    }
    if !(200..300).contains(&version.status) {
        return Ok(finish(ProbeStatus::Unreachable, reported));
    }
    // Trust-on-first-use source when /health was not checked.
    if reported.is_none() {
        reported = trimmed_server_id(version.json.as_ref());
    }
    let classified = classify_version_payload(version.json.as_ref());
    if classified != ProbeStatus::Ok {
        return Ok(finish(classified, reported));
    }

    let session = match get(&agent, &session_url, &request_headers, timeout, false) {
        Ok(answer) => answer,
        Err(_) => return Ok(finish(ProbeStatus::Unreachable, None)),
    };
    if matches!(session.status, 401 | 403) {
        return Ok(finish(ProbeStatus::Auth, reported));
    }
    if !(200..300).contains(&session.status) {
        return Ok(finish(ProbeStatus::Unreachable, reported));
    }
    Ok(finish(ProbeStatus::Ok, reported))
}
