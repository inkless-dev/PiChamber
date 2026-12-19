//! PiChamber server routes outside `/api/pi/*` events and sessions:
//! `/auth/*`, `/health`, `/api/version` and `/api/pi/ui-settings`.
//!
//! Types that carry secrets (passwords, client tokens, URL tokens) redact
//! them in `Debug` so they never reach logs.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `GET /auth/session` (200 or 401 with `authenticated: false`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthSessionStatus {
    pub authenticated: bool,
    /// UI password not configured: every request is allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    /// `client` or `tunnel` when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_auth_required: Option<bool>,
}

/// `POST /auth/session` body (password login).
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthLoginInput {
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_device: Option<bool>,
    /// Ask for a long-lived client bearer token (native clients).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_client_token: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
}

impl fmt::Debug for AuthLoginInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthLoginInput")
            .field("password", &"<redacted>")
            .field("trust_device", &self.trust_device)
            .field("issue_client_token", &self.issue_client_token)
            .field("client_label", &self.client_label)
            .field("client_kind", &self.client_kind)
            .finish_non_exhaustive()
    }
}

/// `POST /auth/session` 200 response.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthLoginResponse {
    pub authenticated: bool,
    /// Bearer token, present when `issueClientToken` was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_token: Option<String>,
    /// Client record metadata (server-owned shape).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<Value>,
}

impl fmt::Debug for AuthLoginResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthLoginResponse")
            .field("authenticated", &self.authenticated)
            .field(
                "client_token",
                &self.client_token.as_ref().map(|_| "<redacted>"),
            )
            .field("client", &self.client)
            .finish()
    }
}

/// `POST /auth/url-token` response: a short-lived token for URLs that
/// cannot carry headers.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlTokenResponse {
    pub token: String,
    pub expires_at: f64,
}

impl fmt::Debug for UrlTokenResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UrlTokenResponse")
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `compatibility` block of `/health` and `/api/version`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compatibility {
    pub api_version: u32,
    pub min_client_api_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// `GET /health`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    /// ISO 8601.
    pub timestamp: String,
    pub pichamber_version: String,
    pub runtime: String,
    pub deployment_kind: String,
    pub server_platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_distribution: Option<String>,
    pub compatibility: Compatibility,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    /// Pi runtime snapshot from the composition root (`{ state }`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_only: Option<bool>,
}

/// `GET /api/version`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionResponse {
    pub status: String,
    pub pichamber_version: String,
    pub runtime: String,
    pub deployment_kind: String,
    pub server_platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_distribution: Option<String>,
    /// ISO 8601.
    pub started_at: String,
    pub compatibility: Compatibility,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
}

/// `GET`/`PUT /api/pi/ui-settings`: the server's allowlisted settings
/// record (`ui-settings-store.js`). Dozens of keys owned by the React UI, so
/// it stays a JSON object with typed getters for what the native client reads.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UiSettings(pub Map<String, Value>);

impl UiSettings {
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(Value::as_str)
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.0.get(key).and_then(Value::as_bool)
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.0.get(key).and_then(Value::as_f64)
    }

    /// `themeId`.
    pub fn theme_id(&self) -> Option<&str> {
        self.get_str("themeId")
    }

    /// `useSystemTheme`.
    pub fn use_system_theme(&self) -> Option<bool> {
        self.get_bool("useSystemTheme")
    }

    /// `sidebarViewMode`.
    pub fn sidebar_view_mode(&self) -> Option<&str> {
        self.get_str("sidebarViewMode")
    }
}
