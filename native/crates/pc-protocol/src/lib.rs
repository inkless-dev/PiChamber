//! Wire types for the PiChamber server API and event stream (mirrors
//! `packages/ui/src/lib/pi/protocol.ts` and `types.ts`).
//!
//! - [`events`]: the SSE envelope and the typed [`Event`] enum.
//! - [`fast`]: borrowed decoding of the hot delta events.
//! - [`payloads`]: one payload struct per event name.
//! - [`model`]: sessions, messages, parts, usage, snapshots.
//! - [`extension`]: extension controls, panels, dialogs and surfaces.
//! - [`rest`]: `/api/pi/*` request and response bodies.
//! - [`server`]: `/auth/*`, `/health`, `/api/version`, ui-settings.
//! - [`error`]: `PiError` and the error response envelope.
//!
//! Forward compatibility: unknown fields are ignored, unknown string values
//! decode to `Other(..)`, unknown tagged variants to `Unknown`, and unknown
//! event names to [`Event::Unknown`]. See `README.md`.

pub mod composer;
pub mod enums;
pub mod error;
pub mod events;
pub mod extension;
pub mod fast;
pub mod model;
pub mod payloads;
pub mod plugins;
pub mod rest;
pub mod server;

pub use enums::*;
pub use error::{ErrorDetail, ErrorResponse, PiError};
pub use events::{EVENT_NAMES, Event, EventEnvelope, PayloadSource};
pub use fast::{DeltaEvent, DeltaKind, StreamItem, parse_delta, parse_line};
pub use model::*;

/// `PI_PUBLIC_PROTOCOL_VERSION`.
pub const PROTOCOL_VERSION: u32 = 1;

/// `PI_STREAM_EPOCH_CAPABILITY`: runtimes whose events carry `streamEpoch`.
/// Clients must require it before resuming from a cursor.
pub const STREAM_EPOCH_CAPABILITY: &str = "events.streamEpoch";

/// `PI_BASH_CUSTOM_TYPE`.
pub const BASH_CUSTOM_TYPE: &str = "pichamber.bash";

/// `PI_BASH_OUTPUT_MAX_CHARS`.
pub const BASH_OUTPUT_MAX_CHARS: usize = 64 * 1024;
