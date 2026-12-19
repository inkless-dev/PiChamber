//! Attaching to a server and getting a bearer token
//! (`server/lib/ui-auth/DOCUMENTATION.md`, `client-auth/DOCUMENTATION.md`).
//!
//! - [`HttpClient::probe`]: `/health`, `/api/version`, `GET /auth/session`.
//! - [`HttpClient::login_password`]: `POST /auth/session` with
//!   `issueClientToken` → an `oc_client_…` token for the keychain.
//! - [`HttpClient::redeem_pairing`]: `POST /api/client-auth/pairing/redeem`.
//! - [`HttpClient::mint_url_token`]: `POST /auth/url-token`, a 60 s token for
//!   WebSockets (which cannot send headers). URL tokens minted with the
//!   local CLI token never establish a connection (server rule).
//!
//! Tokens come back as [`Secret`]; nothing here logs them.

use pc_protocol::server::{
    AuthLoginInput, AuthLoginResponse, AuthSessionStatus, HealthResponse, UrlTokenResponse,
    VersionResponse,
};
use serde::{Deserialize, Serialize};

use crate::error::ClientError;
use crate::http::{CallOptions, HttpClient, Method};
use crate::secret::Secret;

const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Result of [`HttpClient::probe`].
#[derive(Debug, Clone, PartialEq)]
pub struct ServerProbe {
    pub health: HealthResponse,
    pub version: VersionResponse,
    pub auth: AuthSessionStatus,
}

impl ServerProbe {
    /// Requests will be accepted as-is (no password, or our token works).
    pub fn ready(&self) -> bool {
        self.auth.authenticated || self.auth.disabled == Some(true)
    }
}

/// Who this device is, sent with logins and pairing (shown in the server's
/// device list).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub device_name: String,
    /// `linux`, `windows`, ...
    pub device_platform: Option<String>,
    pub app_version: Option<String>,
    /// Stable per install, so a re-login replaces the old token record.
    pub dedupe_key: Option<String>,
}

/// A short-lived URL token for a WebSocket.
#[derive(Debug, Clone, PartialEq)]
pub struct UrlToken {
    pub token: Secret,
    /// Unix epoch milliseconds.
    pub expires_at: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairingRedeemInput<'a> {
    pairing_id: &'a str,
    secret: &'a str,
    client_label: &'a str,
    client_kind: &'a str,
    device_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_platform: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dedupe_key: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingRedeemResponse {
    #[serde(default)]
    client_token: Option<String>,
}

const NO_BODY: Option<&()> = None;

impl HttpClient {
    /// Probe a server before attaching. `/auth/session` answers 401 with a
    /// status body when signed out; that is a normal probe result.
    pub fn probe(&self) -> Result<ServerProbe, ClientError> {
        let options = CallOptions::timeout(PROBE_TIMEOUT).no_retry();
        let health = self.json(Method::Get, "/health", &[], NO_BODY, options)?;
        let version = self.json(Method::Get, "/api/version", &[], NO_BODY, options)?;
        let auth = self.auth_session()?;
        Ok(ServerProbe {
            health,
            version,
            auth,
        })
    }

    /// `GET /auth/session` (200 or 401, both with a status body).
    pub fn auth_session(&self) -> Result<AuthSessionStatus, ClientError> {
        let options = CallOptions::timeout(PROBE_TIMEOUT).no_retry();
        match self.raw(Method::Get, "/auth/session", &[], None, options) {
            Ok(response) => {
                serde_json::from_str(&response.body).map_err(|e| ClientError::Decode(e.to_string()))
            }
            Err(ClientError::Server {
                status: 401,
                locked,
                ..
            }) => Ok(AuthSessionStatus {
                authenticated: false,
                locked: Some(locked),
                ..AuthSessionStatus::default()
            }),
            Err(error) => Err(error),
        }
    }

    /// Password login asking for a long-lived client token. Does not store
    /// it; call [`HttpClient::set_token`] and save it in a
    /// [`crate::TokenStore`].
    pub fn login_password(
        &self,
        password: &Secret,
        device: &DeviceInfo,
    ) -> Result<Secret, ClientError> {
        let input = AuthLoginInput {
            password: password.expose().to_owned(),
            trust_device: Some(true),
            issue_client_token: Some(true),
            client_label: Some(device.device_name.clone()),
            client_kind: Some("desktop".into()),
            dedupe_key: device.dedupe_key.clone(),
            device_name: Some(device.device_name.clone()),
            device_platform: device.device_platform.clone(),
            device_model: None,
            app_version: device.app_version.clone(),
        };
        let response: AuthLoginResponse = self.json(
            Method::Post,
            "/auth/session",
            &[],
            Some(&input),
            CallOptions::timeout(PROBE_TIMEOUT * 3).no_retry(),
        )?;
        match response.client_token {
            Some(token) if response.authenticated && !token.is_empty() => Ok(Secret::new(token)),
            _ => Err(ClientError::protocol("login did not issue a client token")),
        }
    }

    /// Redeem a pairing link's `pairingId` and `secret` for a client token.
    pub fn redeem_pairing(
        &self,
        pairing_id: &str,
        secret: &Secret,
        device: &DeviceInfo,
    ) -> Result<Secret, ClientError> {
        let input = PairingRedeemInput {
            pairing_id,
            secret: secret.expose(),
            client_label: &device.device_name,
            client_kind: "desktop",
            device_name: &device.device_name,
            device_platform: device.device_platform.as_deref(),
            app_version: device.app_version.as_deref(),
            dedupe_key: device.dedupe_key.as_deref(),
        };
        let response: PairingRedeemResponse = self.json(
            Method::Post,
            "/api/client-auth/pairing/redeem",
            &[],
            Some(&input),
            CallOptions::timeout(PROBE_TIMEOUT * 3).no_retry(),
        )?;
        response
            .client_token
            .filter(|t| !t.is_empty())
            .map(Secret::new)
            .ok_or_else(|| ClientError::protocol("pairing did not issue a client token"))
    }

    /// Mint a URL token for one WebSocket connection (mint before each
    /// connect; it lives about 60 s).
    pub fn mint_url_token(&self) -> Result<UrlToken, ClientError> {
        let response: UrlTokenResponse = self.json(
            Method::Post,
            "/auth/url-token",
            &[],
            NO_BODY,
            CallOptions::timeout(PROBE_TIMEOUT),
        )?;
        Ok(UrlToken {
            token: Secret::new(response.token),
            expires_at: response.expires_at,
        })
    }
}
