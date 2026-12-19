//! Settings data layer (N2.11, data half), with no UI framework dependency:
//!
//! - [`fields`]: the server's key allowlist and React's per-field
//!   normalisation (`sanitizeWebSettings`), string enums and fonts.
//! - [`model`]: [`SettingsDoc`] (every key kept, so a newer server's settings
//!   survive), [`Patch`], and the typed sections [`Appearance`],
//!   [`UiDefaults`], [`Behaviour`], [`Notifications`], [`Shortcuts`],
//!   [`GitSettings`] and [`ProjectsSettings`].
//! - [`shortcuts`]: the binding table, combo format, conflicts and the
//!   capture/save flow of the shortcut editor.
//! - [`defaults`]: the Pi settings snapshot and PiChamber defaults sidecar.
//! - [`providers`]: provider config, login wire types, the OAuth/API-key
//!   [`LoginFlow`] state machine and the Add model form rules.
//! - [`sandbox`]: sandbox wire types and the project sandbox draft rules.
//! - [`SettingsApi`]: blocking typed routes on `pc_client::HttpClient`.
//! - [`SettingsModel`]: the loaded document with optimistic edits, debounced
//!   serialised writes, rollback and reconciliation.
//!
//! See `README.md` for the endpoint table and React parity notes.

pub mod api;
pub mod defaults;
pub mod fields;
pub mod model;
pub mod providers;
pub mod sandbox;
pub mod shortcuts;
pub mod store;

#[cfg(test)]
mod model_tests;

pub use api::{CustomThemes, SettingsApi};
pub use defaults::{
    DefaultsError, DefaultsSaved, DefaultsUpdate, PiChamberDefaults, PiSettingsSnapshot,
    PiSettingsUpdate, PiSettingsUpdated,
};
pub use fields::{
    ChangesViewMode, DiffLayout, FollowUpBehavior, MobileKeyboardMode, NotificationMode,
    RetentionAction, SidebarViewMode, StreamTransport, TimeFormat, Wallpaper, WeekStart,
    is_known_field,
};
pub use model::{
    Appearance, Behaviour, CommandTrigger, GitSettings, Notifications, Patch, PatchError, Project,
    ProjectMeta, ProjectsSettings, Section, SectionSet, SettingsDoc, Shortcuts, UiDefaults,
};
pub use providers::{LoginEffect, LoginFlow, LoginInput, LoginState};
pub use shortcuts::{KeyEvent, Platform, ShortcutEditor};
pub use store::{
    FlushRequest, LoadKind, LoadResult, LoadTicket, Owner, SaveState, SettingsModel, WriteResult,
};
