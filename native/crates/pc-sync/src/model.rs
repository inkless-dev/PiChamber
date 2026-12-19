//! Transcript data model: the Rust shape of `PiReducerMessage`,
//! `PiReducerMessagePart` and the per-session lifecycle in
//! `packages/ui/src/lib/pi/reducers/reducerTypes.ts`.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use pc_protocol::model::{Attachment, MessageRender, ModelRef, RetryInfo, ToolRender, Usage};
use pc_protocol::{LifecycleState, ThinkingLevel, ToolState};
use serde_json::Value;

/// Milliseconds since the Unix epoch (JS numbers).
pub type Ms = f64;

/// Session lifecycle. TypeScript keeps `lifecycle`, `retry` and
/// `runningCommand` as three loose fields; here the retry metadata only exists
/// while retrying and a running command only while busy.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Lifecycle {
    #[default]
    Idle,
    /// A turn runs. `command` names an extension command running without an
    /// agent turn (`runningCommand`): no assistant message is live.
    Busy {
        command: Option<String>,
    },
    /// Pi waits to retry a failed provider call.
    Retry(RetryInfo),
    Error,
    Interrupted,
}

impl Lifecycle {
    pub const BUSY: Lifecycle = Lifecycle::Busy { command: None };

    /// Busy or retrying: work is in flight.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Busy { .. } | Self::Retry(_))
    }

    pub fn state(&self) -> LifecycleState {
        match self {
            Self::Idle => LifecycleState::Idle,
            Self::Busy { .. } => LifecycleState::Busy,
            Self::Retry(_) => LifecycleState::Retry,
            Self::Error => LifecycleState::Error,
            Self::Interrupted => LifecycleState::Interrupted,
        }
    }

    pub fn running_command(&self) -> Option<&str> {
        match self {
            Self::Busy { command } => command.as_deref(),
            _ => None,
        }
    }

    pub fn retry(&self) -> Option<&RetryInfo> {
        match self {
            Self::Retry(info) => Some(info),
            _ => None,
        }
    }

    /// Build from wire fields. Unknown states read as idle.
    pub fn from_wire(
        state: &LifecycleState,
        retry: Option<&RetryInfo>,
        command: Option<&str>,
    ) -> Self {
        match state {
            LifecycleState::Busy => Self::Busy {
                command: command.map(str::to_owned),
            },
            LifecycleState::Retry => Self::Retry(retry.cloned().unwrap_or_default()),
            LifecycleState::Error => Self::Error,
            LifecycleState::Interrupted => Self::Interrupted,
            LifecycleState::Idle | LifecycleState::Other(_) => Self::Idle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Extension,
}

/// `{ code, message? }` on an assistant message.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageError {
    pub code: String,
    pub message: Option<String>,
}

/// Extension-role fields (`extension.entry`, `extension.message`,
/// `session.bash.recorded`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExtensionInfo {
    pub custom_type: String,
    pub data: Option<Value>,
    pub details: Option<Value>,
    pub render: Option<MessageRender>,
}

/// Where an optimistic user row stands (see `outbox.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The server's copy of the message: echoed, hydrated, or never ours.
    Confirmed,
    /// Inserted locally by a send; the server has not echoed it yet.
    Optimistic,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Canonical id. For an optimistic row this is the client message id
    /// until the server echo re-keys it.
    pub id: String,
    /// Stable row key for views: the client message id of an optimistic send
    /// (kept after the echo re-keys `id`), otherwise `id`.
    pub row_key: String,
    pub role: Role,
    pub parent_id: Option<String>,
    pub created_at: Ms,
    pub text: String,
    pub thinking: String,
    /// The assistant message still owns live token or tool work.
    pub streaming: bool,
    pub duration_ms: Option<f64>,
    pub error: Option<MessageError>,
    pub model: Option<ModelRef>,
    pub thinking_level: Option<ThinkingLevel>,
    pub usage: Option<Usage>,
    pub extension: Option<ExtensionInfo>,
    pub delivery: Delivery,
    pub parts: Vec<Part>,
}

impl Message {
    pub fn new(id: impl Into<String>, role: Role, created_at: Ms) -> Self {
        let id = id.into();
        Self {
            row_key: id.clone(),
            id,
            role,
            parent_id: None,
            created_at,
            text: String::new(),
            thinking: String::new(),
            streaming: false,
            duration_ms: None,
            error: None,
            model: None,
            thinking_level: None,
            usage: None,
            extension: None,
            delivery: Delivery::Confirmed,
            parts: Vec::new(),
        }
    }

    pub fn part(&self, id: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.matches_id(id))
    }

    pub(crate) fn part_position(&self, id: &str) -> Option<usize> {
        self.parts.iter().position(|p| p.matches_id(id))
    }
}

