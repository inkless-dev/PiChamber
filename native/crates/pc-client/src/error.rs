//! Typed client errors.
//!
//! [`ClientError::Server`] maps the server's error envelope
//! (`{ error: { code, message?, reason?, messages? } }` or
//! `{ error: "text" }`) like `PiRequestError` in `client.ts`.
//! [`SendError`] mirrors `PiRequestError` vs `PiSendUnconfirmedError`.
//! No error carries a token, password, prompt text or response body beyond
//! the server's own short error message.

use pc_protocol::{ErrorCode, ErrorDetail, ErrorResponse};

/// One failed request.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ClientError {
    /// The server answered with a non-2xx status.
    #[error("server answered {status} ({})", code.as_ref().map(ErrorCode::as_str).unwrap_or("no code"))]
    Server {
        status: u16,
        /// Stable code from a structured error body.
        code: Option<ErrorCode>,
        message: Option<String>,
        /// Server reason (`SANDBOX_UNAVAILABLE`, `SESSION_IN_USE`).
        reason: Option<String>,
        messages: Option<Vec<String>>,
        /// Seconds, from the body (`retryAfter`) or the `Retry-After` header.
        retry_after: Option<f64>,
        /// Auth flags from `/auth/*` bodies.
        locked: bool,
    },
    /// DNS, refused connection, reset, TLS failure.
    #[error("network error: {0}")]
    Network(String),
    /// Connect, response or body deadline passed.
    #[error("request timed out")]
    Timeout,
    /// A 2xx body that did not match the expected type.
    #[error("malformed response: {0}")]
    Decode(String),
    /// The client side refused before sending (bad URL, missing epoch).
    #[error("invalid request: {0}")]
    Invalid(String),
}

impl ClientError {
    /// HTTP status, when the server answered.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Server { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// The server's stable code, when it sent one.
    pub fn code(&self) -> Option<&ErrorCode> {
        match self {
            Self::Server { code, .. } => code.as_ref(),
            _ => None,
        }
    }

    /// The server's reason (`SANDBOX_UNAVAILABLE`'s launcher reason, `SESSION_SWITCHING`).
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Server { reason, .. } => reason.as_deref(),
            _ => None,
        }
    }

    /// 401 or 403: the token is missing, revoked or the server is locked.
    pub fn is_auth(&self) -> bool {
        matches!(self.status(), Some(401 | 403))
    }

    /// Build from a non-2xx status and its (possibly empty) body.
    pub fn from_response(status: u16, body: &str, retry_after_header: Option<f64>) -> Self {
        let parsed: Option<ErrorResponse> = serde_json::from_str(body).ok();
        let (code, message, reason, messages) = match parsed.as_ref().map(|r| &r.error) {
            Some(ErrorDetail::Structured(error)) => (
                Some(error.code.clone()),
                error.message.clone(),
                error.reason.clone(),
                error.messages.clone(),
            ),
            Some(ErrorDetail::Text(text)) => (None, Some(text.clone()), None, None),
            None => (None, None, None, None),
        };
        // `client.ts`: a body without a code counts as DAEMON_REQUEST_FAILED
        // on daemon routes; we keep `None` so callers can tell them apart.
        let retry_after = parsed
            .as_ref()
            .and_then(|r| r.retry_after)
            .or(retry_after_header);
        let locked = parsed.as_ref().and_then(|r| r.locked).unwrap_or(false);
        Self::Server {
            status,
            code,
            message,
            reason,
            messages,
            retry_after,
            locked,
        }
    }

    /// Transient per `jsonRequest`: 503 with DAEMON_UNAVAILABLE or
    /// DAEMON_TIMEOUT, or a network failure.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Server {
                status: 503, code, ..
            } => matches!(
                code,
                Some(ErrorCode::DaemonUnavailable | ErrorCode::DaemonTimeout)
            ),
            Self::Network(_) => true,
            _ => false,
        }
    }

    pub(crate) fn protocol(message: &str) -> Self {
        Self::Decode(message.to_owned())
    }
}

