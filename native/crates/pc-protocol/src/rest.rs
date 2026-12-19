//! REST request and response bodies for the chat MVP (`/api/pi/*`).
//!
//! Status codes worth knowing: create session answers 201 with a session
//! detail; prompt/steer/follow-up answer 202 with [`PromptResult`];
//! abort/model/thinking/rename/delete answer 204 with no body. Errors use
//! [`crate::ErrorResponse`].

use serde::{Deserialize, Serialize};

use crate::enums::{CommandSource, LifecycleState, RuntimeState, SendKind, ThinkingLevel};
use crate::error::PiError;
use crate::model::{
    Attachment, CompactionInfo, EpochMs, LiveExtras, MessageView, ModelRef, PendingInputSummary,
    Provider, RetryInfo, Session,
};

/// `GET /api/pi/runtime` (`PiRuntimeHealth`). A 503 carries the same shape
/// with `state: unavailable` and `error`, but no `capabilities`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeHealth {
    pub protocol_version: u32,
    pub state: RuntimeState,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PiError>,
}

impl RuntimeHealth {
    /// Whether the daemon advertises `capability`.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

/// `PiProject`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub directory: String,
    pub selected: bool,
}

/// `GET /api/pi/projects`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListResponse {
    pub projects: Vec<Project>,
}

/// `POST /api/pi/projects/select` request and response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSelect {
    pub directory: String,
}

/// `PiSessionListLiveStatus`. Absent on a row means unknown, never idle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListLiveStatus {
    pub lifecycle: LifecycleState,
    /// Daemon sequence at sampling time.
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_started_at: Option<EpochMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_now: Option<EpochMs>,
}

/// `PiSessionListInputState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListInputState {
    pub pending: Option<PendingInputSummary>,
    pub sequence: u64,
}

/// `PiSessionListItem`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListItem {
    pub session: Session,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub updated_at: EpochMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<SessionListLiveStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_state: Option<SessionListInputState>,
    /// Set when `live`/`inputState` came from another daemon's stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
}

/// `GET /api/pi/sessions[?directory=]` (`PiSessionListResponse`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListResponse {
    pub sessions: Vec<SessionListItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Engines whose listing failed: the list is partial for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete_engines: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
}

/// `POST /api/pi/sessions` body (`PiSessionCreateInput`). Answers 201 with a
/// [`SessionDetailResponse`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreateInput {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_session_id: Option<String>,
}

/// `PiNavigationMeta` (only on `POST .../navigate`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigationMeta {
    pub target_entry_id: String,
    pub previous_leaf_id: Option<String>,
    pub new_leaf_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_text: Option<String>,
}

/// `GET /api/pi/sessions/:id` (and `/snapshot`, create, fork, clone,
/// navigate): `PiSessionDetailResponse`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetailResponse {
    pub session: Session,
    pub messages: Vec<MessageView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_more_before: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_cursor: Option<String>,
    /// `-1` for a read-only detail.
    pub last_sequence: i64,
    pub is_streaming: bool,
    pub lifecycle: LifecycleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_started_at: Option<EpochMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_now: Option<EpochMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
    /// Navigate responses only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub navigation: Option<NavigationMeta>,
    #[serde(flatten)]
    pub extras: LiveExtras,
}

/// Query of `GET /api/pi/sessions/:id/messages` (`limit` 1..=100).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagesQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `GET /api/pi/sessions/:id/messages` (`PiSessionMessagesResponse`). The
/// server projects it like a detail, so detail-only fields are ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessagesResponse {
    pub session: Session,
    pub messages: Vec<MessageView>,
    #[serde(default)]
    pub has_more_before: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_cursor: Option<String>,
    /// Observation time only; a page does not cover intervening events.
    pub last_sequence: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_now: Option<EpochMs>,
}

/// An uploaded attachment named in a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub id: String,
}

/// `POST /api/pi/sessions/:id/prompt|steer|follow-up` body
/// (`PiPromptInput & { streamEpoch }`). `directory` goes in the query.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptInput {
    pub session_id: String,
    pub text: String,
    /// Required by the server: the epoch the send was made under.
    pub stream_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<AttachmentRef>>,
    /// Stable send-intent id for the receipt lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
}

/// 202 response of a send (`PiPromptResult`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResult {
    pub accepted: bool,
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deduplicated: Option<bool>,
}

/// `POST /api/pi/sessions/:id/send-receipt` body (`PiSendReceiptInput`
/// without `sessionId`, which is in the path).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendReceiptInput {
    pub kind: SendKind,
    pub operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
}

/// `PiSendReceiptResult`. Only `Accepted` proves the send ran; never replay
/// on the others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SendReceiptResult {
    Accepted {
        receipt: PromptResult,
    },
    Pending,
    Expired,
    Unknown,
    /// A status this build does not know; treat like `Unknown`.
    #[serde(other)]
    Unrecognized,
}

/// `POST /api/pi/sessions/:id/model` body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelInput {
    pub session_id: String,
    pub model: ModelRef,
}

/// `POST /api/pi/sessions/:id/thinking` body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetThinkingInput {
    pub session_id: String,
    pub thinking: ThinkingLevel,
}

/// `PATCH /api/pi/sessions/:id` body. `POST .../abort` and `DELETE` send no
/// body; all three answer 204.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameInput {
    pub session_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

/// `GET /api/pi/providers` (`PiProviderListResponse`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderListResponse {
    pub providers: Vec<Provider>,
    /// Default model for new sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<ModelRef>,
}

/// `PiCommand`. Skills are named `skill:<name>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub source: CommandSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// `GET /api/pi/commands[?directory=]` (`PiCommandListResponse`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandListResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    pub commands: Vec<Command>,
}

/// `PiEngineInfo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub id: String,
    pub label: String,
    pub commands: Vec<String>,
}

/// `GET /api/pi/engines`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineListResponse {
    pub engines: Vec<EngineInfo>,
}

/// One row of `GET /api/pi/sessions/pending-input`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInputEntry {
    pub session_id: String,
    pub directory: String,
    pub pending: PendingInputSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
}

/// A project daemon's sampling cursor in the pending-input list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPosition {
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
}

/// `GET /api/pi/sessions/pending-input` (`PiPendingInputListResponse`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInputListResponse {
    pub sessions: Vec<PendingInputEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_epoch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streams: Option<std::collections::BTreeMap<String, StreamPosition>>,
    /// Some daemon did not answer; missing rows may still be pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete: Option<bool>,
}

/// `POST /api/pi/attachments` body. `base64` holds the file bytes.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateInput {
    pub filename: String,
    pub mime: String,
    pub base64: String,
}

impl std::fmt::Debug for AttachmentCreateInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentCreateInput")
            .field("filename", &self.filename)
            .field("mime", &self.mime)
            .field("base64_len", &self.base64.len())
            .finish()
    }
}

/// `POST /api/pi/attachments` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateResponse {
    pub attachment: Attachment,
}
