//! The queue between the transport threads and the UI thread.
//!
//! Producers (SSE readers, HTTP workers, stream supervisors) [`push`]; the
//! UI thread [`drain`]s within a per-frame budget (`PLAN.md` §4.1).
//!
//! Coalescing on push (§5a rule 8; `stream-cadence.ts`, OpenCode
//! `hub/coalesce.rs`), scanning at most the newest [`MAX_COALESCE_SCAN`]
//! entries from newest to oldest:
//! - A text or thinking delta folds into the newest queued delta with the
//!   same `(server, stream, session, kind, message, part, contentIndex)`.
//!   [`DeltaMerge::Concat`] (default) concatenates, so the folded delta
//!   carries exactly the bytes of the originals.
//!   [`DeltaMerge::TextDeltaRules`] folds with `applyAssistantTextDelta`
//!   like `stream-cadence.ts` (see README: that heuristic drops repeated
//!   characters at chunk boundaries of plain suffix streams).
//!   The first queued entry of the same session decides: if it is not a
//!   matching delta, nothing merges.
//! - A `session.tool.update` replaces the queued update with the same
//!   `(session, message, part, toolCallId)`. Deltas of the same session in
//!   between do not block it; any other same-session event does.
//! - Entries of other sessions are skipped. Replies, link and resync items
//!   are barriers for everything.
//! - A merged entry moves to the tail and takes the newest envelope
//!   (sequence, cursor), so sequences stay in arrival order and the cursor
//!   never runs ahead of an unapplied event.
//!
//! [`push`]: Inbox::push_event
//! [`drain`]: Inbox::drain

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pc_protocol::payloads::DeltaPayload;
use pc_protocol::{DeltaEvent, DeltaKind, Event, EventEnvelope};

use crate::text_delta::apply_text_delta_in_place;

/// OpenCode `MAX_COALESCE_SCAN`.
pub const MAX_COALESCE_SCAN: usize = 64;

/// Identifies one server connection (the app assigns them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerId(pub u32);

/// What the UI shows for a server's event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    /// First connection attempt in progress.
    Connecting,
    Connected,
    /// The stream has been down for over 2 s and is retrying.
    Disconnected,
    /// 401/403: the token is missing or revoked; sign in again.
    AuthRequired,
    /// A permanent refusal (other 4xx); still retried with long backoff.
    Refused {
        status: u16,
    },
    Stopped,
}

/// Why the sync layer must resync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResyncReason {
    /// Wall clock jumped against the monotonic clock: the machine slept.
    /// The queued backlog for the server was discarded.
    Wake,
    /// The server refused the resume cursor (400); reconnecting without it
    /// is up to the cursor source.
    CursorRejected,
    /// A frame could not be decoded; it was skipped.
    Malformed,
}

/// One drained item.
// Events are the common case; boxing them would add an allocation per event
// to save queue slack on the rare small variants.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Item<R = ()> {
    Event {
        server: ServerId,
        event: EventEnvelope,
    },
    /// A stream (re)opened. `reconnect` is false for the first open.
    Opened { server: ServerId, reconnect: bool },
    Link {
        server: ServerId,
        status: LinkStatus,
    },
    Resync {
        server: ServerId,
        reason: ResyncReason,
    },
    /// An HTTP result or other app-defined message.
    Reply(R),
}

/// Result of one [`Inbox::drain`].
#[derive(Debug)]
pub struct Drained<R> {
    pub items: Vec<Item<R>>,
    /// Items still queued: request another frame.
    pub remaining: usize,
}

/// How adjacent deltas fold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeltaMerge {
    /// Append (OpenCode `push_str`). Byte-exact for suffix streams.
    #[default]
    Concat,
    /// `applyAssistantTextDelta(previous, next)` (React `stream-cadence.ts`).
    TextDeltaRules,
}

/// Called when the inbox goes from empty to non-empty.
pub type Waker = Box<dyn Fn() + Send + Sync>;

struct DeltaSlot {
    server: ServerId,
    kind: DeltaKind,
    /// The newest envelope, with an empty delta; `text` holds the merge.
    envelope: EventEnvelope,
    text: String,
}

enum Slot<R> {
    Delta(DeltaSlot),
    Item(Item<R>),
}

struct Entry<R> {
    slot: Slot<R>,
    /// Oldest enqueue time of everything folded in (latency metrics).
    enqueued: Instant,
}

/// The coalescing queue. Share it as `Arc<Inbox<R>>`.
pub struct Inbox<R = ()> {
    queue: Mutex<VecDeque<Entry<R>>>,
    waker: Mutex<Option<Waker>>,
    merge: DeltaMerge,
}