/// Proof of append-only growth for one text or thinking part.
///
/// `epoch` changes only when the text changes in a way that is not a pure
/// append (canonical rewrite, hydration, reset). `generation` counts every
/// content change. A pacer keyed on `epoch` can keep its reveal cursor while
/// the epoch is unchanged, because the text it saw is still a prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppendEpoch {
    pub epoch: NonZeroU64,
    pub generation: u64,
}

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

impl AppendEpoch {
    /// A fresh, process-unique epoch.
    pub fn fresh() -> Self {
        let raw = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
        Self {
            epoch: NonZeroU64::new(raw).unwrap_or(NonZeroU64::MIN),
            generation: 0,
        }
    }
}

/// Text or thinking content plus its append epoch.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamText {
    text: String,
    stream: AppendEpoch,
}

/// How a text write changed the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextChange {
    Unchanged,
    Appended,
    Rewritten,
}

impl StreamText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            stream: AppendEpoch::fresh(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn epoch(&self) -> AppendEpoch {
        self.stream
    }

    /// Merge a stream delta (`applyAssistantTextDelta`).
    pub fn push_delta(&mut self, delta: &str) -> TextChange {
        if crate::text_delta::push_delta(&mut self.text, delta) {
            self.stream.generation += 1;
            TextChange::Appended
        } else {
            TextChange::Unchanged
        }
    }

    /// Replace the text. A value that extends the current text is an append.
    pub fn set(&mut self, value: &str) -> TextChange {
        if value == self.text {
            return TextChange::Unchanged;
        }
        if value.starts_with(self.text.as_str()) {
            self.text.push_str(&value[self.text.len()..]);
            self.stream.generation += 1;
            return TextChange::Appended;
        }
        value.clone_into(&mut self.text);
        self.stream = AppendEpoch::fresh();
        TextChange::Rewritten
    }

    /// Keep `previous`'s epoch when this text extends it (hydration that
    /// lands on a part the view already shows).
    pub(crate) fn inherit(&mut self, previous: &StreamText) {
        if self.text.starts_with(previous.text.as_str()) {
            self.stream = previous.stream;
            if self.text.len() != previous.text.len() {
                self.stream.generation += 1;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub tool_call_id: String,
    pub name: String,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub render: Option<ToolRender>,
    pub error: Option<String>,
    pub metadata: Option<Value>,
    pub is_error: Option<bool>,
    pub state: ToolState,
    pub started_at: Option<Ms>,
    pub ended_at: Option<Ms>,
}

impl ToolCall {
    pub fn is_running(&self) -> bool {
        matches!(self.state, ToolState::Running | ToolState::Pending)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FileRef {
    pub mime: Option<String>,
    pub filename: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartBody {
    Text(StreamText),
    Thinking(StreamText),
    Tool(Box<ToolCall>),
    Attachment(Attachment),
    File(FileRef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    Text,
    Thinking,
    Tool,
    Attachment,
    File,
}

impl PartKind {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Thinking => "thinking",
            Self::Tool => "tool",
            Self::Attachment => "attachment",
            Self::File => "file",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub id: String,
    /// Other ids the server used for this part (a live `partId` that landed
    /// on a hydrated part, as TypeScript stores the part under both keys).
    pub aliases: Vec<String>,
    pub index: u32,
    /// Still accepting deltas (text/thinking) or a live tool.
    pub streaming: bool,
    pub body: PartBody,
}

impl Part {
    pub fn kind(&self) -> PartKind {
        match self.body {
            PartBody::Text(_) => PartKind::Text,
            PartBody::Thinking(_) => PartKind::Thinking,
            PartBody::Tool(_) => PartKind::Tool,
            PartBody::Attachment(_) => PartKind::Attachment,
            PartBody::File(_) => PartKind::File,
        }
    }

    pub fn matches_id(&self, id: &str) -> bool {
        self.id == id || self.aliases.iter().any(|alias| alias == id)
    }

    /// Text of a text or thinking part.
    pub fn text(&self) -> Option<&StreamText> {
        match &self.body {
            PartBody::Text(text) | PartBody::Thinking(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn text_mut(&mut self) -> Option<&mut StreamText> {
        match &mut self.body {
            PartBody::Text(text) | PartBody::Thinking(text) => Some(text),
            _ => None,
        }
    }

    pub fn tool(&self) -> Option<&ToolCall> {
        match &self.body {
            PartBody::Tool(tool) => Some(tool),
            _ => None,
        }
    }
}

/// `toClientTimestamp`: shift a server timestamp onto the local clock.
pub fn to_client_timestamp(
    server: Option<Ms>,
    server_now: Option<Ms>,
    client_now: Ms,
) -> Option<Ms> {
    let server = server.filter(|v| v.is_finite())?;
    match server_now.filter(|v| v.is_finite()) {
        Some(now) => Some(server - (now - client_now)),
        None => Some(server),
    }
}
