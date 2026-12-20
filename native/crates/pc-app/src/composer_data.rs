//! UI-free data logic for the composer's `/` commands, `@` file mentions and
//! attachments, ported from `packages/ui/src/components/chat/composer/`.
//!
//! - [`trigger`]: which picker a caret asks for, and the text edit an
//!   accepted item makes (`language/triggers.ts`, `fileMentionAutocompleteState.ts`,
//!   `state/useComposerAutocompleteHandlers.ts`).
//! - [`commands`]: the slash catalog, its merge, filter and order
//!   (`lib/pi/commandCatalog.ts`, `commandAutocompleteItems.ts`).
//! - [`mentions`]: `@` search requests and the row list
//!   (`FileMentionAutocomplete.tsx`).
//! - [`attachments`]: pending attachments and their upload lifecycle
//!   (`sync/input-store.ts`, `sync/attachment-files.ts`).
//! - [`paste`]: pasted-image names, citations and URL links
//!   (`attachmentCitations.ts`, `composer/text.ts`).
//!
//! Offsets are UTF-8 byte offsets; React uses UTF-16 code units. Every
//! delimiter these rules look at is ASCII or whole-char whitespace, so the
//! results agree.
//!
//! The popups and chips are not built yet, so nothing here is called from the
//! UI.
#![allow(dead_code, unused_imports)]

pub mod attachments;
pub mod commands;
pub mod mentions;
pub mod paste;
pub mod trigger;

pub use attachments::{
    AddOutcome, AttachmentData, AttachmentList, NewAttachment, PendingAttachment, SendBlocked,
    UploadJob, UploadState, classify_mime, oversized_paste_attachment, upload_error_message,
};
pub use commands::{
    CatalogCommand, CatalogSource, CommandCategory, CommandItem, build_command_list,
    catalog_from_server, filter_and_sort_commands, fuzzy_match, system_commands,
};
pub use mentions::{
    MentionRows, compose_mention_rows, mention_path, mention_searches, normalize_file_query,
    recent_files, step_selection,
};
pub use trigger::{
    Edit, InputMode, InputSource, Trigger, TriggerContext, TriggerKind, accept_command,
    accept_mention, accept_prefix_token, resolve_trigger,
};
