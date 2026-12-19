//! What a message row's body draws: `ChatMessage.tsx` part selection
//! (`filterVisibleParts`, `filterAssistantFinalParts`,
//! `filterRenderableAssistantParts`), the error banner and footer facts
//! (`useAssistantMessageLifecycle.ts`, `AssistantMessageBody.tsx`).

use std::collections::HashSet;

use pc_protocol::model::ModelRef;
use pc_sync::Ms;

use crate::entry::{Entry, EntryPart, EntryPartKind, PartRef};
use crate::messages::{
    ErrorBanner, assistant_error, is_renderable, is_retry_entry, user_display_text,
};

/// A file chip under a message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileChip {
    pub filename: Option<String>,
    pub mime: Option<String>,
    pub url: Option<String>,
    pub size: Option<u64>,
}

/// How a body part draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyKind {
    /// Markdown text. `muted`: a mid-turn response that Show all agent
    /// responses also shows in the body.
    Text {
        muted: bool,
    },
    /// A user message's text that reads as a command echo (`/shell`).
    Command(String),
    File(FileChip),
}

/// One part of a message body; resolve its text with [`crate::resolve_part`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyPart {
    pub key: String,
    pub part: PartRef,
    pub kind: BodyKind,
}

fn file_chip(part: &EntryPart<'_>) -> FileChip {
    let file = part.file.unwrap_or_default();
    FileChip {
        filename: file.filename.map(str::to_owned),
        mime: file.mime.map(str::to_owned),
        url: file.url.map(str::to_owned),
        size: file.size,
    }
}

fn body_part(entry: &Entry<'_>, part: &EntryPart<'_>, kind: BodyKind) -> BodyPart {
    BodyPart {
        key: part.key(&entry.id),
        part: PartRef {
            message_id: entry.id.to_string(),
            slot: part.slot,
        },
        kind,
    }
}

/// User bubble and attachments (`normalizeUserDisplayParts` +
/// `filterVisibleParts`). Empty for a hidden user message.
pub fn user_body(entry: &Entry<'_>) -> Vec<BodyPart> {
    entry
        .parts()
        .filter(|p| matches!(p.kind, EntryPartKind::Text | EntryPartKind::File))
        .map(|p| {
            let kind = match p.kind {
                EntryPartKind::File => BodyKind::File(file_chip(&p)),
                _ => {
                    let shown = user_display_text(p.text);
                    if shown == p.text {
                        BodyKind::Text { muted: false }
                    } else {
                        BodyKind::Command(shown.to_owned())
                    }
                }
            };
            body_part(entry, &p, kind)
        })
        .collect()
}

/// Footer facts of the last assistant in a settled turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterFacts {
    pub model: Option<ModelRef>,
    /// Thinking level, hidden for `default`/`none`.
    pub variant: Option<String>,
}

/// One assistant message's body, computed when its turn hydrates.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantBody {
    /// Final response parts (rail parts removed, empty text dropped).
    pub parts: Vec<BodyPart>,
    pub error: Option<ErrorBanner>,
    /// `SessionRetry` notice: the message stays working.
    pub retrying: bool,
    /// `hasTextContent`: copyable text or an error.
    pub has_text: bool,
    pub created_at: Option<Ms>,
    pub completed_at: Option<Ms>,
    pub footer: FooterFacts,
}

impl AssistantBody {
    /// `hasFinalResponseContent`: the row renders at all.
    pub fn has_content(&self) -> bool {
        self.error
            .as_ref()
            .is_some_and(|e| !e.text.trim().is_empty())
            || !self.parts.is_empty()
    }

    /// `footerTimestamp` source: completed, else created.
    pub fn timestamp(&self) -> Option<Ms> {
        self.completed_at
            .filter(|&c| c > 0.0)
            .or(self.created_at.filter(|&c| c > 0.0))
    }
}

/// Body of an assistant message. `rail_ids` are the turn's activity part ids
/// minus the revealed ones; `revealed` mark muted body text.
pub fn assistant_body(
    entry: &Entry<'_>,
    rail_ids: &HashSet<&str>,
    revealed: &HashSet<String>,
) -> AssistantBody {
    let error = entry.error.as_ref().and_then(assistant_error);
    let parts: Vec<BodyPart> = entry
        .parts()
        .filter(|p| match p.kind {
            EntryPartKind::Tool | EntryPartKind::Reasoning => false,
            EntryPartKind::Text => !rail_ids.contains(p.key(&entry.id).as_str()),
            EntryPartKind::File => true,
        })
        .filter(is_renderable)
        .map(|p| {
            let kind = match p.kind {
                EntryPartKind::File => BodyKind::File(file_chip(&p)),
                _ => BodyKind::Text {
                    muted: revealed.contains(&p.key(&entry.id)),
                },
            };
            body_part(entry, &p, kind)
        })
        .collect();
    let has_text = error.is_some()
        || parts
            .iter()
            .any(|p| matches!(p.kind, BodyKind::Text { .. }));
    let message = entry.message();
    let variant = message
        .and_then(|m| m.thinking_level.as_ref())
        .map(|l| l.as_str().to_owned())
        .filter(|v| !matches!(v.to_lowercase().as_str(), "default" | "none"));
    AssistantBody {
        retrying: is_retry_entry(entry),
        error,
        has_text,
        parts,
        created_at: entry.created_at,
        completed_at: entry.completed_at,
        footer: FooterFacts {
            model: message.and_then(|m| m.model.clone()),
            variant,
        },
    }
}