/// Outcome of a failed prompt/steer/follow-up.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SendError {
    /// A definite preflight rejection: nothing was accepted. Safe to show
    /// and safe to retry after fixing the cause.
    #[error("send rejected: {0}")]
    Rejected(Box<ClientError>),
    /// The send may have been accepted (lost reply, timeout, 5xx, stale
    /// epoch, malformed reply). Never replay it; the receipt lookup already
    /// ran when the send carried an `operationId`, and did not prove
    /// acceptance.
    #[error("send outcome unknown: {code}")]
    Unconfirmed {
        /// Wire code (`DAEMON_TIMEOUT`, `DAEMON_REQUEST_FAILED`, ...).
        code: String,
        status: Option<u16>,
        reason: Option<String>,
        cause: Box<ClientError>,
    },
}

impl SendError {
    pub(crate) fn unconfirmed(cause: ClientError) -> Self {
        let code = match &cause {
            ClientError::Server { code: Some(c), .. } => c.as_str().to_owned(),
            ClientError::Server { .. } | ClientError::Network(_) | ClientError::Invalid(_) => {
                "DAEMON_REQUEST_FAILED".to_owned()
            }
            ClientError::Timeout => "DAEMON_TIMEOUT".to_owned(),
            ClientError::Decode(_) => "DAEMON_PROTOCOL_MISMATCH".to_owned(),
        };
        let reason = match &cause {
            ClientError::Server { reason, .. } => reason.clone(),
            _ => None,
        };
        Self::Unconfirmed {
            code,
            status: cause.status(),
            reason,
            cause: Box::new(cause),
        }
    }

    pub(crate) fn rejected(cause: ClientError) -> Self {
        Self::Rejected(Box::new(cause))
    }

    /// The underlying request error.
    pub fn cause(&self) -> &ClientError {
        match self {
            Self::Rejected(cause) | Self::Unconfirmed { cause, .. } => cause,
        }
    }
}

/// `isDefiniteSendRejection` (client.ts).
pub fn is_definite_send_rejection(error: &ClientError) -> bool {
    let ClientError::Server { status, code, .. } = error else {
        return false;
    };
    let status = *status;
    if status == 503
        && matches!(
            code,
            Some(
                ErrorCode::SandboxUnavailable
                    | ErrorCode::MalformedSessionJsonl
                    | ErrorCode::SessionJsonlUnreadable
            )
        )
    {
        return true;
    }
    if !(400..=499).contains(&status) || status == 408 {
        return false;
    }
    !matches!(
        code,
        Some(ErrorCode::OperationExpired | ErrorCode::StaleStreamEpoch)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_structured_and_text_bodies() {
        let e = ClientError::from_response(503, r#"{"error":{"code":"DAEMON_UNAVAILABLE"}}"#, None);
        assert!(e.is_transient());
        assert_eq!(e.code(), Some(&ErrorCode::DaemonUnavailable));
        let e = ClientError::from_response(
            429,
            r#"{"error":"Too many attempts","retryAfter":12,"locked":true}"#,
            None,
        );
        match e {
            ClientError::Server {
                status: 429,
                code: None,
                retry_after: Some(r),
                locked: true,
                message: Some(_),
                ..
            } => assert_eq!(r, 12.0),
            other => panic!("{other:?}"),
        }
        let e = ClientError::from_response(500, "<html>", Some(3.0));
        assert_eq!(e.status(), Some(500));
    }

    #[test]
    fn definite_rejections_match_client_ts() {
        let err = |status, code: &str| {
            ClientError::from_response(status, &format!(r#"{{"error":{{"code":"{code}"}}}}"#), None)
        };
        assert!(is_definite_send_rejection(&err(400, "INVALID_ARGUMENT")));
        assert!(is_definite_send_rejection(&err(404, "INVALID_SESSION")));
        assert!(!is_definite_send_rejection(&err(408, "DAEMON_TIMEOUT")));
        assert!(!is_definite_send_rejection(&err(409, "STALE_STREAM_EPOCH")));
        assert!(!is_definite_send_rejection(&err(410, "OPERATION_EXPIRED")));
        assert!(is_definite_send_rejection(&err(503, "SANDBOX_UNAVAILABLE")));
        assert!(!is_definite_send_rejection(&err(503, "DAEMON_UNAVAILABLE")));
        assert!(!is_definite_send_rejection(&ClientError::Timeout));
    }
}
