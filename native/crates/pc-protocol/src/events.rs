//! The public event envelope (`PiEventEnvelope`) and the typed [`Event`]
//! enum over every `PiEventName`.
//!
//! Decoding never fails the stream for payload reasons:
//! - an unknown `name` becomes [`Event::Unknown`] with the raw payload;
//! - a known `name` whose payload does not match its type becomes
//!   [`Event::Malformed`] with the raw payload and the decode error.
//!
//! Only a broken envelope (not JSON, missing `sequence`, ...) is an `Err`.

use serde::de::DeserializeOwned;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::extension::{DialogPayload, ExtensionWorking, SurfaceFrame, SurfaceMeta};
use crate::model::{CompactionInfo, QueueDepths};
use crate::payloads::*;

/// Something an event payload can be decoded from: an owned `Value` or a
/// borrowed raw JSON slice.
pub trait PayloadSource {
    fn parse<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error>;
    fn to_value(&self) -> Value;
}

impl PayloadSource for Value {
    fn parse<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        T::deserialize(self)
    }
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl PayloadSource for RawValue {
    fn parse<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_str(self.get())
    }
    fn to_value(&self) -> Value {
        serde_json::from_str(self.get()).unwrap_or(Value::Null)
    }
}

macro_rules! events {
    ($($(#[$meta:meta])* $variant:ident($ty:ty) = $wire:literal,)+) => {
        /// Every event name the TS protocol defines (`PI_EVENT_KINDS`).
        pub const EVENT_NAMES: &[&str] = &[$($wire,)+];

        /// A decoded event payload, discriminated by the envelope `name`.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Event {
            $($(#[$meta])* $variant($ty),)+
            /// An event name this build does not know.
            Unknown { name: String, payload: Value },
            /// A known name whose payload failed to decode.
            Malformed { name: String, payload: Value, error: String },
        }

        impl Event {
            /// The wire event name.
            pub fn name(&self) -> &str {
                match self {
                    $(Self::$variant(_) => $wire,)+
                    Self::Unknown { name, .. } | Self::Malformed { name, .. } => name,
                }
            }

            /// Decode a payload for `name`. Never fails; see module docs.
            pub fn decode<S: PayloadSource + ?Sized>(name: &str, payload: &S) -> Self {
                match name {
                    $($wire => match payload.parse::<$ty>() {
                        Ok(value) => Self::$variant(value),
                        Err(error) => Self::Malformed {
                            name: name.to_owned(),
                            payload: payload.to_value(),
                            error: error.to_string(),
                        },
                    },)+
                    _ => Self::Unknown { name: name.to_owned(), payload: payload.to_value() },
                }
            }
        }

        struct PayloadSer<'a>(&'a Event);

        impl Serialize for PayloadSer<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                match self.0 {
                    $(Event::$variant(value) => value.serialize(serializer),)+
                    Event::Unknown { payload, .. } | Event::Malformed { payload, .. } => {
                        payload.serialize(serializer)
                    }
                }
            }
        }
    };
}

events! {
    SessionSnapshot(Box<SnapshotPayload>) = "session.snapshot",
    SessionLifecycle(LifecyclePayload) = "session.lifecycle",
    SessionDeleted(EmptyPayload) = "session.deleted",
    SessionUpdated(SessionUpdatedPayload) = "session.updated",
    SessionTreeUpdated(EmptyPayload) = "session.tree.updated",
    SessionInput(SessionInputPayload) = "session.input",
    SessionBash(Box<BashPayload>) = "session.bash",
    SessionBashOutput(BashOutputPayload) = "session.bash.output",
    SessionBashRecorded(Box<BashRecordedPayload>) = "session.bash.recorded",
    AssistantMessageStart(Box<MessageStartPayload>) = "assistant.message.start",
    /// Hot path; see [`crate::fast`].
    AssistantMessageDelta(DeltaPayload) = "assistant.message.delta",
    AssistantMessageEnd(Box<MessageEndPayload>) = "assistant.message.end",
    /// Hot path; see [`crate::fast`].
    AssistantThinkingDelta(DeltaPayload) = "assistant.thinking.delta",
    ToolStart(Box<ToolUpdatePayload>) = "session.tool.start",
    ToolUpdate(Box<ToolUpdatePayload>) = "session.tool.update",
    ToolEnd(Box<ToolUpdatePayload>) = "session.tool.end",
    SessionQueue(QueueDepths) = "session.queue",
    SessionModel(SessionModelPayload) = "session.model",
    SessionThinking(SessionThinkingPayload) = "session.thinking",
    SessionCompaction(Box<CompactionInfo>) = "session.compaction",
    SessionError(SessionErrorPayload) = "session.error",
    SessionInterrupted(InterruptedPayload) = "session.interrupted",
    SessionOpenUrl(OpenUrlPayload) = "session.openUrl",
    SessionArchive(ArchivePayload) = "session.archive",
    /// Server-made (`sequence` 0, no epoch): drop live state and refetch.
    SessionMoved(EmptyPayload) = "session.moved",
    ExtensionEntry(Box<ExtensionEntryPayload>) = "extension.entry",
    ExtensionMessage(Box<ExtensionMessagePayload>) = "extension.message",
    ExtensionNotify(NotifyPayload) = "extension.notify",
    ExtensionCatalog(CatalogPayload) = "extension.catalog",
    ExtensionEditor(EditorPayload) = "extension.editor",
    ExtensionTitle(TitlePayload) = "extension.title",
    ExtensionStatus(StatusPayload) = "extension.status",
    ExtensionControl(Box<ControlPayload>) = "extension.control",
    ExtensionPanel(Box<PanelEventPayload>) = "extension.panel",
    ExtensionWidget(WidgetPayload) = "extension.widget",
    ExtensionDialog(Box<DialogPayload>) = "extension.dialog",
    ExtensionDialogDismiss(DialogDismissPayload) = "extension.dialog.dismiss",
    ExtensionWorking(ExtensionWorking) = "extension.working",
    ExtensionEditorTrack(EditorTrackPayload) = "extension.editor.track",
    ExtensionCustom(Box<SurfaceMeta>) = "extension.custom",
    ExtensionCustomFrame(Box<SurfaceFrame>) = "extension.custom.frame",
    ExtensionCustomDismiss(SurfaceDismissPayload) = "extension.custom.dismiss",
    ExtensionError(ExtensionErrorPayload) = "extension.error",
}

