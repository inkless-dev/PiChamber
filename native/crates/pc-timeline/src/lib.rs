//! Transcript view model for the native PiChamber chat: a pure port of the
//! React transcript projection (`packages/ui/src/components/chat/lib/turns`,
//! `TurnItem`/`TurnBlock` decisions, tool row text). The GPUI views only draw
//! the [`Row`]s this crate produces. No UI framework, no clock, no I/O.
//!
//! ```text
//! Transcript ──entries + overlays──▶ Vec<Entry>  (borrowed, per update)
//!            ──project_turns──────▶ TurnProjection (Arc turns, reused)
//!            ──project────────────▶ Timeline (session state + layout)
//! Timeline + ViewStates ──rows────▶ Vec<Row>    (keyed, flat)
//! ```
//!
//! See `README.md` for the TypeScript map, invariants and tests.

pub mod activity;
pub mod bash;
pub mod body;
pub mod disclosure;
pub mod entry;
pub mod messages;
pub mod notices;
pub mod overlay;
pub mod rows;
pub mod time_format;
pub mod timeline;
pub mod tool_format;
pub mod tools;
pub mod turns;
pub mod working;

pub use activity::{ActivityKind, ActivityRecord, ActivitySummary};
pub use bash::{BashRow, BashSource, BashStatus};
pub use body::{AssistantBody, BodyKind, BodyPart, FileChip, FooterFacts};
pub use disclosure::{ExpandedTools, RailFacts, TurnDisclosure};
pub use entry::{
    Entry, EntryPart, EntryRole, PartRef, PartSlot, entries_from_transcript, resolve_part,
};
pub use messages::{BannerTone, ErrorBanner};
pub use rows::{HeaderStatus, Liveness, RailItem, RailToggle, Row, RowKind, ViewStates};
pub use timeline::{
    AgentResponses, Dirty, ProjectOptions, Timeline, TimelineCache, TurnLive, Ungrouped, project,
};
pub use tools::{ToolDescription, ToolStatus, ToolView};
pub use turns::{StreamPhase, TurnOrigin, TurnRecord};
pub use working::{Connection, SessionWorking, Transport};

/// Output of a shell row (live execution or recorded entry).
pub fn bash_output<'a>(t: &'a pc_sync::Transcript, row: &BashRow) -> &'a str {
    match &row.source {
        BashSource::Live(id) => t
            .extensions()
            .bash
            .iter()
            .find(|e| e.id == *id)
            .and_then(|e| e.output.as_deref())
            .unwrap_or(""),
        BashSource::Recorded(id) => t
            .message(id)
            .and_then(|m| m.extension.as_ref())
            .and_then(|x| x.details.as_ref())
            .and_then(|d| d.get("output"))
            .and_then(|o| o.as_str())
            .unwrap_or(""),
    }
}
