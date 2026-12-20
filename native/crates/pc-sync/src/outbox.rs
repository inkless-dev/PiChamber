//! Optimistic sends and their reconciliation (§5.5; the send half of
//! `PiSessionStore.prompt` and the receipt rules in `lib/pi/DOCUMENTATION.md`).
//!
//! TypeScript does not insert the user message before the server echoes it
//! (it marks `awaitingPromptEcho`). The native client does, in the same frame
//! as the keypress, so it has to reconcile the row with the echo itself:
//!
//! - The server echoes a plain prompt as `assistant.message.start` with
//!   `role: user` and its own synthetic id (`user-<sessionId>-<seq>`), not the
//!   client `messageId`. The echo is matched to the oldest unechoed send in
//!   that session with the same text (exact, then whitespace-trimmed); the
//!   optimistic row is re-keyed to the echo id and keeps its `row_key`.
//! - A hydration that lands before the echo keeps unechoed rows on top of the
//!   fetched transcript, unless the fetched transcript already holds a user
//!   message with that text created no earlier than the send minus
//!   [`ECHO_CLOCK_SKEW_MS`] that no other send claimed.
//! - A definite rejection removes the row; an unconfirmed send keeps it,
//!   marked, until a receipt or a hydration settles it. Nothing is resent.

use pc_protocol::payloads::MessageStartPayload;
use pc_protocol::rest::{PromptInput, PromptResult, SendReceiptInput, SendReceiptResult};
use pc_protocol::{ErrorCode, SendKind};

use crate::changes::{Changes, SessionChange};
use crate::model::{Delivery, Lifecycle, Message, Ms, Role};
use crate::store::{Hydration, Store};

/// Tolerated client/server clock skew when matching a send to a hydrated
/// user message.
pub const ECHO_CLOCK_SKEW_MS: Ms = 60_000.0;

/// Where a send stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendState {
    /// The POST is in flight.
    Pending,
    /// The server accepted it (reply or receipt).
    Accepted,
    /// A definite rejection; the row was removed. Kept so the composer can
    /// offer the text back.
    Failed {
        code: Option<String>,
        message: String,
    },
    /// The outcome is unknown (lost reply, timeout, epoch change). Check
    /// with a send receipt; never resend.
    Unconfirmed { reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutboxEntry {
    pub operation_id: String,
    pub client_message_id: String,
    pub session_id: String,
    pub kind: SendKind,
    pub text: String,
    pub sent_at: Ms,
    pub stream_epoch: Option<String>,
    pub state: SendState,
    /// Server id of the echoed user message, once seen.
    pub echoed_as: Option<String>,
    /// This send turned an idle session busy. Only such a send may turn the
    /// session to `error` when it is rejected; a steer or follow-up rejected
    /// while another turn runs leaves that turn alone.
    pub raised_busy: bool,
}

impl OutboxEntry {
    fn awaiting_echo(&self) -> bool {
        self.echoed_as.is_none() && !matches!(self.state, SendState::Failed { .. })
    }

    /// The daemon may not have taken the send yet.
    pub fn is_in_flight(&self) -> bool {
        self.echoed_as.is_none() && matches!(self.state, SendState::Pending | SendState::Accepted)
    }
}

/// What a send asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct SendRequest {
    pub session_id: String,
    pub text: String,
    pub kind: SendKind,
    /// Stable intent id (UUID); also the receipt key.
    pub operation_id: String,
}

/// Why a send cannot start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendRefused {
    /// Hydrate first: a send never installs an empty transcript.
    NotResident,
    /// No established epoch to bind the send to.
    NoEpoch,
    Deleted,
    DuplicateOperation,
}

/// How the POST ended.
#[derive(Debug, Clone, PartialEq)]
pub enum SendOutcome {
    Accepted(PromptResult),
    /// Definite 4xx preflight rejection: the send never ran.
    Rejected {
        code: Option<ErrorCode>,
        message: String,
    },
    /// Transport failure, 5xx, timeout, `STALE_STREAM_EPOCH`, ...
    Unconfirmed {
        reason: String,
    },
}

