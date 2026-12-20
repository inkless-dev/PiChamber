//! Git panel data layer (N2.7), with no UI framework dependency:
//!
//! - [`model`]: serde types for every `/api/git/*` request and response
//!   the React Git UI uses, matching the server's JSON.
//! - [`GitApi`] and [`GitHistoryApi`]: blocking typed routes on
//!   [`pc_client::HttpClient`].
//! - [`GitStatusModel`]: groups, counts, labels, selection, queued
//!   stage/unstage and enabled actions for the panel.
//! - [`status`], [`branches`], [`tree`], [`queue`]: the pure rules the
//!   model uses, ported from the React panel with its unit tests.
//!
//! See `README.md` for the endpoint table and React parity notes.

pub mod api;
mod api_history;
mod api_status;
pub mod branches;
pub mod collate;
pub mod graph;
pub mod model;
mod model_history;
pub mod ops;
pub mod panel;
pub mod queue;
pub mod status;
pub mod strings;
pub mod tree;
pub mod view;

pub use api::{DiffQuery, GitApi, GitHistoryApi, RangeDiffQuery};
pub use model::*;
pub use panel::{
    ChangeCounts, ChangeGroup, ChangeScope, CommitAction, GitActions, GroupId, OperationAction,
    OperationBanner, Selection, StatusTicket, SyncAction, SyncView, scope_button_text,
};
pub use queue::{IndexMutation, IndexMutationQueue};
pub use status::{ChangeDescriptor, ChangeTone, IndexDirection, describe_change};
pub use view::GitStatusModel;
