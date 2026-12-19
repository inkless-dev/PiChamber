//! Render-time overlays from `MessageList.tsx`: retry and compaction notices
//! on the latest turn (`applyRetryOverlay.ts`, `applyCompactionOverlay.ts`),
//! live extension notices placed by daemon clock
//! (`applyExtensionNoticeOverlay.ts`) and pending user shell commands after
//! the transcript (`applyBashExecutionOverlay.ts`).

use std::borrow::Cow;

use pc_protocol::model::{BashExecution, CompactionInfo};
use pc_sync::{Ms, Notice};

use crate::entry::{Entry, EntryError, EntryRole, EntrySource, Finish};

/// `DEFAULT_RETRY_MESSAGE` (`chatContainerNavigation.ts`).
pub const DEFAULT_RETRY_MESSAGE: &str = "Quota limit reached. Retrying automatically.";
/// `EXTENSION_NOTICE_CUSTOM_TYPE`.
pub const NOTICE_CUSTOM_TYPE: &str = "pichamber.notice";

fn last_user_index(entries: &[Entry<'_>]) -> Option<usize> {
    entries.iter().rposition(|e| e.role == EntryRole::User)
}

fn synthetic_assistant<'a>(
    id: String,
    parent: &Entry<'a>,
    at: Ms,
    error: EntryError<'a>,
) -> Entry<'a> {
    let parent_id = match &parent.id {
        Cow::Borrowed(id) => Some(*id),
        // Synthetic parents never happen: only messages are users.
        Cow::Owned(_) => None,
    };
    Entry {
        id: Cow::Owned(id.clone()),
        row_key: Cow::Owned(id),
        role: EntryRole::Assistant,
        source: EntrySource::Synthetic,
        message_index: None,
        parent_id,
        created_at: Some(at),
        completed_at: Some(at),
        finish: Some(Finish::Stop),
        error: Some(error),
        compaction_summary: false,
        parts: crate::entry::PartsSource::None,
    }
}

/// `applyRetryOverlay`: the latest turn's last assistant shows the retry
/// notice; with no assistant yet a synthetic one carries it.
pub fn apply_retry<'a>(
    entries: &mut Vec<Entry<'a>>,
    session_id: &str,
    message: Cow<'a, str>,
    at: Ms,
) {
    let Some(user) = last_user_index(entries) else {
        return;
    };
    let error = EntryError::Retry { message };
    if let Some(target) = (user + 1..entries.len())
        .rev()
        .find(|&i| entries[i].role == EntryRole::Assistant)
    {
        entries[target].error = Some(error);
        return;
    }
    let synthetic = synthetic_assistant(
        format!("synthetic_retry_notice_{session_id}"),
        &entries[user],
        at,
        error,
    );
    entries.insert(user + 1, synthetic);
}

/// `applyCompactionOverlay`.
pub fn apply_compaction<'a>(
    entries: &mut Vec<Entry<'a>>,
    session_id: &str,
    compaction: &'a CompactionInfo,
) {
    let event_time = compaction.completed_at.or(compaction.started_at);
    let after_event =
        |e: &Entry<'_>| matches!((event_time, e.created_at), (Some(t), Some(c)) if c > t);
    let Some(user) = (0..entries.len())
        .rev()
        .filter(|&i| !after_event(&entries[i]))
        .find(|&i| entries[i].role == EntryRole::User)
    else {
        return;
    };
    let mut target = None;
    for (index, entry) in entries.iter().enumerate().skip(user + 1) {
        if after_event(entry) {
            break;
        }
        if entry.role == EntryRole::Assistant {
            target = Some(index);
        }
    }
    let error = EntryError::Compaction(compaction);
    if let Some(target) = target {
        entries[target].error = Some(error);
        return;
    }
    let synthetic = synthetic_assistant(
        format!("synthetic_compaction_notice_{session_id}"),
        &entries[user],
        event_time.unwrap_or(0.0),
        error,
    );
    entries.insert(user + 1, synthetic);
}

fn notice_entry(notice: &Notice) -> Entry<'_> {
    let id = format!("notice:{}", notice.id);
    Entry {
        id: Cow::Owned(id.clone()),
        row_key: Cow::Owned(id),
        role: EntryRole::Extension,
        source: EntrySource::Notice(notice),
        message_index: None,
        parent_id: None,
        created_at: Some(notice.created_at),
        completed_at: Some(notice.created_at),
        finish: None,
        error: None,
        compaction_summary: false,
        parts: crate::entry::PartsSource::None,
    }
}

/// `applyExtensionNoticeOverlay`: each notice goes before the first message
/// created after it (stable by arrival for equal times); newer ones append.
pub fn apply_notices<'a>(
    entries: Vec<Entry<'a>>,
    notices: impl IntoIterator<Item = &'a Notice>,
) -> Vec<Entry<'a>> {
    let mut ordered: Vec<&Notice> = notices.into_iter().collect();
    if ordered.is_empty() {
        return entries;
    }
    ordered.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
    let mut merged = Vec::with_capacity(entries.len() + ordered.len());
    let mut next = 0;
    for entry in entries {
        while next < ordered.len()
            && entry
                .created_at
                .is_none_or(|created| ordered[next].created_at <= created)
        {
            merged.push(notice_entry(ordered[next]));
            next += 1;
        }
        merged.push(entry);
    }
    merged.extend(ordered[next..].iter().map(|n| notice_entry(n)));
    merged
}

/// `applyBashExecutionOverlay`: pending shell commands after the transcript.
pub fn apply_bash<'a>(entries: &mut Vec<Entry<'a>>, executions: &'a [BashExecution]) {
    entries.extend(executions.iter().map(|execution| {
        let id = format!("bash:{}", execution.id);
        Entry {
            id: Cow::Owned(id.clone()),
            row_key: Cow::Owned(id),
            role: EntryRole::Extension,
            source: EntrySource::Bash(execution),
            message_index: None,
            parent_id: None,
            created_at: Some(execution.started_at),
            completed_at: execution.completed_at,
            finish: None,
            error: None,
            compaction_summary: false,
            parts: crate::entry::PartsSource::None,
        }
    }));
}
