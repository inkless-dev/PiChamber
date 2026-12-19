//! Display entries: the Rust shape of `ChatMessageEntry` as the React chat
//! sees it after `piMessageToRecord` (`lib/chat/pi-to-renderable.ts`) and the
//! render-time overlays.
//!
//! An [`Entry`] borrows from the [`Transcript`]; nothing is copied. Parts are
//! produced on demand by [`Entry::parts`], following `piMessageToRecord`:
//! message-level thinking and text become synthetic parts when the message
//! has no part of that kind.

use std::borrow::Cow;

use pc_protocol::model::{BashExecution, CompactionInfo};
use pc_sync::{Message, Ms, Notice, PartBody, Role, ToolCall, Transcript};

/// Display role (`resolveMessageRole`). `Other` stands for roles Pi never
/// sends (`system`), kept so the TypeScript cases port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRole {
    User,
    Assistant,
    Extension,
    Other,
}

/// `info.finish` of a projected assistant: settled messages only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Finish {
    Stop,
    Error,
}

/// `info.error`: the assistant's own error, or an overlay notice.
#[derive(Debug, Clone, PartialEq)]
pub enum EntryError<'a> {
    /// `{ name: code, message }` from the server.
    Assistant {
        code: &'a str,
        message: Option<&'a str>,
    },
    /// `SessionRetry` (`applyRetryOverlay`).
    Retry { message: Cow<'a, str> },
    /// `SessionCompaction` (`applyCompactionOverlay`).
    Compaction(&'a CompactionInfo),
}

/// Where an entry comes from.
#[derive(Debug, Clone, Copy)]
pub enum EntrySource<'a> {
    Message(&'a Message),
    /// `pichamber.notice` overlay row (`applyExtensionNoticeOverlay`).
    Notice(&'a Notice),
    /// Live `pichamber.bash` row (`applyBashExecutionOverlay`).
    Bash(&'a BashExecution),
    /// Synthetic retry or compaction assistant, or a test entry.
    Synthetic,
}

/// Which slot of a message a part lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartSlot {
    /// Index into `Message::parts` (or the test part list).
    Index(u32),
    /// `${messageId}:thinking`, synthesized from `Message::thinking`.
    Thinking,
    /// `${messageId}:text`, synthesized from `Message::text`.
    Text,
}

/// Owned reference to a part: resolve with [`crate::resolve_part`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PartRef {
    pub message_id: String,
    pub slot: PartSlot,
}

/// Part kinds after `mapPart` (thinking is `reasoning`, attachments are files).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPartKind {
    Text,
    Reasoning,
    Tool,
    File,
}

/// File chip data (`FilePart`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FileInfo<'a> {
    pub filename: Option<&'a str>,
    pub mime: Option<&'a str>,
    pub url: Option<&'a str>,
    pub size: Option<u64>,
}

/// One projected part. `id` is the part id, or `None` for a synthesized
/// message-level part (its key is `${messageId}:thinking|text`).
#[derive(Debug, Clone, Copy)]
pub struct EntryPart<'a> {
    pub id: Option<&'a str>,
    pub slot: PartSlot,
    pub kind: EntryPartKind,
    pub text: &'a str,
    pub tool: Option<&'a ToolCall>,
    pub file: Option<FileInfo<'a>>,
}

impl<'a> EntryPart<'a> {
    pub fn text(id: &'a str, index: u32, text: &'a str) -> Self {
        Self::with_kind(id, index, EntryPartKind::Text, text)
    }

    pub fn reasoning(id: &'a str, index: u32, text: &'a str) -> Self {
        Self::with_kind(id, index, EntryPartKind::Reasoning, text)
    }

    pub fn tool(id: &'a str, index: u32, tool: &'a ToolCall) -> Self {
        Self {
            tool: Some(tool),
            ..Self::with_kind(id, index, EntryPartKind::Tool, "")
        }
    }

    pub fn file(id: &'a str, index: u32, file: FileInfo<'a>) -> Self {
        Self {
            file: Some(file),
            ..Self::with_kind(id, index, EntryPartKind::File, "")
        }
    }

    fn with_kind(id: &'a str, index: u32, kind: EntryPartKind, text: &'a str) -> Self {
        Self {
            id: Some(id),
            slot: PartSlot::Index(index),
            kind,
            text,
            tool: None,
            file: None,
        }
    }