impl<R> Default for Inbox<R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R> std::fmt::Debug for Inbox<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inbox").field("len", &self.len()).finish()
    }
}

fn same_session(a: &EventEnvelope, b: &EventEnvelope) -> bool {
    a.session_id == b.session_id && a.stream == b.stream
}

fn delta_payload(event: &Event) -> Option<(DeltaKind, &DeltaPayload)> {
    match event {
        Event::AssistantMessageDelta(p) => Some((DeltaKind::Text, p)),
        Event::AssistantThinkingDelta(p) => Some((DeltaKind::Thinking, p)),
        _ => None,
    }
}

fn same_tool(a: &Event, b: &Event) -> bool {
    match (a, b) {
        (Event::ToolUpdate(a), Event::ToolUpdate(b)) => {
            a.tool_call_id == b.tool_call_id
                && a.part_id == b.part_id
                && a.message_id == b.message_id
        }
        _ => false,
    }
}

impl<R> Inbox<R> {
    pub fn new() -> Self {
        Self::with_merge(DeltaMerge::default())
    }

    pub fn with_merge(merge: DeltaMerge) -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            waker: Mutex::new(None),
            merge,
        }
    }

    /// Install the waker (normally: ask the UI for a frame).
    pub fn set_waker(&self, waker: Waker) {
        *lock(&self.waker) = Some(waker);
    }

    pub fn len(&self) -> usize {
        lock(&self.queue).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Push a borrowed delta from the SSE fast path.
    pub fn push_delta(&self, server: ServerId, delta: &DeltaEvent<'_>) {
        let mut envelope = delta.to_envelope_without_text();
        let text = delta.delta.as_ref().to_owned();
        if let Event::AssistantMessageDelta(p) | Event::AssistantThinkingDelta(p) =
            &mut envelope.event
        {
            p.delta = std::sync::Arc::from("");
        }
        self.push_delta_slot(DeltaSlot {
            server,
            kind: delta.kind,
            envelope,
            text,
        });
    }

    /// Push any event (deltas take the coalescing path too).
    pub fn push_event(&self, server: ServerId, mut event: EventEnvelope) {
        if let Some((kind, payload)) = delta_payload(&event.event) {
            let text = payload.delta.as_ref().to_owned();
            if let Event::AssistantMessageDelta(p) | Event::AssistantThinkingDelta(p) =
                &mut event.event
            {
                p.delta = std::sync::Arc::from("");
            }
            return self.push_delta_slot(DeltaSlot {
                server,
                kind,
                envelope: event,
                text,
            });
        }
        let now = Instant::now();
        let mut queue = lock(&self.queue);
        let was_empty = queue.is_empty();
        if matches!(event.event, Event::ToolUpdate(_))
            && let Some(index) = find_tool_update(&queue, server, &event)
        {
            let old = queue.remove(index).expect("index in range");
            queue.push_back(Entry {
                slot: Slot::Item(Item::Event { server, event }),
                enqueued: old.enqueued,
            });
            return;
        }
        queue.push_back(Entry {
            slot: Slot::Item(Item::Event { server, event }),
            enqueued: now,
        });
        drop(queue);
        if was_empty {
            self.wake();
        }
    }

    /// Push a non-event item. These are barriers.
    pub fn push_item(&self, item: Item<R>) {
        let mut queue = lock(&self.queue);
        let was_empty = queue.is_empty();
        queue.push_back(Entry {
            slot: Slot::Item(item),
            enqueued: Instant::now(),
        });
        drop(queue);
        if was_empty {
            self.wake();
        }
    }

    pub fn push_reply(&self, reply: R) {
        self.push_item(Item::Reply(reply));
    }

    /// Drop every queued event of `server` (wake from sleep: the backlog is
    /// stale). Link, resync and reply items stay.
    pub fn discard_events(&self, server: ServerId) -> usize {
        let mut queue = lock(&self.queue);
        let before = queue.len();
        queue.retain(|entry| match &entry.slot {
            Slot::Delta(d) => d.server != server,
            Slot::Item(Item::Event { server: s, .. }) => *s != server,
            Slot::Item(_) => true,
        });
        before - queue.len()
    }

    /// Pop up to `max_items` in order, stopping once `budget` has elapsed
    /// (always at least one item). For a budget that covers applying the
    /// items, use [`Inbox::drain_with`].
    pub fn drain(&self, max_items: usize, budget: Duration) -> Drained<R> {
        let mut items = Vec::new();
        let remaining = self.drain_with(max_items, budget, |item| items.push(item));
        Drained { items, remaining }
    }

    /// Pop and hand items to `apply` one at a time until `max_items` were
    /// applied or `budget` elapsed (at least one item when non-empty).
    /// Returns how many items remain.
    pub fn drain_with(
        &self,
        max_items: usize,
        budget: Duration,
        mut apply: impl FnMut(Item<R>),
    ) -> usize {
        let start = Instant::now();
        let mut applied = 0;
        loop {
            let entry = {
                let mut queue = lock(&self.queue);
                if applied > 0 && (applied >= max_items || start.elapsed() >= budget) {
                    return queue.len();
                }
                match queue.pop_front() {
                    Some(entry) => entry,
                    None => return 0,
                }
            };
            apply(entry.into_item());
            applied += 1;
        }
    }

    fn push_delta_slot(&self, slot: DeltaSlot) {
        let mut queue = lock(&self.queue);
        let was_empty = queue.is_empty();
        if let Some(index) = find_delta(&queue, &slot) {
            let mut old = queue.remove(index).expect("index in range");
            if let Slot::Delta(existing) = &mut old.slot {
                match self.merge {
                    DeltaMerge::Concat => existing.text.push_str(&slot.text),
                    DeltaMerge::TextDeltaRules => {
                        apply_text_delta_in_place(&mut existing.text, &slot.text)
                    }
                }
                existing.envelope = slot.envelope;
            }
            queue.push_back(old);
            return;
        }
        queue.push_back(Entry {
            slot: Slot::Delta(slot),
            enqueued: Instant::now(),
        });
        drop(queue);
        if was_empty {
            self.wake();
        }
    }

    fn wake(&self) {
        if let Some(waker) = lock(&self.waker).as_ref() {
            waker();
        }
    }
}