fn same_text(a: &str, b: &str) -> bool {
    a == b || a.trim() == b.trim()
}

impl Store {
    pub fn outbox(&self) -> &[OutboxEntry] {
        &self.outbox
    }

    pub(crate) fn local_send_pending(&self, session_id: &str) -> bool {
        self.outbox
            .iter()
            .any(|e| e.session_id == session_id && e.is_in_flight())
    }

    /// Insert the optimistic user row and return the body to POST. The
    /// client message id is `msg_<operationId>`.
    pub fn begin_send(
        &mut self,
        request: SendRequest,
    ) -> Result<(PromptInput, Changes), SendRefused> {
        let id = request.session_id.as_str();
        if self.tombstones.contains(id) {
            return Err(SendRefused::Deleted);
        }
        if self
            .outbox
            .iter()
            .any(|e| e.operation_id == request.operation_id)
        {
            return Err(SendRefused::DuplicateOperation);
        }
        let epoch = match self.project_sessions.get(id) {
            Some(stream) => self.project_epochs.get(stream).cloned(),
            None => self.epoch.as_str().map(str::to_owned),
        };
        let Some(epoch) = epoch else {
            return Err(SendRefused::NoEpoch);
        };
        if self.hydration(id) != Hydration::Resident || !self.transcripts.contains_key(id) {
            return Err(SendRefused::NotResident);
        }
        let now = self.now();
        let raised_busy = !self.transcripts[id].lifecycle.is_active();
        let client_message_id = format!("msg_{}", request.operation_id);
        let entry = OutboxEntry {
            operation_id: request.operation_id.clone(),
            client_message_id: client_message_id.clone(),
            session_id: request.session_id.clone(),
            kind: request.kind.clone(),
            text: request.text.clone(),
            sent_at: now,
            stream_epoch: Some(epoch.clone()),
            state: SendState::Pending,
            echoed_as: None,
            raised_busy,
        };
        let input = PromptInput {
            session_id: request.session_id.clone(),
            text: request.text.clone(),
            stream_epoch: epoch,
            message_id: Some(client_message_id),
            operation_id: Some(request.operation_id.clone()),
            ..PromptInput::default()
        };
        self.unarchive_for_send(id, &request.operation_id);
        let t = self.transcripts.get_mut(id).expect("checked resident");
        // Steer and follow-up are not conversation rows until the server
        // echoes them: they show as queued chips (`Store::queued_chips`).
        if shows_optimistic(&entry) {
            insert_optimistic(t, &entry);
        }
        if raised_busy {
            t.lifecycle = Lifecycle::BUSY;
            t.mark_meta();
        }
        self.outbox.push(entry);
        let mut changes = Changes::default();
        self.collect(id, &mut changes);
        let directory = self.transcripts[id].directory.clone();
        let lifecycle = self.transcripts[id].lifecycle.clone();
        let entry = self.catalog.upsert_stub(id, &directory);
        entry.lifecycle = lifecycle;
        entry.updated_at = entry.updated_at.max(now);
        changes.catalog_changed = true;
        self.touch(id);
        Ok((input, changes))
    }

