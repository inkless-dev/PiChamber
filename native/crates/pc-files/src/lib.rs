//! Files panel and editor data layer (N2.9, data half), with no UI
//! framework dependency:
//!
//! - [`model`]: serde types for every `/api/fs/*` request and response the
//!   React Files panel and editor use, matching the server's JSON.
//! - [`FilesApi`]: blocking typed routes on [`pc_client::HttpClient`].
//! - [`tree`]: the lazy directory tree: sorting, hidden rules, load
//!   tickets, failure-is-not-empty directory state, flattened rows,
//!   keyboard navigation and reveal planning.
//! - [`tabs`]: open files, selection and expansion per root, close
//!   behaviour and the unsaved-changes guard.
//! - [`editor`]: the open document: load, draft, dirty state, guarded save,
//!   conflicts, external-change reconciliation.
//! - [`classify`]: how a path and its text open (text, Markdown/JSON/HTML
//!   preview, image, PDF, binary), language ids, line endings.
//! - [`search`], [`goto`], [`status`], [`path`]: file search policy,
//!   go-to-line, Git marks for tree rows, and the path rules.
//!
//! See `README.md` for the endpoint table and React parity notes.

pub mod api;
pub mod classify;
mod collate;
pub mod editor;
pub mod goto;
pub mod model;
pub mod path;
pub mod search;
pub mod status;
pub mod tabs;
pub mod tree;

pub use api::{FilesApi, ReadError, WriteError};
pub use classify::{
    LineEnding, LoadPlan, MAX_VIEW_CHARS, PathKind, TextLoad, TextPreview, language_from_path,
};
pub use editor::{
    Conflict, ConflictDetails, ConflictReload, DocState, Editor, LoadEffect, LoadToken, SaveEffect,
    SaveRequest, SaveStart, Scope, StatReconciler,
};
pub use goto::{LineTarget, NavContext, NavStep, PendingNavigation};
pub use model::*;
pub use search::{SearchModel, SearchTicket};
pub use status::{FileMark, FileTreeStatusIndex, FolderBadge, GitChange};
pub use tabs::{CloseOutcome, DirtyGuard, FilesTabs, NavIntent, RootTabs};
pub use tree::{
    Chrome, DirState, FileNode, FilesMode, FilesTree, FinishOutcome, LoadFailure, LoadStart,
    LoadTicket, NavAction, NavKey, NodeKind, TreeRow, TreeScope,
};