    /// The part id the React UI keys on.
    pub fn key(&self, message_id: &str) -> String {
        match (self.id, self.slot) {
            (Some(id), _) => id.to_owned(),
            (None, PartSlot::Thinking) => format!("{message_id}:thinking"),
            (None, _) => format!("{message_id}:text"),
        }
    }

    /// `getPartText`: text when it has non-whitespace content.
    pub fn meaningful_text(&self) -> Option<&'a str> {
        (!self.text.trim().is_empty()).then_some(self.text)
    }
}

/// Where an entry's parts come from.
#[derive(Debug, Clone, Copy)]
pub enum PartsSource<'a> {
    None,
    Message(&'a Message),
    List(&'a [EntryPart<'a>]),
}

/// One display row candidate (`ChatMessageEntry`).
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    pub id: Cow<'a, str>,
    /// Stable view key (an optimistic send keeps its client id).
    pub row_key: Cow<'a, str>,
    pub role: EntryRole,
    pub source: EntrySource<'a>,
    /// Index into `Transcript::messages()`, for dirty tracking.
    pub message_index: Option<usize>,
    /// Canonical parent id (`resolveParentId`).
    pub parent_id: Option<&'a str>,
    pub created_at: Option<Ms>,
    pub completed_at: Option<Ms>,
    pub finish: Option<Finish>,
    pub error: Option<EntryError<'a>>,
    /// `info.summary === true`: an OpenCode compaction summary. Pi never
    /// sets it; kept so the activity rules port unchanged.
    pub compaction_summary: bool,
    pub parts: PartsSource<'a>,
}

impl<'a> Entry<'a> {
    /// A bare entry (tests and synthetic rows).
    pub fn bare(id: &'a str, role: EntryRole, created_at: Option<Ms>) -> Self {
        Self {
            id: Cow::Borrowed(id),
            row_key: Cow::Borrowed(id),
            role,
            source: EntrySource::Synthetic,
            message_index: None,
            parent_id: None,
            created_at,
            completed_at: None,
            finish: None,
            error: None,
            compaction_summary: false,
            parts: PartsSource::None,
        }
    }

    /// `piMessageToRecord`.
    pub fn from_message(message: &'a Message, index: usize, t: &'a Transcript) -> Self {
        let role = match message.role {
            Role::User => EntryRole::User,
            Role::Assistant => EntryRole::Assistant,
            Role::Extension => EntryRole::Extension,
        };
        let parent_id = message
            .parent_id
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            .map(|p| t.canonical_id(p).unwrap_or(p));
        let completed_at = if message.streaming {
            None
        } else {
            match message.duration_ms {
                Some(d) if d > 0.0 => Some(message.created_at + d),
                _ => Some(message.created_at),
            }
        };
        let finish = (role == EntryRole::Assistant && !message.streaming).then(|| {
            if message.error.is_some() {
                Finish::Error
            } else {
                Finish::Stop
            }
        });
        Self {
            id: Cow::Borrowed(&message.id),
            row_key: Cow::Borrowed(&message.row_key),
            role,
            source: EntrySource::Message(message),
            message_index: Some(index),
            parent_id,
            created_at: Some(message.created_at),
            completed_at,
            finish,
            error: message.error.as_ref().map(|e| EntryError::Assistant {
                code: &e.code,
                message: e.message.as_deref(),
            }),
            compaction_summary: false,
            parts: PartsSource::Message(message),
        }
    }

    pub fn message(&self) -> Option<&'a Message> {
        match self.source {
            EntrySource::Message(m) => Some(m),
            _ => None,
        }
    }

    pub fn is_notice(&self) -> bool {
        matches!(self.source, EntrySource::Notice(_))
    }

    /// Parts in display order (`piMessageToRecord` + `mapPart`).
    pub fn parts(&self) -> PartIter<'a> {
        PartIter::new(self.parts)
    }

    /// `isAssistantMessageCompleted`.
    pub fn is_completed(&self) -> bool {
        self.finish.is_some() || self.completed_at.is_some_and(|c| c > 0.0)
    }

    /// `isHiddenUserMessage`: a user message with no displayable part.
    pub fn is_hidden_user(&self) -> bool {
        self.role == EntryRole::User && self.parts().next().is_none()
    }
}

/// Iterator over an entry's parts.
#[derive(Debug, Clone)]
pub struct PartIter<'a> {
    source: PartsSource<'a>,
    stage: u8,
    index: usize,
    synth_thinking: bool,
    synth_text: bool,
}