    /// Record how the POST ended.
    pub fn on_send_result(&mut self, operation_id: &str, outcome: SendOutcome) -> Changes {
        let mut changes = Changes::default();
        let Some(index) = self
            .outbox
            .iter()
            .position(|e| e.operation_id == operation_id)
        else {
            return changes;
        };
        let session_id = self.outbox[index].session_id.clone();
        let rejected = matches!(outcome, SendOutcome::Rejected { .. });
        let unconfirmed = matches!(outcome, SendOutcome::Unconfirmed { .. });
        let operation_id = operation_id.to_owned();
        match outcome {
            SendOutcome::Accepted(_) => self.outbox[index].state = SendState::Accepted,
            SendOutcome::Unconfirmed { reason } => {
                self.outbox[index].state = SendState::Unconfirmed { reason };
            }
            SendOutcome::Rejected { code, message } => {
                let entry = &mut self.outbox[index];
                entry.state = SendState::Failed {
                    code: code.map(|c| c.as_str().to_owned()),
                    message,
                };
                let client_id = entry.client_message_id.clone();
                let raised_busy = entry.raised_busy;
                if let Some(t) = self.transcripts.get_mut(&session_id) {
                    remove_optimistic(t, &client_id);
                    // No echo will arrive: a busy state that only this send
                    // raised becomes an error, as in TypeScript.
                    if raised_busy
                        && matches!(t.lifecycle, Lifecycle::Busy { .. })
                        && t.streaming.is_empty()
                    {
                        t.lifecycle = Lifecycle::Error;
                        t.mark_meta();
                    }
                    let lifecycle = t.lifecycle.clone();
                    let directory = t.directory.clone();
                    changes.catalog_changed |=
                        self.catalog
                            .mirror_lifecycle(&session_id, &directory, &lifecycle);
                }
            }
        }
        self.prune_outbox();
        self.collect(&session_id, &mut changes);
        self.finish_send_unarchive(&operation_id, rejected, unconfirmed, &mut changes);
        changes
    }

    /// The receipt lookup for an unconfirmed send.
    pub fn receipt_request(&self, operation_id: &str) -> Option<(String, SendReceiptInput)> {
        let entry = self
            .outbox
            .iter()
            .find(|e| e.operation_id == operation_id)?;
        Some((
            entry.session_id.clone(),
            SendReceiptInput {
                kind: entry.kind.clone(),
                operation_id: entry.operation_id.clone(),
                stream_epoch: entry.stream_epoch.clone(),
            },
        ))
    }

    /// Only `accepted` resolves a receipt; anything else keeps the send
    /// unconfirmed (no replay).
    pub fn on_send_receipt(&mut self, operation_id: &str, receipt: &SendReceiptResult) -> Changes {
        if let SendReceiptResult::Accepted { receipt } = receipt {
            return self.on_send_result(operation_id, SendOutcome::Accepted(receipt.clone()));
        }
        Changes::default()
    }

    /// Drop a failed or unconfirmed send (the user restored or dismissed it).
    /// Returns its text.
    pub fn dismiss_send(&mut self, operation_id: &str) -> Option<String> {
        let index = self
            .outbox
            .iter()
            .position(|e| e.operation_id == operation_id)?;
        let entry = self.outbox.remove(index);
        if let Some(t) = self.transcripts.get_mut(&entry.session_id) {
            remove_optimistic(t, &entry.client_message_id);
            let _ = t.take_pending();
        }
        Some(entry.text)
    }

    /// Accepted sends leave once echoed; an accepted command (no row of its own, maybe
    /// no echo ever) leaves at once, so it never holds the session busy.
    fn prune_outbox(&mut self) {
        self.outbox.retain(|e| {
            !(e.state == SendState::Accepted && (e.echoed_as.is_some() || is_command(e)))
        });
    }

    pub(crate) fn collect(&mut self, id: &str, changes: &mut Changes) {
        let Some(t) = self.transcripts.get_mut(id) else {
            return;
        };
        if let Some(pending) = t.take_pending() {
            changes.merge(Changes {
                sessions: vec![SessionChange {
                    session_id: id.to_owned(),
                    dirty_from: pending.dirty_from,
                    text_only: !pending.structural,
                    version: t.version(),
                    summary_version: t.summary_version(),
                }],
                ..Changes::default()
            });
        }
    }

