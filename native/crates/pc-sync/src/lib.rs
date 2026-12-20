//! Client-side session sync for the native PiChamber client: a pure,
//! UI-framework-free port of `packages/ui/src/lib/pi/event-reducer.ts`,
//! `text-delta.ts`, and the sync rules of `apps/pi-session-store.ts` and
//! `sync/*`. See `README.md` for what each module mirrors and its invariants.
//!
//! The caller owns I/O and timing: it feeds decoded stream items
//! ([`Store::apply`]), REST results ([`Store::apply_detail`],
//! [`Store::apply_older_page`], [`Store::apply_list`], send results), and
//! schedules the work the returned [`Changes`] ask for (re-hydration,
//! re-lists, deferred eviction).

pub mod activity_timing;
pub mod catalog;
pub mod changes;
mod events;
pub mod hydrate;
pub mod lifecycle;
pub mod model;
pub mod ordered;
pub mod outbox;
pub mod panels;
mod reducer;
pub mod routing;
pub mod session_ops;
pub mod store;
pub mod text_delta;
mod tools;
pub mod transcript;

pub use activity_timing::format_session_activity_duration;
pub use catalog::{Catalog, CatalogEntry, ListStatus, PendingInput};
pub use changes::{Changes, Outcome, SessionChange};
pub use lifecycle::{LoadError, Rejected};
pub use model::{
    AppendEpoch, Delivery, ExtensionInfo, FileRef, Lifecycle, Message, MessageError, Ms, Part,
    PartBody, PartKind, Role, StreamText, TextChange, ToolCall,
};
pub use ordered::OrderedMap;
pub use outbox::{OutboxEntry, SendOutcome, SendRefused, SendRequest, SendState};
pub use panels::{is_admissible as is_admissible_panel, panels_from_snapshot, reduce_panel_event};
pub use reducer::{USER_RECONCILE_WINDOW_MS, is_synthetic_user_id};
pub use routing::{
    FollowUpBehavior, SendRoute, can_abort, queued_drain_kind, route_submit, send_now_kind,
};
pub use session_ops::{
    ArchiveTicket, DeleteTicket, QueuedChips, QueuedItem, RenameTicket, SessionOpRefused,
};
pub use store::{
    EVICTION_SOFT_CAP, Hydration, MAX_RECOVERY_IN_FLIGHT, MAX_TOMBSTONES, ReconnectCursor, Store,
    StreamEpoch,
};
pub use text_delta::{Merge, apply_assistant_text_delta, merge_delta};
pub use transcript::{ExtensionState, Notice, OlderPages, ReadOnly, Transcript};
