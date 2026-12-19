//! [`ExtensionApi`]: the blocking extension routes on
//! [`pc_client::HttpClient`], mirroring `PiClient.respondToExtensionDialog`
//! and `PiClient.runExtensionCommand` in `lib/pi/client.ts`, with the
//! server's argument checks (`routes.js`) applied before sending.
//!
//! Every method blocks; run it on `pc_client::Workers`. Composer controls
//! (`POST /api/pi/extensions/control`) already live on `HttpClient` as
//! `run_extension_control`.
//!
//! Retry policy:
//! - `respond`: default (one transient retry). A retried answer the daemon
//!   already took comes back as `EXTENSION_DIALOG_NOT_PENDING`, which
//!   [`RespondOutcome::NotPending`] treats as done.
//! - `run_command`: never retried. A click runs a command once, and a lost
//!   answer must not run it again.

use pc_client::http::CallOptions;
use pc_client::{ClientError, HttpClient, Method};
use pc_protocol::extension::DialogResponseInput;
use serde::{Deserialize, Serialize};

use crate::command::{normalize_command_args, parse_command_name};
use crate::js::utf16_len;

/// `MAX_EXTENSION_CHOICE_NOTE_CHARS` (server `extension-protocol.js`).
pub const MAX_CHOICE_NOTE_CHARS: usize = 2_000;
/// `MAX_EXTENSION_CHOICE_ID_CHARS`.
pub const MAX_CHOICE_ID_CHARS: usize = 64;
/// Longest session id the routes accept.
pub const MAX_SESSION_ID_CHARS: usize = 256;
/// Longest `values` key and value of a form answer.
pub const MAX_FORM_KEY_CHARS: usize = 128;
pub const MAX_FORM_VALUE_CHARS: usize = 8_000;
/// Longest `args` the command route accepts (the client sends at most 2,000).
pub const MAX_COMMAND_ARGS_WIRE: usize = 4_096;
/// Longest `clientId` the command route accepts.
pub const MAX_CLIENT_ID_CHARS: usize = 128;

/// The server code for an answer to a dialog that is no longer pending
/// (another device answered, it timed out, or the session ended).
pub const DIALOG_NOT_PENDING_CODE: &str = "EXTENSION_DIALOG_NOT_PENDING";

/// `POST /api/pi/extensions/command` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInput {
    pub session_id: String,
    /// Command name without the leading `/`.
    pub command: String,
    /// One normalized line; omitted when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    /// This client's id, so the daemon can tell who clicked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Routes a session the server has not written yet (a draft) to the
    /// daemon that runs its project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

impl CommandInput {
    /// `runSessionCommand`: arguments are normalized and left out when empty.
    pub fn new(
        session_id: &str,
        directory: Option<&str>,
        client_id: Option<&str>,
        command: &str,
        args: Option<&str>,
    ) -> Self {
        let args = normalize_command_args(args);
        Self {
            session_id: session_id.to_owned(),
            command: command.to_owned(),
            args: (!args.is_empty()).then_some(args),
            client_id: client_id.filter(|c| !c.is_empty()).map(str::to_owned),
            directory: directory.filter(|d| !d.is_empty()).map(str::to_owned),
        }
    }