/// `PiEventEnvelope`: one SSE `data:` line of `GET /api/pi/events`.
#[derive(Debug, Clone, PartialEq)]
pub struct EventEnvelope {
    /// `PI_PUBLIC_PROTOCOL_VERSION` (1).
    pub protocol_version: u32,
    /// Always `"event"`; kept so the envelope round-trips.
    pub kind: String,
    /// Monotonic per daemon stream. `session.moved` uses 0.
    pub sequence: u64,
    pub session_id: String,
    pub directory: String,
    /// Opaque daemon lifetime id; a change means the daemon restarted and
    /// only a snapshot may set the new baseline.
    pub stream_epoch: Option<String>,
    /// Project daemon that emitted the event; absent for the main daemon.
    pub stream: Option<String>,
    /// Opaque resume position of every project daemon after this event.
    pub cursor: Option<String>,
    /// Set on a draft session's events.
    pub draft: Option<bool>,
    pub event: Event,
}

impl EventEnvelope {
    /// The wire event name.
    pub fn name(&self) -> &str {
        self.event.name()
    }

    /// Decode one SSE data line. The payload is parsed once, straight from
    /// the line, into its typed struct (no intermediate `Value`).
    pub fn from_json(line: &str) -> Result<Self, serde_json::Error> {
        let raw: WireEnvelope<String, &RawValue> = serde_json::from_str(line)?;
        let event = Event::decode(&raw.name, raw.payload);
        Ok(raw.into_envelope(event))
    }
}

/// The envelope as it sits on the wire. Generic over the payload so the SSE
/// path can borrow it as `&RawValue`. No `flatten`: `RawValue` cannot pass
/// through serde's buffered content.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEnvelope<N, P> {
    protocol_version: u32,
    kind: String,
    name: N,
    sequence: u64,
    session_id: String,
    directory: String,
    payload: P,
    #[serde(default)]
    stream_epoch: Option<String>,
    #[serde(default)]
    stream: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    draft: Option<bool>,
}

impl<N, P> WireEnvelope<N, P> {
    fn into_envelope(self, event: Event) -> EventEnvelope {
        EventEnvelope {
            protocol_version: self.protocol_version,
            kind: self.kind,
            sequence: self.sequence,
            session_id: self.session_id,
            directory: self.directory,
            stream_epoch: self.stream_epoch,
            stream: self.stream,
            cursor: self.cursor,
            draft: self.draft,
            event,
        }
    }
}

impl<'de> Deserialize<'de> for EventEnvelope {
    /// Generic path (works from any deserializer, including `Value`).
    /// Prefer [`EventEnvelope::from_json`] for SSE lines.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = WireEnvelope::<String, Value>::deserialize(deserializer)?;
        let event = Event::decode(&raw.name, &raw.payload);
        Ok(raw.into_envelope(event))
    }
}

impl Serialize for EventEnvelope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut s = serializer.serialize_struct("PiEventEnvelope", 11)?;
        s.serialize_field("protocolVersion", &self.protocol_version)?;
        s.serialize_field("kind", &self.kind)?;
        s.serialize_field("name", self.event.name())?;
        s.serialize_field("sequence", &self.sequence)?;
        s.serialize_field("sessionId", &self.session_id)?;
        s.serialize_field("directory", &self.directory)?;
        s.serialize_field("payload", &PayloadSer(&self.event))?;
        if let Some(value) = &self.stream_epoch {
            s.serialize_field("streamEpoch", value)?;
        }
        if let Some(value) = &self.stream {
            s.serialize_field("stream", value)?;
        }
        if let Some(value) = &self.cursor {
            s.serialize_field("cursor", value)?;
        }
        if let Some(value) = &self.draft {
            s.serialize_field("draft", value)?;
        }
        s.end()
    }
}