impl<R> Entry<R> {
    fn into_item(self) -> Item<R> {
        match self.slot {
            Slot::Item(item) => item,
            Slot::Delta(slot) => {
                let DeltaSlot {
                    server,
                    mut envelope,
                    text,
                    ..
                } = slot;
                if let Event::AssistantMessageDelta(p) | Event::AssistantThinkingDelta(p) =
                    &mut envelope.event
                {
                    p.delta = std::sync::Arc::from(text);
                }
                Item::Event {
                    server,
                    event: envelope,
                }
            }
        }
    }
}

/// Index of the queued delta `slot` folds into, if any.
fn find_delta<R>(queue: &VecDeque<Entry<R>>, slot: &DeltaSlot) -> Option<usize> {
    let key = delta_payload(&slot.envelope.event)?.1;
    for (index, entry) in queue.iter().enumerate().rev().take(MAX_COALESCE_SCAN) {
        match &entry.slot {
            Slot::Delta(d) => {
                if d.server != slot.server || !same_session(&d.envelope, &slot.envelope) {
                    continue;
                }
                let other = delta_payload(&d.envelope.event)?.1;
                let matches = d.kind == slot.kind
                    && other.message_id == key.message_id
                    && other.part_id == key.part_id
                    && other.content_index == key.content_index
                    && d.envelope.draft == slot.envelope.draft;
                return matches.then_some(index);
            }
            Slot::Item(Item::Event { server, event }) => {
                if *server == slot.server && same_session(event, &slot.envelope) {
                    return None;
                }
            }
            Slot::Item(_) => return None,
        }
    }
    None
}

/// Index of the queued tool update `event` replaces, if any.
fn find_tool_update<R>(
    queue: &VecDeque<Entry<R>>,
    server: ServerId,
    event: &EventEnvelope,
) -> Option<usize> {
    for (index, entry) in queue.iter().enumerate().rev().take(MAX_COALESCE_SCAN) {
        match &entry.slot {
            Slot::Delta(_) => continue,
            Slot::Item(Item::Event {
                server: s,
                event: queued,
            }) => {
                if *s != server || !same_session(queued, event) {
                    continue;
                }
                if same_tool(&queued.event, &event.event) && queued.draft == event.draft {
                    return Some(index);
                }
                if !matches!(queued.event, Event::ToolUpdate(_)) {
                    return None;
                }
            }
            Slot::Item(_) => return None,
        }
    }
    None
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Owned conversion helpers for the borrowed fast path.
trait DeltaEnvelope {
    fn to_envelope_without_text(&self) -> EventEnvelope;
}

impl DeltaEnvelope for DeltaEvent<'_> {
    fn to_envelope_without_text(&self) -> EventEnvelope {
        // `to_envelope` copies the text into an `Arc<str>`; avoid that copy by
        // converting a text-less clone.
        let mut copy = self.clone();
        copy.delta = std::borrow::Cow::Borrowed("");
        copy.to_envelope()
    }
}
