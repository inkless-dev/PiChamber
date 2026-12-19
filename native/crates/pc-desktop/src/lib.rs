//! Platform-independent desktop integration rules for the native client
//! (N2.12, logic half). No UI and no OS calls: the shell feeds these
//! functions state and acts on what they return.
//!
//! - [`notify`]: which session transitions raise OS notifications and toasts.
//! - [`tags`]: bounded registry of live notification handles by tag.
//! - [`badge`]: taskbar/dock badge count and tray state.
//! - [`deeplink`]: `pichamber://` parsing.
//! - [`window_state`]: window bounds persistence and display clamping.
//! - [`instance`]: single-instance argv forwarding.
//!
//! See `README.md` for the Electron/React source of each module.

pub mod badge;
pub mod deeplink;
pub mod instance;
pub mod notify;
pub mod tags;
mod url;
pub mod window_state;