    /// Match a user echo to the oldest unechoed send with the same text and
    /// re-key its optimistic row to the server id.
    pub(crate) fn reconcile_echo(&mut self, session_id: &str, start: &MessageStartPayload) {
        let Some(t) = self.transcripts.get_mut(session_id) else {
            return;
        };
        if t.position(&start.message_id).is_some() {
            return;
        }
        let text = start.text.as_deref().unwrap_or("");
        let candidates = || {
            self.outbox
                .iter()
                .filter(|e| e.session_id == session_id && e.awaiting_echo())
        };
        let index = candidates()
            .position(|e| e.text == text)
            .or_else(|| candidates().position(|e| same_text(&e.text, text)))
            .and_then(|nth| {
                let id = candidates().nth(nth)?.operation_id.clone();
                self.outbox.iter().position(|e| e.operation_id == id)
            });
        let Some(index) = index else { return };
        let entry = &mut self.outbox[index];
        entry.echoed_as = Some(start.message_id.clone());
        if entry.state == SendState::Pending || matches!(entry.state, SendState::Unconfirmed { .. })
        {
            entry.state = SendState::Accepted;
        }
        if let Some(position) = t.position(&entry.client_message_id) {
            let message = &mut t.messages[position];
            message.id.clone_from(&start.message_id);
            message.created_at = start.started_at;
            message.delivery = Delivery::Confirmed;
            message.text = text.to_owned();
            t.rebuild_index();
            t.alias(&entry.client_message_id, &start.message_id);
            t.mark_structure(position);
            t.resort();
        }
        self.prune_outbox();
    }

    /// Re-apply unechoed sends after a hydration replaced the transcript.
    pub(crate) fn overlay_outbox(&mut self, session_id: &str) {
        let Some(t) = self.transcripts.get_mut(session_id) else {
            return;
        };
        let mut claimed: Vec<String> = self
            .outbox
            .iter()
            .filter_map(|e| e.echoed_as.clone())
            .collect();
        for entry in self
            .outbox
            .iter_mut()
            .filter(|e| e.session_id == session_id && e.awaiting_echo())
        {
            let fetched = t.messages.iter().find(|m| {
                m.role == Role::User
                    && m.delivery == Delivery::Confirmed
                    && same_text(&m.text, &entry.text)
                    && m.created_at >= entry.sent_at - ECHO_CLOCK_SKEW_MS
                    && !claimed.contains(&m.id)
            });
            if let Some(message) = fetched {
                entry.echoed_as = Some(message.id.clone());
                claimed.push(message.id.clone());
                if entry.state == SendState::Pending
                    || matches!(entry.state, SendState::Unconfirmed { .. })
                {
                    entry.state = SendState::Accepted;
                }
                // A row kept from before the fetch is now a duplicate.
                remove_optimistic(t, &entry.client_message_id);
                continue;
            }
            if shows_optimistic(entry) && t.position(&entry.client_message_id).is_none() {
                insert_optimistic(t, entry);
            }
        }
        self.prune_outbox();
    }
}

/// Whether a send gets a row before the server echoes it. A leading `/` is a command
/// Pi handles itself: an extension command makes no message, a prompt template or skill
/// echoes its expanded text. Either way the typed text would never be matched, so, as
/// in TypeScript (which inserts nothing before the echo), the row waits for the echo.
fn shows_optimistic(entry: &OutboxEntry) -> bool {
    entry.kind == SendKind::Prompt && !is_command(entry)
}

/// A prompt that starts with `/`.
fn is_command(entry: &OutboxEntry) -> bool {
    entry.kind == SendKind::Prompt && entry.text.trim_start().starts_with('/')
}

fn insert_optimistic(t: &mut crate::transcript::Transcript, entry: &OutboxEntry) {
    // Never land above the newest row because of local clock skew.
    let last = t
        .messages
        .last()
        .map_or(entry.sent_at, |m| m.created_at.max(entry.sent_at));
    let mut message = Message::new(entry.client_message_id.clone(), Role::User, last);
    message.text.clone_from(&entry.text);
    message.delivery = Delivery::Optimistic;
    message.parent_id = None;
    t.insert_message(message);
}

fn remove_optimistic(t: &mut crate::transcript::Transcript, client_id: &str) {
    if let Some(position) = t
        .messages
        .iter()
        .position(|m| m.row_key == client_id && m.delivery == Delivery::Optimistic)
    {
        t.messages.remove(position);
        t.rebuild_index();
        t.mark_structure(position);
    }
}
