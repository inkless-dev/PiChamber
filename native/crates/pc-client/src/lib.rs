//! PiChamber server transport: HTTP, the SSE event stream, the coalescing
//! inbox, the reconnect state machine, attach/auth and local-server
//! supervision. No UI framework dependency; results reach the UI only
//! through [`Inbox`] (see `README.md`).
//!
//! - [`HttpClient`]: blocking REST client with typed route helpers
//!   (`api.rs`), sends with receipt recovery (`send.rs`) and auth
//!   (`auth.rs`). Run calls on [`Workers`].
//! - [`EventStream`]: `/api/pi/events` reader + supervisor, driving the
//!   pure [`conn::ConnMachine`].
//! - [`Inbox`]: the queue the UI drains per frame, with delta coalescing.
//! - [`local`]: spawn and supervise `pichamber serve`.
//! - [`Secret`], [`TokenStore`]: redacted secrets and token storage.
//! - [`AssetCache`]: project icons and provider logos (`assets.rs`).

pub mod api;
pub mod api_composer;
mod api_sessions;
pub mod assets;
pub mod auth;
pub mod conn;
pub mod error;
pub mod framer;
pub mod hosts;
pub mod http;
pub mod inbox;
pub mod local;
pub mod public_fetch;
pub mod secret;
pub mod send;
pub mod stream;
pub mod text_delta;
pub mod workers;

#[cfg(test)]
mod conn_tests;
#[cfg(test)]
mod inbox_tests;

pub use assets::{Asset, AssetCache, AssetKind, LogoSource, Peek};
pub use auth::{DeviceInfo, ServerProbe, UrlToken};
pub use conn::{Clock, ConnMachine, Effect, Failure, Input, State, Timings};
pub use error::{ClientError, SendError};
pub use framer::{SseFrame, SseFramer};
pub use http::{BytesResponse, CallOptions, HttpClient, Method};
pub use inbox::{DeltaMerge, Drained, Inbox, Item, LinkStatus, ResyncReason, ServerId, Waker};
pub use local::{LocalEvent, LocalServer, LocalServerConfig, LocalSupervisor};
pub use secret::{MemoryTokenStore, Secret, TokenStore};
pub use stream::{CursorSource, EventStream, ResumePoint, StreamConfig};
pub use workers::Workers;

#[cfg(feature = "keyring")]
pub use secret::KeyringTokenStore;

/// Per-frame drain budget for a visible timeline (OpenCode `stream_slice`).
pub const DRAIN_VISIBLE: (usize, std::time::Duration) = (16, std::time::Duration::from_micros(800));
/// Per-frame drain budget when the timeline is offscreen or hidden.
pub const DRAIN_OFFSCREEN: (usize, std::time::Duration) =
    (256, std::time::Duration::from_millis(4));
