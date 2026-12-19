//! Local client state persistence, the native equivalent of the React
//! app's `localStorage` zustand stores.
//!
//! - [`Store`]: a directory of named JSON documents (`<name>.json`) with
//!   atomic writes and a per-document revision that drops stale writes.
//! - [`Writer`]: one background thread that coalesces saves per document
//!   (latest wins), with `flush` and a per-document [`DocStatus`].
//! - [`default_dir`]: where the app keeps the documents.
//!
//! A malformed document is reported as [`LoadError::Malformed`] and never
//! overwritten implicitly; the caller may keep it aside with
//! [`Store::quarantine`]. See `README.md`.

mod name;
mod store;
mod writer;

pub use name::{MAX_NAME_LEN, validate_name};
pub use store::{LoadError, Store, WriteError, WriteOutcome, default_dir};
pub use writer::{DocStatus, FlushError, Writer};