impl<'a> PartIter<'a> {
    fn new(source: PartsSource<'a>) -> Self {
        let (synth_thinking, synth_text) = match source {
            PartsSource::Message(m) => {
                let has_thinking = m
                    .parts
                    .iter()
                    .any(|p| matches!(p.body, PartBody::Thinking(_)));
                let has_text = m.parts.iter().any(|p| matches!(p.body, PartBody::Text(_)));
                (
                    !has_thinking && !m.thinking.is_empty(),
                    !has_text && !m.text.is_empty(),
                )
            }
            _ => (false, false),
        };
        Self {
            source,
            stage: 0,
            index: 0,
            synth_thinking,
            synth_text,
        }
    }
}

fn synthetic(slot: PartSlot, kind: EntryPartKind, text: &str) -> EntryPart<'_> {
    EntryPart {
        id: None,
        slot,
        kind,
        text,
        tool: None,
        file: None,
    }
}

/// `mapPart` for one pc-sync part.
fn map_part(part: &pc_sync::Part, index: usize) -> EntryPart<'_> {
    let slot = PartSlot::Index(index as u32);
    let base = |kind, text| EntryPart {
        id: Some(part.id.as_str()),
        slot,
        kind,
        text,
        tool: None,
        file: None,
    };
    match &part.body {
        PartBody::Text(text) => base(EntryPartKind::Text, text.as_str()),
        PartBody::Thinking(text) => base(EntryPartKind::Reasoning, text.as_str()),
        PartBody::Tool(tool) => EntryPart {
            tool: Some(tool),
            ..base(EntryPartKind::Tool, "")
        },
        PartBody::Attachment(a) => EntryPart {
            file: Some(FileInfo {
                filename: Some(&a.name),
                mime: Some(&a.mime),
                url: None,
                size: Some(a.size),
            }),
            ..base(EntryPartKind::File, "")
        },
        PartBody::File(f) => EntryPart {
            file: Some(FileInfo {
                filename: f.filename.as_deref(),
                mime: f.mime.as_deref(),
                url: f.url.as_deref(),
                size: None,
            }),
            ..base(EntryPartKind::File, "")
        },
    }
}

impl<'a> Iterator for PartIter<'a> {
    type Item = EntryPart<'a>;

    fn next(&mut self) -> Option<EntryPart<'a>> {
        loop {
            match (self.source, self.stage) {
                (PartsSource::None, _) => return None,
                (PartsSource::List(list), _) => {
                    let part = list.get(self.index).copied();
                    self.index += 1;
                    return part;
                }
                (PartsSource::Message(m), 0) => {
                    self.stage = 1;
                    if self.synth_thinking {
                        return Some(synthetic(
                            PartSlot::Thinking,
                            EntryPartKind::Reasoning,
                            &m.thinking,
                        ));
                    }
                }
                (PartsSource::Message(m), 1) => {
                    if let Some(part) = m.parts.get(self.index) {
                        self.index += 1;
                        return Some(map_part(part, self.index - 1));
                    }
                    self.stage = 2;
                }
                (PartsSource::Message(m), 2) => {
                    self.stage = 3;
                    if self.synth_text {
                        return Some(synthetic(PartSlot::Text, EntryPartKind::Text, &m.text));
                    }
                }
                (PartsSource::Message(_), _) => return None,
            }
        }
    }
}

/// Entries for the transcript's visible messages (`projectSession` minus
/// recovered errors, then `piMessageToRecord`), in display order.
pub fn entries_from_transcript(t: &Transcript) -> Vec<Entry<'_>> {
    let all = t.messages();
    let mut out = Vec::with_capacity(all.len());
    let mut cursor = 0;
    for visible in t.visible_messages() {
        while cursor < all.len() && !std::ptr::eq(&all[cursor], visible) {
            cursor += 1;
        }
        out.push(Entry::from_message(visible, cursor, t));
        cursor += 1;
    }
    out
}

/// Look up a part by reference.
pub fn resolve_part<'a>(t: &'a Transcript, part: &PartRef) -> Option<EntryPart<'a>> {
    let index = t.position(&part.message_id)?;
    let entry = Entry::from_message(&t.messages()[index], index, t);
    entry.parts().find(|p| p.slot == part.slot)
}