    /// The server's checks for the route (`INVALID_ARGUMENT` otherwise).
    pub fn validate(&self) -> Result<(), ClientError> {
        let bad = self.session_id.is_empty()
            || utf16_len(&self.session_id) > MAX_SESSION_ID_CHARS
            || parse_command_name(&self.command).is_none()
            || self
                .args
                .as_deref()
                .is_some_and(|a| utf16_len(a) > MAX_COMMAND_ARGS_WIRE)
            || self
                .client_id
                .as_deref()
                .is_some_and(|c| utf16_len(c) > MAX_CLIENT_ID_CHARS)
            || self
                .directory
                .as_deref()
                .is_some_and(|d| utf16_len(d) > 4_096);
        if bad {
            return Err(ClientError::Invalid("invalid extension command".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct CommandResult {
    #[serde(default)]
    ran: Option<bool>,
}

/// How an answer to a dialog ended. Both variants mean the dialog is done:
/// take it off the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RespondOutcome {
    /// The daemon took the answer (204).
    Answered,
    /// 404 `EXTENSION_DIALOG_NOT_PENDING`: it was already answered elsewhere
    /// or gone; counts as done.
    NotPending,
}

/// The server's checks for `/api/pi/extensions/respond`
/// (`INVALID_ARGUMENT` otherwise), run before the request leaves.
pub fn validate_dialog_response(input: &DialogResponseInput) -> Result<(), ClientError> {
    let note_bad = input.note.as_deref().is_some_and(|note| {
        utf16_len(note) > MAX_CHOICE_NOTE_CHARS
            || input
                .value
                .as_deref()
                .is_none_or(|value| utf16_len(value) > MAX_CHOICE_ID_CHARS)
    });
    let values_bad = input.values.as_ref().is_some_and(|values| {
        values.iter().any(|(key, value)| {
            key.is_empty()
                || utf16_len(key) > MAX_FORM_KEY_CHARS
                || utf16_len(value) > MAX_FORM_VALUE_CHARS
        })
    });
    let bad = input.request_id.is_empty()
        || input
            .session_id
            .as_deref()
            .is_some_and(|s| utf16_len(s) > MAX_SESSION_ID_CHARS)
        || note_bad
        || values_bad;
    if bad {
        return Err(ClientError::Invalid("invalid dialog response".into()));
    }
    Ok(())
}

/// Whether an error is the server saying the dialog is no longer pending.
pub fn is_dialog_not_pending(error: &ClientError) -> bool {
    error.status() == Some(404)
        && error
            .code()
            .is_some_and(|code| code.as_str() == DIALOG_NOT_PENDING_CODE)
}

/// Extension dialog and command routes.
pub trait ExtensionApi {
    /// `POST /api/pi/extensions/respond` (204). Answers a blocking dialog;
    /// a body with no answer field cancels it. `session_id` and `directory`
    /// route the answer to the daemon that runs the session (a sandboxed
    /// project's is not the main one); without them the tool that asked can
    /// wait forever.
    ///
    /// A dialog another device already answered is
    /// [`RespondOutcome::NotPending`], not an error; any other failure leaves
    /// the dialog in place.
    fn respond_to_dialog(&self, input: &DialogResponseInput)
    -> Result<RespondOutcome, ClientError>;

    /// `POST /api/pi/extensions/command`. `true` when the daemon ran the
    /// command. The daemon refuses a command the session's extensions do not
    /// register (409 `COMMAND_UNAVAILABLE`).
    fn run_extension_command(&self, input: &CommandInput) -> Result<bool, ClientError>;
}

impl ExtensionApi for HttpClient {
    fn respond_to_dialog(
        &self,
        input: &DialogResponseInput,
    ) -> Result<RespondOutcome, ClientError> {
        validate_dialog_response(input)?;
        match self.empty(
            Method::Post,
            "/api/pi/extensions/respond",
            &[],
            Some(input),
            CallOptions::default(),
        ) {
            Ok(()) => Ok(RespondOutcome::Answered),
            Err(error) if is_dialog_not_pending(&error) => Ok(RespondOutcome::NotPending),
            Err(error) => Err(error),
        }
    }

    fn run_extension_command(&self, input: &CommandInput) -> Result<bool, ClientError> {
        input.validate()?;
        let result: Option<CommandResult> = self.json(
            Method::Post,
            "/api/pi/extensions/command",
            &[],
            Some(input),
            CallOptions::default().no_retry(),
        )?;
        Ok(result.and_then(|r| r.ran) == Some(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_protocol::ErrorCode;

    fn server_error(status: u16, code: Option<&str>) -> ClientError {
        ClientError::Server {
            status,
            code: code.map(ErrorCode::from_wire),
            message: None,
            reason: None,
            messages: None,
            retry_after: None,
            locked: false,
        }
    }

    #[test]
    fn command_input_normalizes_args_and_omits_empties() {
        let input = CommandInput::new("s1", Some("/repo"), Some("tab-1"), "go", Some("  a\nb "));
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "sessionId": "s1", "command": "go", "args": "a b", "clientId": "tab-1", "directory": "/repo" })
        );
        let bare = CommandInput::new("s1", Some(""), None, "go", Some("  "));
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            serde_json::json!({ "sessionId": "s1", "command": "go" })
        );
    }

    #[test]
    fn command_input_validation_matches_the_route() {
        assert!(
            CommandInput::new("s1", None, None, "go", None)
                .validate()
                .is_ok()
        );
        assert!(
            CommandInput::new("", None, None, "go", None)
                .validate()
                .is_err()
        );
        assert!(
            CommandInput::new("s1", None, None, "bad name", None)
                .validate()
                .is_err()
        );
        assert!(
            CommandInput::new(&"s".repeat(257), None, None, "go", None)
                .validate()
                .is_err()
        );
        assert!(
            CommandInput::new("s1", None, Some(&"c".repeat(129)), "go", None)
                .validate()
                .is_err()
        );
    }

    #[test]
    fn dialog_response_serializes_only_the_answer_fields() {
        let cancel = DialogResponseInput {
            request_id: "r1".into(),
            session_id: Some("s1".into()),
            cancelled: Some(true),
            ..DialogResponseInput::default()
        };
        assert_eq!(
            serde_json::to_value(&cancel).unwrap(),
            serde_json::json!({ "requestId": "r1", "sessionId": "s1", "cancelled": true })
        );
    }

    #[test]
    fn dialog_response_validation_matches_the_route() {
        let ok = DialogResponseInput {
            request_id: "r".into(),
            ..DialogResponseInput::default()
        };
        assert!(validate_dialog_response(&ok).is_ok());
        assert!(validate_dialog_response(&DialogResponseInput::default()).is_err());
        // A note needs a value (the choice id) and is capped.
        let note_only = DialogResponseInput {
            note: Some("n".into()),
            ..ok.clone()
        };
        assert!(validate_dialog_response(&note_only).is_err());
        let with_value = DialogResponseInput {
            note: Some("n".into()),
            value: Some("b".into()),
            ..ok.clone()
        };
        assert!(validate_dialog_response(&with_value).is_ok());
        let long_note = DialogResponseInput {
            note: Some("n".repeat(2_001)),
            value: Some("b".into()),
            ..ok.clone()
        };
        assert!(validate_dialog_response(&long_note).is_err());
        let long_id = DialogResponseInput {
            note: Some("n".into()),
            value: Some("b".repeat(65)),
            ..ok.clone()
        };
        assert!(validate_dialog_response(&long_id).is_err());
        let bad_values = DialogResponseInput {
            values: Some([(String::new(), "x".to_owned())].into_iter().collect()),
            ..ok.clone()
        };
        assert!(validate_dialog_response(&bad_values).is_err());
        let long_value = DialogResponseInput {
            values: Some([("k".to_owned(), "x".repeat(8_001))].into_iter().collect()),
            ..ok
        };
        assert!(validate_dialog_response(&long_value).is_err());
    }

    #[test]
    fn not_pending_is_a_404_with_its_code() {
        assert!(is_dialog_not_pending(&server_error(
            404,
            Some(DIALOG_NOT_PENDING_CODE)
        )));
        assert!(!is_dialog_not_pending(&server_error(404, None)));
        assert!(!is_dialog_not_pending(&server_error(
            500,
            Some(DIALOG_NOT_PENDING_CODE)
        )));
        assert!(!is_dialog_not_pending(&ClientError::Timeout));
    }
}
