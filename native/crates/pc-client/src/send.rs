//! Prompt, steer and follow-up with send-receipt recovery, mirroring
//! `sendWithReceipt` and `getSendReceipt` in `client.ts`:
//!
//! 1. POST once (no transient retry: a lost reply may hide an accepted
//!    turn) with `streamEpoch` in the body and `directory` in the query.
//! 2. A malformed 2xx reply is unconfirmed (`DAEMON_PROTOCOL_MISMATCH`).
//! 3. `STALE_STREAM_EPOCH` is unconfirmed, without a lookup.
//! 4. A definite preflight rejection is returned as [`SendError::Rejected`].
//! 5. Anything else: when the send had an `operationId`, ask
//!    `/send-receipt` once. Only `accepted` with a valid receipt recovers;
//!    every other outcome (or a failed lookup) keeps the original error as
//!    [`SendError::Unconfirmed`]. The send is never replayed.
//!
//! The caller owns the epoch check (`assertSendEpochCurrent`): it passes
//! the epoch the session is numbered by and discards a result whose epoch
//! is no longer current.

use pc_protocol::SendKind;
use pc_protocol::rest::{PromptInput, PromptResult, SendReceiptInput, SendReceiptResult};

use crate::api::session_path;
use crate::error::{ClientError, SendError, is_definite_send_rejection};
use crate::http::{CallOptions, HttpClient, Method, SANDBOX_START_TIMEOUT};

/// `isValidPromptResult`.
pub fn is_valid_prompt_result(result: &PromptResult) -> bool {
    result.accepted && !result.message_id.is_empty() && result.deduplicated != Some(false)
}

fn send_path(kind: &SendKind, session_id: &str) -> Result<String, ClientError> {
    let suffix = match kind {
        SendKind::Prompt => "/prompt",
        SendKind::Steer => "/steer",
        SendKind::FollowUp => "/follow-up",
        SendKind::Other(other) => {
            return Err(ClientError::Invalid(format!("unknown send kind {other}")));
        }
    };
    Ok(session_path(session_id, suffix))
}

impl HttpClient {
    /// `POST /api/pi/sessions/:id/prompt`.
    pub fn send_prompt(
        &self,
        input: &PromptInput,
        directory: Option<&str>,
    ) -> Result<PromptResult, SendError> {
        self.send_with_receipt(SendKind::Prompt, input, directory)
    }

    /// `POST /api/pi/sessions/:id/steer`.
    pub fn send_steer(
        &self,
        input: &PromptInput,
        directory: Option<&str>,
    ) -> Result<PromptResult, SendError> {
        self.send_with_receipt(SendKind::Steer, input, directory)
    }

    /// `POST /api/pi/sessions/:id/follow-up`.
    pub fn send_follow_up(
        &self,
        input: &PromptInput,
        directory: Option<&str>,
    ) -> Result<PromptResult, SendError> {
        self.send_with_receipt(SendKind::FollowUp, input, directory)
    }

    /// Any send kind. `input.stream_epoch` must be the session's current
    /// epoch; an empty one is refused before sending (unconfirmed, like
    /// `assertSendEpochCurrent` throwing).
    pub fn send_with_receipt(
        &self,
        kind: SendKind,
        input: &PromptInput,
        directory: Option<&str>,
    ) -> Result<PromptResult, SendError> {
        if input.stream_epoch.is_empty() {
            return Err(SendError::unconfirmed(ClientError::Server {
                status: 409,
                code: Some(pc_protocol::ErrorCode::StaleStreamEpoch),
                message: Some("no stream epoch for this session".into()),
                reason: None,
                messages: None,
                retry_after: None,
                locked: false,
            }));
        }
        let path = send_path(&kind, &input.session_id).map_err(SendError::rejected)?;
        let query: Vec<(&str, &str)> = directory
            .filter(|d| !d.is_empty())
            .map(|d| vec![("directory", d)])
            .unwrap_or_default();
        let options = CallOptions::timeout(SANDBOX_START_TIMEOUT).no_retry();
        let outcome = self
            .json::<_, PromptResult>(Method::Post, &path, &query, Some(input), options)
            .and_then(|result| {
                if is_valid_prompt_result(&result) {
                    Ok(result)
                } else {
                    Err(ClientError::protocol("Malformed send response"))
                }
            });
        let error = match outcome {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        if error.code() == Some(&pc_protocol::ErrorCode::StaleStreamEpoch) {
            return Err(SendError::unconfirmed(error));
        }
        if is_definite_send_rejection(&error) {
            return Err(SendError::rejected(error));
        }
        if let Some(operation_id) = input.operation_id.as_deref().filter(|id| !id.is_empty()) {
            let lookup = SendReceiptInput {
                kind,
                operation_id: operation_id.to_owned(),
                stream_epoch: Some(input.stream_epoch.clone()),
            };
            // A failed lookup never masks the original outcome.
            if let Ok(SendReceiptResult::Accepted { receipt }) =
                self.send_receipt(&input.session_id, &lookup, directory)
            {
                return Ok(receipt);
            }
        }
        Err(SendError::unconfirmed(error))
    }

    /// `POST /api/pi/sessions/:id/send-receipt`: read-only lookup; the daemon
    /// never runs or replays the send. An unknown status or an `accepted`
    /// without a valid receipt is `DAEMON_PROTOCOL_MISMATCH`.
    pub fn send_receipt(
        &self,
        session_id: &str,
        input: &SendReceiptInput,
        directory: Option<&str>,
    ) -> Result<SendReceiptResult, ClientError> {
        let query: Vec<(&str, &str)> = directory
            .filter(|d| !d.is_empty())
            .map(|d| vec![("directory", d)])
            .unwrap_or_default();
        let result: SendReceiptResult = self.json(
            Method::Post,
            &session_path(session_id, "/send-receipt"),
            &query,
            Some(input),
            CallOptions::default(),
        )?;
        match &result {
            SendReceiptResult::Accepted { receipt } if !is_valid_prompt_result(receipt) => {
                Err(ClientError::protocol("Malformed send receipt"))
            }
            SendReceiptResult::Unrecognized => Err(ClientError::protocol("Malformed send receipt")),
            _ => Ok(result),
        }
    }
}
