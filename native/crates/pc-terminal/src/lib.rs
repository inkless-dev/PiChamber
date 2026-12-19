//! Terminal core for the native client, with no UI: the `/api/terminal/ws`
//! v3 protocol and socket, the terminal HTTP routes, and a VT model that
//! produces grid snapshots for the view to paint.
//!
//! - [`protocol`]: typed codec for every v3 message ([`encode`]/[`decode`]).
//! - [`TerminalConnection`]: one socket per server, many attached terminals,
//!   keepalive, reconnect + snapshot replay; events land in a
//!   [`TerminalInbox`] the UI drains per frame.
//! - [`TerminalApi`]: create/resize/appearance/restart/close/force-kill and
//!   the shell list, on `pc_client::HttpClient`.
//! - [`Terminal`]: `alacritty_terminal` grid + parser → [`GridSnapshot`] with
//!   resolved colours ([`TerminalPalette`]) and line [`Damage`].
//!
//! Typical wiring (see `README.md`):
//!
//! ```text
//! http.create_terminal(&opts)               // worker thread
//! conn.attach(id)                           // -> Snapshot, Output..., Exit
//! inbox.drain_with(..) {                    // UI frame
//!   Snapshot(s)   => term.replace_with_history(&s.history)
//!   Restarted{h}  => term.replace_with_history(&h)
//!   Output{data}  => { term.feed(data.as_bytes());
//!                      for r in term.take_replies() { conn.write(id, &r) } }
//! }
//! let snap = term.snapshot();               // paint lines where snap.damage says
//! ```

pub mod api;
pub mod connection;
pub mod inbox;
pub mod model;
pub mod protocol;

pub use alacritty_terminal;
pub use api::{
    CreateTerminalOptions, ForceKillOptions, ShellOption, TERMINAL_SHELLS, TerminalApi,
    TerminalAppearance, TerminalSessionInfo, ThemeMode,
};
pub use connection::{ConnectionConfig, TerminalConnection, WsAuth, backoff};
pub use inbox::{TerminalEvent, TerminalInbox, Waker};
pub use model::{
    CellFlags, CellSide, CursorShape, Damage, GridSnapshot, Rgba, SelectionKind, SnapshotCell,
    SnapshotCursor, SnapshotLine, Terminal, TerminalModes, TerminalPalette,
};
pub use protocol::{
    DecodeError, ErrorMessage, Message, Snapshot, TerminalStatus, decode, encode, encode_write,
};
