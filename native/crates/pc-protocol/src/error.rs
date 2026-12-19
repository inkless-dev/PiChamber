//! Error objects (`PiError`) and the HTTP error envelope.

use serde::{Deserialize, Serialize};

use crate::enums::ErrorCode;

/// `PiError`: a stable, non-secret error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Launcher or switching reason (`SANDBOX_UNAVAILABLE`, `SESSION_IN_USE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<String>>,
}

/// The `error` member of an error response.
///
/// `/api/pi/*` daemon routes send `{ error: { code, reason? } }`; a few
/// PiChamber-owned routes (ui-settings, `/auth/*`) send `{ error: "text" }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ErrorDetail {
    Structured(PiError),
    Text(String),
}

impl ErrorDetail {
    /// The stable code, when the server sent one.
    pub fn code(&self) -> Option<&ErrorCode> {
        match self {
            Self::Structured(error) => Some(&error.code),
            Self::Text(_) => None,
        }
    }
}

/// Body of a non-2xx response.
///
/// Auth routes add flags next to `error` (`locked`, `retryAfter`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorResponse {
    pub error: ErrorDetail,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_auth_required: Option<bool>,
    /// Seconds until another login attempt is allowed (HTTP 429).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<f64>,
}
