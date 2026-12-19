//! Typed payloads of the public event stream, one per event name in
//! `PiEventName`. Field presence mirrors `projectEventFrame` in
//! `packages/web/server/lib/pi/routes.js`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::enums::{
    DialogDismissReason, EditorMode, ErrorCode, InterruptReason, LifecycleState, MessageRole,
    ModelSource, NotifyLevel, SurfaceDismissReason, ThinkingLevel, ToolState, WidgetPlacement,
};
use crate::error::PiError;
use crate::extension::{ComposerControl, PanelPayload};
use crate::model::{
    BashExecution, BashRecordedDetails, EpochMs, MessagePart, MessageRender, ModelRef,
    PendingInputSummary, RetryInfo, SessionSnapshot, ToolRender, Usage,
};

/// `Record<string, never>`: `session.deleted`, `session.tree.updated`,
/// `session.moved`. Extra fields are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EmptyPayload {}

/// `session.snapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotPayload {
    pub snapshot: SessionSnapshot,
}

/// `session.lifecycle`: state plus flattened `PiRetryInfo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecyclePayload {
    pub state: LifecycleState,
    /// Extension command (`/name`) a busy session runs without a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_started_at: Option<EpochMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_now: Option<EpochMs>,
    #[serde(flatten)]
    pub retry: RetryInfo,
}

/// `session.updated`. Empty title: Pi cleared the session name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUpdatedPayload {
    pub title: String,
}

/// `session.input`. `pending: None` (wire `null`) means nothing pending.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInputPayload {
    pub pending: Option<PendingInputSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_now: Option<EpochMs>,
}

/// `session.bash`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BashPayload {
    pub bash: BashExecution,
}

/// `session.bash.output`: append `delta`, or replace with `output` when
/// `reset` is true.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BashOutputPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
}

/// The transcript row of `session.bash.recorded`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BashRecordedMessage {
    pub id: String,
    pub created_at: EpochMs,
    /// Always `pichamber.bash`.
    pub custom_type: String,
    pub details: BashRecordedDetails,
}

/// `session.bash.recorded`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BashRecordedPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub message: BashRecordedMessage,
}

/// `assistant.message.start` (`PiMessageStartPayload`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageStartPayload {
    pub message_id: String,
    pub role: MessageRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// User messages have no delta stream; their text arrives here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// `file` parts known at prompt time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<MessagePart>>,
    pub started_at: EpochMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<ThinkingLevel>,
}

/// `assistant.message.delta` and `assistant.thinking.delta`.
///
/// `delta` is not guaranteed to be a pure suffix: replay and some providers
/// send cumulative snapshots or chunks that overlap the assembled tail.
/// Consumers merge with the `applyAssistantTextDelta` rules
/// (`packages/ui/src/lib/pi/text-delta.ts`); this crate does not merge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeltaPayload {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_id: Option<String>,
    /// Pi content-block index; repeated deltas for one block share it.
    pub content_index: u32,
    pub delta: Arc<str>,
}

/// `assistant.message.end` (`PiMessageEndPayload`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageEndPayload {
    pub message_id: String,
    /// Final text; authoritative over the assembled deltas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<ThinkingLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    /// Pi is about to run tool calls from this message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PiError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// `session.tool.start|update|end` (`PiToolUpdatePayload`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolUpdatePayload {
    pub tool_call_id: String,
    pub part_id: String,
    pub message_id: String,
    pub name: String,
    pub state: ToolState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<ToolRender>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Renderer metadata (edit diffs, truncation notes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<EpochMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<EpochMs>,
    /// Server clock sampled with the timestamps, for clock correction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_now: Option<EpochMs>,
}

/// `session.model`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelPayload {
    pub model: ModelRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ModelSource>,
}

/// `session.thinking`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionThinkingPayload {
    pub thinking: ThinkingLevel,
}

/// `session.error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionErrorPayload {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `session.interrupted`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedPayload {
    pub reason: InterruptReason,
    /// The message was mid-stream when interrupted.
    pub streaming: bool,
}

/// `session.openUrl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenUrlPayload {
    pub id: String,
    pub url: String,
    /// False: never open by itself.
    pub attributed: bool,
    pub created_at: EpochMs,
    pub server_now: EpochMs,
}

/// `session.archive`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivePayload {
    pub archived: bool,
}

/// `extension.entry` (`pi.appendEntry`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEntryPayload {
    pub id: String,
    pub custom_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    pub created_at: EpochMs,
}

/// `extension.message` (`pi.sendMessage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionMessagePayload {
    pub id: String,
    pub custom_type: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<MessageRender>,
    pub created_at: EpochMs,
}

/// `extension.notify`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyPayload {
    pub message: String,
    pub level: NotifyLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<EpochMs>,
}

/// `extension.catalog`: which catalogs to reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<bool>,
}

/// `extension.editor`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorPayload {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<EditorMode>,
}

/// `extension.title`. No title clears the override.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitlePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// `extension.status`. No text clears the key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusPayload {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// `extension.control`: `{ control }` or `{ id, removed: true }`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<ComposerControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

/// `extension.panel`: `{ panel, keepBody?, keepHtml? }` or
/// `{ id, removed: true }`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelEventPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<PanelPayload>,
    /// Header only; keep the last body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_body: Option<bool>,
    /// Body carries `data` only; keep the last HTML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_html: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

/// `extension.widget`. No lines clears the key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPayload {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<WidgetPlacement>,
}

/// `extension.dialog.dismiss`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogDismissPayload {
    pub request_id: String,
    pub reason: DialogDismissReason,
}

/// `extension.editor.track`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorTrackPayload {
    pub enabled: bool,
}

/// `extension.custom.dismiss`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceDismissPayload {
    pub surface_id: String,
    pub reason: SurfaceDismissReason,
}

/// `extension.error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionErrorPayload {
    /// Path-free extension name or `<runtime>` label.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub message: String,
}
