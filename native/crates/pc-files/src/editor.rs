//! The open document: load, draft, dirty state, guarded save, conflict
//! handling and external-change reconciliation, as one UI-free model.
//!
//! Ported from `FilesView.tsx` (`loadSelectedFile`, `handleFileSaved`,
//! `handleSaveConflict`, `guardedExpectedRevision`, conflict reload,
//! overwrite and close), `useFileEditorSave.ts`, `fileEditorAutosave.ts`,
//! `fileRevisionCache.ts` and `useFileStatReconciliation.ts`, with the unit
//! tests of `fileRevisionCache.test.ts`, `useFileEditorSave.test.tsx` and
//! `useFileStatReconciliation.test.ts` that apply without React.
//!
//! Invariants (the sync-state rules the React code enforces):
//! - Every load and save carries a [`Scope`] (runtime, root, path,
//!   generation). A completion whose scope is no longer current is dropped
//!   and never touches the draft, revision or conflict state.
//! - A conflict never clears the dirty draft; only the explicit Reload
//!   action discards it.
//! - A stale or unknown base revision never degrades to an unguarded
//!   write: a known base that lost its authority sends
//!   [`STALE_REVISION_SENTINEL`], forcing a typed conflict.
//! - A failed load is an error state, not an empty document.

use crate::api::{ReadError, WriteError};
use crate::classify::{
    LineEnding, LoadPlan, TextLoad, display_content, finish_text_load, plan_load,
    serialize_editor_content,
};
use crate::model::{
    FileRead, FsErrorKind, FsStat, FsWriteResponse, Revision, RevisionConflict,
    STALE_REVISION_SENTINEL, StatSnapshot, WriteOptions,
};
use crate::path::{display_path, is_path_within_root, normalize_path};

/// Seconds-scale constants of the React editor.
pub mod timing {
    use std::time::Duration;
    /// Quiet time before an autosave.
    pub const AUTO_SAVE_DELAY: Duration = Duration::from_millis(1500);
    /// How long "Saved" shows.
    pub const SAVED_STATUS_DURATION: Duration = Duration::from_millis(2000);
    /// Stat poll for external changes, while visible and the document is
    /// loaded.
    pub const STAT_POLL_INTERVAL: Duration = Duration::from_millis(2000);
}

// ------------------------------------------------------------------ scope

/// `FileRevisionScope`: the authority a load or save runs under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub runtime_key: String,
    pub root: String,
    pub path: String,
    pub generation: u64,
}

/// `isSaveScopeCurrent`: exact match on all four fields.
pub fn is_scope_current(scope: Option<&Scope>, current: Option<&Scope>) -> bool {
    matches!((scope, current), (Some(a), Some(b)) if a == b)
}

/// A load's handle. Pass it back with the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadToken {
    pub scope: Scope,
}

// ------------------------------------------------------------------ gates

/// `FileEditorAutosaveGate` and `FileEditorSaveDraftGate` inputs.
#[derive(Debug, Clone, Copy)]
pub struct SaveGate<'a> {
    pub selected_path: Option<&'a str>,
    pub loaded_path: Option<&'a str>,
    pub loading: bool,
    pub dirty: bool,
    pub non_editable_binary: bool,
}

/// `shouldAllowFileDraftSave`: a clean draft is a successful no-op;
/// incomplete loads and binary targets are refused.
pub fn should_allow_draft_save(gate: &SaveGate<'_>) -> bool {
    let Some(selected) = gate.selected_path else {
        return false;
    };
    if !gate.dirty {
        return true;
    }
    !(gate.loading || gate.loaded_path != Some(selected) || gate.non_editable_binary)
}

/// `shouldScheduleFileAutosave`.
pub fn should_schedule_autosave(
    auto_save_enabled: bool,
    can_write: bool,
    saving: bool,
    gate: &SaveGate<'_>,
) -> bool {
    if !auto_save_enabled || !gate.dirty || !can_write || saving {
        return false;
    }
    if gate.loading || gate.non_editable_binary {
        return false;
    }
    matches!(gate.selected_path, Some(s) if gate.loaded_path == Some(s))
}

// ------------------------------------------------------ external changes

/// `didFileStatChange`: an opaque revision mismatch is authoritative when
/// both sides carry one; otherwise a changed size, or a changed mtime when
/// both sides report one.
pub fn did_file_stat_change(previous: &StatSnapshot, latest: &StatSnapshot) -> bool {
    if let (Some(a), Some(b)) = (&previous.revision, &latest.revision)
        && a != b
    {
        return true;
    }
    let mtime_changed = matches!(
        (latest.mtime_ms, previous.mtime_ms),
        (Some(l), Some(p)) if l != p
    );
    mtime_changed || latest.size != previous.size
}

/// The stat baseline of the loaded document (`useFileStatReconciliation`).
/// Failed stats are ignored, never read as a missing file; dirty drafts
/// win over external changes until the user resolves them.
#[derive(Debug, Default)]
pub struct StatReconciler {
    last: Option<StatSnapshot>,
}

impl StatReconciler {
    /// `recordStat`: set the baseline (or clear with `None`).
    pub fn record(&mut self, stat: Option<StatSnapshot>) {
        self.last = stat;
    }

    /// The revision to send as `knownRevision` for the next poll, so the
    /// server can skip its read+hash when nothing changed.
    pub fn known_revision(&self, selected_path: &str) -> Option<&str> {
        self.last
            .as_ref()
            .filter(|s| s.path == selected_path)
            .and_then(|s| s.revision.as_deref())
    }

    /// One poll answer. `true` means an external change to reload: the
    /// baseline is advanced and the caller should call
    /// [`Editor::reload`]. A poll that finds no baseline for this path
    /// adopts it.
    pub fn observe(&mut self, selected_path: &str, latest: StatSnapshot, dirty: bool) -> bool {
        match &self.last {
            Some(prior) if prior.path == selected_path => {
                if !did_file_stat_change(prior, &latest) || dirty {
                    return false;
                }
                self.last = Some(latest);
                true
            }
            _ => {
                self.last = Some(latest);
                false
            }
        }
    }
}

/// Whether an open tab should close after a stat (`FilesView` open-paths
/// check): the path is not a file any more, or is gone (404). Other
/// failures keep the tab.
pub fn should_close_after_stat(result: &Result<FsStat, pc_client::ClientError>) -> bool {
    match result {
        Ok(stat) => !stat.is_file,
        Err(error) => FsErrorKind::of(error) == FsErrorKind::NotFound,
    }
}

// ------------------------------------------------------------------ state

/// What the viewer shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocState {
    /// Nothing selected.
    Empty,
    /// Loading (a request is running).
    Loading,
    /// A text document is loaded (editable subject to `can_edit`).
    Text,
    /// Raster image; the view fetches bytes with `fs_raw` under the token.
    Image,
    /// PDF.
    Pdf,
    /// Binary placeholder (`from_content`: found by sniffing the text).
    Binary { from_content: bool },
    /// The read failed or the file is too large: show the message with a
    /// retry. Never an empty document.
    Failed(String),
}

/// The details behind the conflict dialog (`saveConflictDetails`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictDetails {
    pub path: String,
    pub display_path: String,
    pub exists: bool,
    pub current_revision: Option<String>,
    /// The file's current text, when it could be fetched (compare view).
    pub current_content: Option<String>,
}

/// `FileEditorConflict`: the conflict as the save reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: String,
    pub current_revision: Option<String>,
    pub exists: bool,
}

/// What loading a result decided, for the caller to carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadEffect {
    /// Superseded; nothing changed.
    Stale,
    /// Text loaded. Fetch a stat and `record` it on the reconciler.
    Loaded,
    /// Image, PDF or binary placeholder (no read issued).
    Placeholder,
    /// The path is a directory: clear the selection, expand its ancestors
    /// and itself, and load them (`getAncestorPaths` + `loadDirectory`).
    IsDirectory,
    /// The file is gone: close its tab (`removeOpenPathsByPrefix`).
    Missing,
    /// Error state shown.
    Failed,
}

/// A save to run: `fs_write(root, path, content, options)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRequest {
    pub scope: Scope,
    pub path: String,
    /// Draft with the file's line endings restored.
    pub content: String,
    /// The draft the bytes came from; becomes the loaded content on success.
    pub draft: String,
    pub options: WriteOptions,
}

/// `begin_save` outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveStart {
    /// Run this write.
    Write(SaveRequest),
    /// Nothing to save: treated as success (guarded navigation is never
    /// stranded by a clean draft).
    Clean,
    /// A save is already running.
    Busy,
    /// Not allowed (no selection, still loading, binary, wrong document).
    Refused,
}

/// What a finished save decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveEffect {
    /// Written (or identical content). `refresh_git_path` is the
    /// workspace-relative path to refresh in Git status; record a fresh
    /// stat as the new baseline.
    Saved {
        noop: bool,
        refresh_git_path: Option<String>,
    },
    /// The completion's scope is no longer current (the document moved
    /// on); the bytes may be on disk but nothing was applied.
    Dropped,
    /// Conflict: call [`Editor::resolve_conflict_details`] after fetching
    /// the current version, then show the dialog. The draft is untouched.
    Conflict(Conflict),
    /// Failed; show the message (React toasts it). Draft stays dirty. For
    /// timeouts and network errors the outcome is unknown: re-stat.
    Failed(String),
}

// ------------------------------------------------------------------ model

/// See the module docs.
#[derive(Debug)]
pub struct Editor {
    runtime_key: String,
    root: String,
    selected_path: Option<String>,
    generation: u64,
    state: DocState,
    loaded_path: Option<String>,
    /// Complete text, LF line endings (`fileContent`).
    content: String,
    draft: String,
    line_ending: LineEnding,
    revision: Revision,
    revision_scope: Option<Scope>,
    saving: bool,
    conflict: Option<Conflict>,
    conflict_details: Option<ConflictDetails>,
    show_conflict_compare: bool,
    pub stat: StatReconciler,
}

impl Editor {
    pub fn new(runtime_key: impl Into<String>, root: impl Into<String>) -> Self {
        Self {
            runtime_key: runtime_key.into(),
            root: normalize_path(&root.into()),
            selected_path: None,
            generation: 0,
            state: DocState::Empty,
            loaded_path: None,
            content: String::new(),
            draft: String::new(),
            line_ending: LineEnding::Lf,
            revision: Revision::Unknown,
            revision_scope: None,
            saving: false,
            conflict: None,
            conflict_details: None,
            show_conflict_compare: false,
            stat: StatReconciler::default(),
        }
    }

    // ------------------------------------------------------- accessors

    pub fn state(&self) -> &DocState {
        &self.state
    }
    pub fn selected_path(&self) -> Option<&str> {
        self.selected_path.as_deref()
    }
    pub fn loaded_path(&self) -> Option<&str> {
        self.loaded_path.as_deref()
    }
    /// Complete loaded text (LF).
    pub fn content(&self) -> &str {
        &self.content
    }
    /// The editor buffer.
    pub fn draft(&self) -> &str {
        &self.draft
    }
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn is_saving(&self) -> bool {
        self.saving
    }
    pub fn conflict(&self) -> Option<&Conflict> {
        self.conflict.as_ref()
    }
    pub fn conflict_details(&self) -> Option<&ConflictDetails> {
        self.conflict_details.as_ref()
    }
    pub fn show_conflict_compare(&self) -> bool {
        self.show_conflict_compare
    }
    pub fn set_show_conflict_compare(&mut self, show: bool) {
        self.show_conflict_compare = show;
    }
    pub fn is_loading(&self) -> bool {
        self.state == DocState::Loading
    }
    pub fn root(&self) -> &str {
        &self.root
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The draft differs from what was loaded (`draftContent !==
    /// displayedContent`). Truncated large files compare against their
    /// truncated display.
    pub fn is_dirty(&self) -> bool {
        self.draft != display_content(&self.content)
    }

    fn non_editable_binary(&self) -> bool {
        matches!(
            self.state,
            DocState::Binary { .. } | DocState::Image | DocState::Pdf
        )
    }

    fn gate(&self) -> SaveGate<'_> {
        SaveGate {
            selected_path: self.selected_path.as_deref(),
            loaded_path: self.loaded_path.as_deref(),
            loading: self.is_loading(),
            dirty: self.is_dirty(),
            non_editable_binary: self.non_editable_binary(),
        }
    }

    /// Whether an autosave should be scheduled after
    /// [`timing::AUTO_SAVE_DELAY`] of quiet; cancel the timer whenever the
    /// draft, selection or saving state changes.
    pub fn should_schedule_autosave(&self, auto_save_enabled: bool, can_write: bool) -> bool {
        should_schedule_autosave(auto_save_enabled, can_write, self.saving, &self.gate())
    }

    /// The scope of the document as selected now.
    pub fn current_scope(&self) -> Option<Scope> {
        self.selected_path.as_ref().map(|path| Scope {
            runtime_key: self.runtime_key.clone(),
            root: self.root.clone(),
            path: path.clone(),
            generation: self.generation,
        })
    }

    /// Whether a load's or raw fetch's token is still the current one.
    pub fn is_current(&self, token: &LoadToken) -> bool {
        is_scope_current(Some(&token.scope), self.current_scope().as_ref())
            && self.selected_path.as_deref() == Some(token.scope.path.as_str())
    }

    // ------------------------------------------------------- selection

    fn clear_document(&mut self) {
        self.state = DocState::Empty;
        self.loaded_path = None;
        self.content.clear();
        self.draft.clear();
        self.line_ending = LineEnding::Lf;
        self.revision = Revision::Unknown;
        self.revision_scope = None;
        self.saving = false;
        self.conflict = None;
        self.conflict_details = None;
        self.show_conflict_compare = false;
        self.stat.record(None);
    }

    /// Select a path (or `None` to close the document) and start loading
    /// it. Bumps the generation so any running load, save or stat answer
    /// for the previous document is dropped. Run the unsaved-changes guard
    /// ([`crate::tabs::DirtyGuard`]) before calling this.
    pub fn select(&mut self, path: Option<&str>) -> Option<(LoadToken, LoadPlan)> {
        self.generation += 1;
        self.clear_document();
        let Some(path) = path.map(normalize_path).filter(|p| !p.is_empty()) else {
            self.selected_path = None;
            return None;
        };
        self.selected_path = Some(path.clone());
        self.begin_load_inner(path)
    }

    /// Reload the selected document from disk (external change, conflict
    /// Reload, Retry): discards the draft and starts a new load.
    pub fn reload(&mut self) -> Option<(LoadToken, LoadPlan)> {
        let path = self.selected_path.clone()?;
        self.generation += 1;
        self.clear_document();
        self.begin_load_inner(path)
    }

    fn begin_load_inner(&mut self, path: String) -> Option<(LoadToken, LoadPlan)> {
        let token = LoadToken {
            scope: Scope {
                runtime_key: self.runtime_key.clone(),
                root: self.root.clone(),
                path: path.clone(),
                generation: self.generation,
            },
        };
        let plan = plan_load(&path);
        match plan {
            LoadPlan::Image => {
                self.state = DocState::Image;
                self.loaded_path = Some(path);
            }
            LoadPlan::Pdf => {
                self.state = DocState::Pdf;
                self.loaded_path = Some(path);
            }
            LoadPlan::Binary => {
                self.state = DocState::Binary {
                    from_content: false,
                };
                self.loaded_path = Some(path);
            }
            LoadPlan::ReadText => self.state = DocState::Loading,
        }
        Some((token, plan))
    }

    /// A runtime switch: nothing from the old runtime may be reused, even
    /// for an identical path.
    pub fn switch_runtime(&mut self, runtime_key: impl Into<String>, root: impl Into<String>) {
        self.runtime_key = runtime_key.into();
        self.root = normalize_path(&root.into());
        self.generation += 1;
        self.selected_path = None;
        self.clear_document();
    }

    /// Report the `fs_read` answer for `plan == ReadText`.
    pub fn finish_load(
        &mut self,
        token: &LoadToken,
        result: Result<FileRead, ReadError>,
    ) -> LoadEffect {
        if !self.is_current(token) || self.state != DocState::Loading {
            return LoadEffect::Stale;
        }
        let path = token.scope.path.clone();
        match result {
            Ok(read) => match finish_text_load(&read.content) {
                TextLoad::Binary => {
                    self.state = DocState::Binary { from_content: true };
                    self.loaded_path = Some(path);
                    LoadEffect::Placeholder
                }
                TextLoad::Text {
                    content,
                    draft,
                    line_ending,
                } => {
                    self.content = content;
                    self.draft = draft;
                    self.line_ending = line_ending;
                    self.revision = read.revision;
                    self.revision_scope = Some(token.scope.clone());
                    self.loaded_path = Some(path);
                    self.state = DocState::Text;
                    LoadEffect::Loaded
                }
            },
            Err(error) => {
                self.revision = Revision::Unknown;
                self.revision_scope = None;
                self.stat.record(None);
                match error.kind() {
                    FsErrorKind::NotFile => {
                        self.selected_path = None;
                        self.state = DocState::Empty;
                        LoadEffect::IsDirectory
                    }
                    FsErrorKind::NotFound => {
                        self.state = DocState::Empty;
                        LoadEffect::Missing
                    }
                    _ => {
                        self.state = DocState::Failed(error.message());
                        LoadEffect::Failed
                    }
                }
            }
        }
    }

    // ----------------------------------------------------------- editing

    /// New editor buffer content. Ignored while no text document is loaded.
    pub fn set_draft(&mut self, draft: impl Into<String>) {
        if self.state == DocState::Text {
            self.draft = draft.into();
        }
    }

    /// Revert the draft to the loaded content (discard).
    pub fn discard_draft(&mut self) {
        self.draft = display_content(&self.content);
    }

    /// `canEdit`'s content condition for the loaded document.
    pub fn can_edit(&self, writable: bool, outside_workspace: bool) -> bool {
        writable
            && self.state == DocState::Text
            && self.selected_path.as_deref().is_some_and(|p| {
                crate::classify::can_edit(
                    p,
                    false,
                    crate::classify::js_len(&self.content),
                    outside_workspace,
                )
            })
    }

    // -------------------------------------------------------------- save

    /// `guardedExpectedRevision`: the base revision a save may send.
    ///
    /// Unknown stays unknown (legacy write) only when no revision was ever
    /// captured. A known base (string or missing) whose scope no longer
    /// matches sends the stale sentinel so the server answers a conflict
    /// instead of silently overwriting.
    pub fn guarded_expected_revision(&self) -> Revision {
        let (Some(selected), Some(loaded)) = (&self.selected_path, &self.loaded_path) else {
            return Revision::Unknown;
        };
        if selected != loaded {
            return Revision::Unknown;
        }
        let Some(scope) = &self.revision_scope else {
            return Revision::Unknown;
        };
        let current = self.current_scope();
        if should_invalidate_loaded_revision(Some((scope, &self.revision)), current.as_ref()) {
            return if self.revision.is_usable_for_save() {
                Revision::Known(STALE_REVISION_SENTINEL.to_owned())
            } else {
                Revision::Unknown
            };
        }
        self.revision.clone()
    }

    /// `saveDraft`: start a guarded save. `overwrite` is the conflict
    /// dialog's explicit force path.
    pub fn begin_save(&mut self, overwrite: bool) -> SaveStart {
        if self.saving {
            return SaveStart::Busy;
        }
        if !should_allow_draft_save(&self.gate()) {
            return SaveStart::Refused;
        }
        if !self.is_dirty() {
            return SaveStart::Clean;
        }
        let Some(scope) = self.current_scope() else {
            return SaveStart::Refused;
        };
        self.saving = true;
        SaveStart::Write(SaveRequest {
            path: scope.path.clone(),
            content: serialize_editor_content(&self.draft, self.line_ending),
            draft: self.draft.clone(),
            options: WriteOptions::guarded(&self.guarded_expected_revision(), overwrite),
            scope,
        })
    }

    /// Report the `fs_write` answer.
    pub fn finish_save(
        &mut self,
        request: &SaveRequest,
        result: Result<FsWriteResponse, WriteError>,
    ) -> SaveEffect {
        // `finally { setIsSaving(false) }`: the flag clears for any outcome;
        // selection changes already reset it.
        let current = is_scope_current(Some(&request.scope), self.current_scope().as_ref());
        if current {
            self.saving = false;
        }
        match result {
            Ok(response) if !response.success => {
                SaveEffect::Failed("Failed to write file".to_owned())
            }
            Ok(_) if !current => SaveEffect::Dropped,
            Ok(response) => {
                self.conflict = None;
                // `handleFileSaved`: the saved draft becomes the baseline.
                self.content = request.draft.clone();
                if let Some(revision) = response.revision.filter(|r| !r.is_empty()) {
                    self.revision = Revision::Known(revision);
                    self.revision_scope = Some(request.scope.clone());
                }
                let refresh = (!self.root.is_empty()
                    && is_path_within_root(&request.path, &self.root))
                .then(|| display_path(Some(&self.root), &request.path))
                .filter(|p| !p.is_empty());
                SaveEffect::Saved {
                    noop: response.noop,
                    refresh_git_path: refresh,
                }
            }
            Err(WriteError::Conflict(_)) if !current => SaveEffect::Dropped,
            Err(WriteError::Conflict(RevisionConflict {
                path,
                current_revision,
                exists,
            })) => {
                let conflict = Conflict {
                    path,
                    current_revision,
                    exists,
                };
                self.conflict = Some(conflict.clone());
                SaveEffect::Conflict(conflict)
            }
            Err(error @ WriteError::Failed(_)) => SaveEffect::Failed(error.message()),
        }
    }

    // ---------------------------------------------------------- conflict

    /// The generation to hand to [`resolve_conflict_details`]
    /// (`handleSaveConflict` captures it before fetching).
    ///
    /// [`resolve_conflict_details`]: Self::resolve_conflict_details
    pub fn conflict_generation(&self) -> u64 {
        self.generation
    }

    /// Open the conflict dialog with the current version of the file.
    /// `fetched` is the outcome of `fs_read` (only when the file still
    /// exists); a failed fetch still opens the dialog without a compare
    /// view, keeping the server-advertised revision. Dropped (returns
    /// `false`) when the document moved on during the fetch.
    pub fn resolve_conflict_details(
        &mut self,
        captured_generation: u64,
        conflict: &Conflict,
        fetched: Option<Result<FileRead, ReadError>>,
    ) -> bool {
        if self.generation != captured_generation {
            return false;
        }
        let mut current_revision = conflict.current_revision.clone();
        let mut exists = conflict.exists;
        let mut current_content = None;
        match &fetched {
            Some(Ok(read)) if exists => {
                current_content = Some(read.content.clone());
                if let Some(r) = read.revision.as_known() {
                    current_revision = Some(r.to_owned());
                }
            }
            Some(Err(error)) if error.kind() == FsErrorKind::NotFound => {
                exists = false;
                current_revision = None;
            }
            _ => {}
        }
        self.conflict_details = Some(ConflictDetails {
            display_path: display_path(Some(&self.root), &conflict.path),
            path: conflict.path.clone(),
            exists,
            current_revision,
            current_content,
        });
        self.show_conflict_compare = false;
        true
    }

    /// Conflict dialog "Reload": discard the draft and load the current
    /// version. When the file was deleted, close it instead.
    pub fn conflict_reload(&mut self) -> ConflictReload {
        let Some(details) = self.conflict_details.clone() else {
            return ConflictReload::None;
        };
        if !details.exists {
            self.selected_path = None;
            self.generation += 1;
            self.clear_document();
            return ConflictReload::CloseTab(details.path);
        }
        match self.reload() {
            Some(started) => ConflictReload::Load(started),
            None => ConflictReload::None,
        }
    }

    /// Conflict dialog "Overwrite": force the preserved draft through the
    /// guarded save. On success call [`conflict_close`](Self::conflict_close).
    pub fn conflict_overwrite(&mut self) -> SaveStart {
        if self.conflict_details.is_none() {
            return SaveStart::Refused;
        }
        self.begin_save(true)
    }

    /// Dialog closed: the dirty draft stays for a later explicit choice.
    pub fn conflict_close(&mut self) {
        self.conflict_details = None;
        self.show_conflict_compare = false;
    }
}

/// Outcome of [`Editor::conflict_reload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictReload {
    None,
    /// Run this load.
    Load((LoadToken, LoadPlan)),
    /// The file no longer exists: remove this tab.
    CloseTab(String),
}

/// `shouldInvalidateLoadedRevision`: the cached revision is stale when its
/// scope differs from the current one in any field. `cached` is the
/// revision's scope and value; `None` means never captured.
pub fn should_invalidate_loaded_revision(
    cached: Option<(&Scope, &Revision)>,
    current: Option<&Scope>,
) -> bool {
    match (cached, current) {
        (Some((scope, _)), Some(current)) => scope != current,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::MAX_VIEW_CHARS;
    use crate::model::FsWriteResponse;
    use pc_client::ClientError;

    fn scope(path: &str, generation: u64) -> Scope {
        Scope {
            runtime_key: "rt".into(),
            root: "/r".into(),
            path: path.into(),
            generation,
        }
    }

    fn read(content: &str, revision: &str) -> FileRead {
        FileRead {
            content: content.into(),
            revision: Revision::Known(revision.into()),
        }
    }

    /// An editor with `/r/a.txt` loaded as `content` at revision `v1:rev`.
    fn loaded(content: &str) -> Editor {
        let mut editor = Editor::new("rt", "/r");
        let (token, plan) = editor.select(Some("/r/a.txt")).unwrap();
        assert_eq!(plan, LoadPlan::ReadText);
        assert_eq!(
            editor.finish_load(&token, Ok(read(content, "v1:rev"))),
            LoadEffect::Loaded
        );
        editor
    }

    fn write_ok(revision: &str) -> Result<FsWriteResponse, WriteError> {
        Ok(FsWriteResponse {
            success: true,
            path: Some("/r/a.txt".into()),
            revision: Some(revision.into()),
            noop: false,
        })
    }

    fn conflict(rev: Option<&str>, exists: bool) -> WriteError {
        WriteError::Conflict(RevisionConflict {
            path: "/r/a.txt".into(),
            current_revision: rev.map(Into::into),
            exists,
        })
    }

    fn server_error(status: u16, message: &str) -> ReadError {
        ReadError::Failed(ClientError::from_response(
            status,
            &format!(r#"{{"error":"{message}"}}"#),
            None,
        ))
    }

    // ---- fileRevisionCache.test.ts

    #[test]
    fn revision_usability_and_scope_invalidation() {
        assert!(Revision::Known("v1:1:2:ab".into()).is_usable_for_save());
        assert!(Revision::Missing.is_usable_for_save());
        assert!(!Revision::Unknown.is_usable_for_save());

        let cached = scope("/r/a", 3);
        let rev = Revision::Known("v1:1:2".into());
        assert!(!should_invalidate_loaded_revision(
            Some((&cached, &rev)),
            Some(&scope("/r/a", 3))
        ));
        assert!(should_invalidate_loaded_revision(
            Some((&cached, &rev)),
            Some(&scope("/r/b", 3))
        ));
        assert!(should_invalidate_loaded_revision(
            Some((&cached, &rev)),
            Some(&scope("/r/a", 4))
        ));
        let mut other_root = scope("/r/a", 3);
        other_root.root = "/other".into();
        assert!(should_invalidate_loaded_revision(
            Some((&cached, &rev)),
            Some(&other_root)
        ));
        let mut other_runtime = scope("/r/a", 3);
        other_runtime.runtime_key = "rt2".into();
        assert!(should_invalidate_loaded_revision(
            Some((&cached, &rev)),
            Some(&other_runtime)
        ));
        assert!(should_invalidate_loaded_revision(None, Some(&cached)));
    }

    #[test]
    fn save_scope_authority_is_exact() {
        let a = scope("/r/a", 1);
        assert!(is_scope_current(Some(&a), Some(&scope("/r/a", 1))));
        assert!(!is_scope_current(Some(&a), Some(&scope("/r/a", 2))));
        assert!(!is_scope_current(Some(&a), None));
        assert!(!is_scope_current(None, Some(&a)));
    }

    // ---- load

    #[test]
    fn loading_text_sets_draft_revision_and_line_ending() {
        let editor = loaded("one\r\ntwo\r\n");
        assert_eq!(editor.state(), &DocState::Text);
        assert_eq!(editor.content(), "one\ntwo\n");
        assert_eq!(editor.draft(), "one\ntwo\n");
        assert_eq!(editor.line_ending(), LineEnding::CrLf);
        assert_eq!(editor.revision(), &Revision::Known("v1:rev".into()));
        assert_eq!(editor.loaded_path(), Some("/r/a.txt"));
        assert!(!editor.is_dirty());
        assert!(editor.can_edit(true, false));
        assert!(!editor.can_edit(false, false));
    }

    #[test]
    fn binary_assets_never_read_as_text() {
        let mut editor = Editor::new("rt", "/r");
        assert_eq!(editor.select(Some("/r/p.png")).unwrap().1, LoadPlan::Image);
        assert_eq!(editor.state(), &DocState::Image);
        assert_eq!(editor.select(Some("/r/d.pdf")).unwrap().1, LoadPlan::Pdf);
        assert_eq!(editor.select(Some("/r/a.zip")).unwrap().1, LoadPlan::Binary);
        assert_eq!(
            editor.state(),
            &DocState::Binary {
                from_content: false
            }
        );
        assert!(!editor.can_edit(true, false));
        assert_eq!(
            editor.begin_save(false),
            SaveStart::Clean,
            "nothing to save is success"
        );
    }

    #[test]
    fn content_sniffing_marks_binary() {
        let mut editor = Editor::new("rt", "/r");
        let (token, _) = editor.select(Some("/r/x.data")).unwrap();
        assert_eq!(
            editor.finish_load(&token, Ok(read("a\0b", "v1:1:1:aa"))),
            LoadEffect::Placeholder
        );
        assert_eq!(editor.state(), &DocState::Binary { from_content: true });
        assert_eq!(
            editor.begin_save(false),
            SaveStart::Clean,
            "nothing to save is success"
        );
    }

    #[test]
    fn a_stale_load_result_is_dropped() {
        let mut editor = Editor::new("rt", "/r");
        let (old, _) = editor.select(Some("/r/a.txt")).unwrap();
        let (new, _) = editor.select(Some("/r/b.txt")).unwrap();
        assert_eq!(
            editor.finish_load(&old, Ok(read("OLD", "v1:1:1:aa"))),
            LoadEffect::Stale
        );
        assert_eq!(editor.state(), &DocState::Loading);
        assert_eq!(
            editor.finish_load(&new, Ok(read("new", "v1:1:2:bb"))),
            LoadEffect::Loaded
        );
        assert_eq!(editor.content(), "new");
        // The same path reselected gets a new generation too.
        let (again, _) = editor.select(Some("/r/b.txt")).unwrap();
        assert_ne!(again.scope.generation, new.scope.generation);
        assert_eq!(
            editor.finish_load(&new, Ok(read("zzz", "v1:1:3:cc"))),
            LoadEffect::Stale
        );
    }

    #[test]
    fn runtime_switch_drops_everything() {
        let mut editor = loaded("x");
        let (token, _) = editor.reload().unwrap();
        editor.switch_runtime("rt2", "/r");
        assert_eq!(editor.state(), &DocState::Empty);
        assert_eq!(editor.selected_path(), None);
        assert_eq!(
            editor.finish_load(&token, Ok(read("x", "v1:1:1:aa"))),
            LoadEffect::Stale
        );
    }

    #[test]
    fn failed_loads_are_errors_not_empty_documents() {
        let mut editor = Editor::new("rt", "/r");
        let (token, _) = editor.select(Some("/r/a.txt")).unwrap();
        assert_eq!(
            editor.finish_load(&token, Err(server_error(500, "disk on fire"))),
            LoadEffect::Failed
        );
        assert_eq!(editor.state(), &DocState::Failed("disk on fire".into()));
        assert_eq!(
            editor.begin_save(false),
            SaveStart::Clean,
            "nothing to save is success"
        );
        assert_eq!(editor.revision(), &Revision::Unknown);
        // Retry reloads.
        assert!(editor.reload().is_some());
        assert!(editor.is_loading());
    }

    #[test]
    fn missing_and_directory_reads_have_their_own_effects() {
        let mut editor = Editor::new("rt", "/r");
        let (token, _) = editor.select(Some("/r/gone.txt")).unwrap();
        assert_eq!(
            editor.finish_load(&token, Err(server_error(404, "File not found"))),
            LoadEffect::Missing
        );
        let (token, _) = editor.select(Some("/r/dir")).unwrap();
        assert_eq!(
            editor.finish_load(
                &token,
                Err(server_error(400, "Specified path is not a file"))
            ),
            LoadEffect::IsDirectory
        );
        assert_eq!(editor.selected_path(), None);
        let (token, _) = editor.select(Some("/r/big.txt")).unwrap();
        let too_large = ReadError::TooLarge {
            size: Some(1 << 30),
            limit: crate::api::MAX_READ_BYTES,
        };
        assert_eq!(
            editor.finish_load(&token, Err(too_large)),
            LoadEffect::Failed
        );
        assert!(matches!(editor.state(), DocState::Failed(m) if m.contains("too large")));
    }

    // ---- dirty and save gates

    #[test]
    fn dirty_tracks_the_draft_and_truncated_display() {
        let mut editor = loaded("hello\n");
        editor.set_draft("hello!\n");
        assert!(editor.is_dirty());
        editor.discard_draft();
        assert!(!editor.is_dirty());

        let big = "x".repeat(MAX_VIEW_CHARS + 10);
        let mut editor = loaded(&big);
        assert!(
            !editor.is_dirty(),
            "truncated display is the clean baseline"
        );
        assert!(!editor.can_edit(true, false), "over the view limit");
        editor.set_draft("changed");
        assert!(editor.is_dirty());
    }

    #[test]
    fn save_gates() {
        let gate = |sel, loaded, loading, dirty, binary| SaveGate {
            selected_path: sel,
            loaded_path: loaded,
            loading,
            dirty,
            non_editable_binary: binary,
        };
        assert!(!should_allow_draft_save(&gate(
            None, None, false, true, false
        )));
        assert!(
            should_allow_draft_save(&gate(Some("/a"), None, true, false, false)),
            "clean is success"
        );
        assert!(!should_allow_draft_save(&gate(
            Some("/a"),
            Some("/a"),
            true,
            true,
            false
        )));
        assert!(!should_allow_draft_save(&gate(
            Some("/a"),
            Some("/b"),
            false,
            true,
            false
        )));
        assert!(!should_allow_draft_save(&gate(
            Some("/a"),
            Some("/a"),
            false,
            true,
            true
        )));
        assert!(should_allow_draft_save(&gate(
            Some("/a"),
            Some("/a"),
            false,
            true,
            false
        )));

        let ok = gate(Some("/a"), Some("/a"), false, true, false);
        assert!(should_schedule_autosave(true, true, false, &ok));
        assert!(!should_schedule_autosave(false, true, false, &ok));
        assert!(!should_schedule_autosave(true, false, false, &ok));
        assert!(!should_schedule_autosave(true, true, true, &ok));
        assert!(!should_schedule_autosave(
            true,
            true,
            false,
            &gate(Some("/a"), Some("/b"), false, true, false)
        ));
        assert!(!should_schedule_autosave(
            true,
            true,
            false,
            &gate(Some("/a"), Some("/a"), false, false, false)
        ));
    }

    // ---- useFileEditorSave.test.tsx

    #[test]
    fn a_save_sends_the_guarded_revision_and_records_the_new_one() {
        let mut editor = loaded("a\r\nb\r\n");
        assert_eq!(editor.begin_save(false), SaveStart::Clean);
        editor.set_draft("a\nB\n");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!("expected a write");
        };
        assert_eq!(request.content, "a\r\nB\r\n", "line endings restored");
        assert_eq!(
            request.options.expected_revision,
            Some(Some("v1:rev".into()))
        );
        assert!(!request.options.overwrite);
        assert!(editor.is_saving());
        assert_eq!(editor.begin_save(false), SaveStart::Busy);

        let effect = editor.finish_save(&request, write_ok("v1:new"));
        assert_eq!(
            effect,
            SaveEffect::Saved {
                noop: false,
                refresh_git_path: Some("a.txt".into())
            }
        );
        assert!(!editor.is_saving());
        assert!(!editor.is_dirty());
        assert_eq!(editor.content(), "a\nB\n");
        assert_eq!(editor.revision(), &Revision::Known("v1:new".into()));
        // The next save is guarded by the new revision.
        editor.set_draft("again");
        let SaveStart::Write(next) = editor.begin_save(false) else {
            panic!()
        };
        assert_eq!(next.options.expected_revision, Some(Some("v1:new".into())));
    }

    #[test]
    fn edits_made_while_saving_stay_dirty() {
        let mut editor = loaded("a");
        editor.set_draft("b");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        editor.set_draft("bc");
        editor.finish_save(&request, write_ok("v1:new"));
        assert_eq!(editor.content(), "b");
        assert!(editor.is_dirty());
        assert_eq!(editor.draft(), "bc");
    }

    #[test]
    fn a_stale_save_completion_is_dropped() {
        let mut editor = loaded("a");
        editor.set_draft("b");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        let (token, _) = editor.select(Some("/r/other.txt")).unwrap();
        editor.finish_load(&token, Ok(read("other", "v1:o")));
        assert_eq!(
            editor.finish_save(&request, write_ok("v1:new")),
            SaveEffect::Dropped
        );
        assert_eq!(editor.content(), "other");
        assert_eq!(editor.revision(), &Revision::Known("v1:o".into()));
        assert!(!editor.is_dirty());
    }

    #[test]
    fn a_stale_conflict_completion_is_dropped() {
        let mut editor = loaded("a");
        editor.set_draft("b");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        editor.select(Some("/r/other.txt"));
        assert_eq!(
            editor.finish_save(&request, Err(conflict(Some("v1:x"), true))),
            SaveEffect::Dropped
        );
        assert!(editor.conflict().is_none());
    }

    #[test]
    fn a_conflict_preserves_the_dirty_draft() {
        let mut editor = loaded("a");
        editor.set_draft("mine");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        let effect = editor.finish_save(&request, Err(conflict(Some("v1:theirs"), true)));
        let SaveEffect::Conflict(c) = effect else {
            panic!("expected conflict")
        };
        assert_eq!(c.current_revision.as_deref(), Some("v1:theirs"));
        assert!(c.exists);
        assert_eq!(editor.draft(), "mine");
        assert!(editor.is_dirty());
        assert!(!editor.is_saving());
        assert_eq!(
            editor.revision(),
            &Revision::Known("v1:rev".into()),
            "base unchanged"
        );
        assert!(editor.conflict().is_some());
    }

    #[test]
    fn other_save_failures_keep_the_draft_dirty() {
        let mut editor = loaded("a");
        editor.set_draft("b");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        let error = WriteError::Failed(ClientError::from_response(
            500,
            r#"{"error":"ENOSPC"}"#,
            None,
        ));
        assert_eq!(
            editor.finish_save(&request, Err(error)),
            SaveEffect::Failed("ENOSPC".into())
        );
        assert!(editor.is_dirty());
        assert!(!editor.is_saving());
        let unsuccessful = Ok(FsWriteResponse {
            success: false,
            path: None,
            revision: None,
            noop: false,
        });
        let SaveStart::Write(retry) = editor.begin_save(false) else {
            panic!()
        };
        assert_eq!(
            editor.finish_save(&retry, unsuccessful),
            SaveEffect::Failed("Failed to write file".into())
        );
    }

    #[test]
    fn a_noop_write_still_records_the_revision() {
        let mut editor = loaded("a");
        editor.set_draft("b");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        let response = FsWriteResponse {
            success: true,
            path: Some("/r/a.txt".into()),
            revision: Some("v1:same".into()),
            noop: true,
        };
        assert_eq!(
            editor.finish_save(&request, Ok(response)),
            SaveEffect::Saved {
                noop: true,
                refresh_git_path: Some("a.txt".into())
            }
        );
        assert_eq!(editor.revision(), &Revision::Known("v1:same".into()));
    }

    // ---- stale authority never degrades to an unguarded write

    #[test]
    fn unknown_revision_means_a_legacy_write_and_stale_known_forces_a_conflict() {
        let mut editor = Editor::new("rt", "/r");
        let (token, _) = editor.select(Some("/r/a.txt")).unwrap();
        editor.finish_load(
            &token,
            Ok(FileRead {
                content: "a".into(),
                revision: Revision::Unknown,
            }),
        );
        editor.set_draft("b");
        let SaveStart::Write(legacy) = editor.begin_save(false) else {
            panic!()
        };
        assert_eq!(legacy.options.expected_revision, None);

        // A known base whose scope moved on (generation bump without reload).
        let mut editor = loaded("a");
        editor.generation += 1;
        editor.set_draft("b");
        assert_eq!(
            editor.guarded_expected_revision(),
            Revision::Known(STALE_REVISION_SENTINEL.into())
        );
    }

    #[test]
    fn creating_a_missing_file_is_create_only() {
        let mut editor = Editor::new("rt", "/r");
        let (token, _) = editor.select(Some("/r/new.txt")).unwrap();
        editor.finish_load(
            &token,
            Ok(FileRead {
                content: String::new(),
                revision: Revision::Missing,
            }),
        );
        editor.set_draft("hi");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        assert_eq!(request.options.expected_revision, Some(None));
    }

    // ---- conflict dialog flows

    fn conflicted() -> (Editor, Conflict) {
        let mut editor = loaded("base");
        editor.set_draft("mine");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        let SaveEffect::Conflict(c) =
            editor.finish_save(&request, Err(conflict(Some("v1:theirs"), true)))
        else {
            panic!()
        };
        (editor, c)
    }

    #[test]
    fn conflict_details_fetch_the_current_version_and_survive_a_failed_fetch() {
        let (mut editor, c) = conflicted();
        let generation = editor.conflict_generation();
        assert!(editor.resolve_conflict_details(
            generation,
            &c,
            Some(Ok(read("theirs", "v1:theirs2")))
        ));
        let details = editor.conflict_details().unwrap();
        assert_eq!(details.current_content.as_deref(), Some("theirs"));
        assert_eq!(details.current_revision.as_deref(), Some("v1:theirs2"));
        assert_eq!(details.display_path, "a.txt");
        assert_eq!(editor.draft(), "mine");

        let (mut editor, c) = conflicted();
        let g = editor.conflict_generation();
        assert!(editor.resolve_conflict_details(g, &c, Some(Err(server_error(500, "x")))));
        let details = editor.conflict_details().unwrap();
        assert_eq!(details.current_content, None);
        assert_eq!(details.current_revision.as_deref(), Some("v1:theirs"));
        assert!(details.exists);
    }

    #[test]
    fn conflict_details_after_the_document_moved_are_dropped() {
        let (mut editor, c) = conflicted();
        let g = editor.conflict_generation();
        editor.select(Some("/r/b.txt"));
        assert!(!editor.resolve_conflict_details(g, &c, None));
        assert!(editor.conflict_details().is_none());
    }

    #[test]
    fn conflict_reload_discards_the_draft_and_reloads() {
        let (mut editor, c) = conflicted();
        let g = editor.conflict_generation();
        editor.resolve_conflict_details(g, &c, None);
        let ConflictReload::Load((token, plan)) = editor.conflict_reload() else {
            panic!()
        };
        assert_eq!(plan, LoadPlan::ReadText);
        assert_eq!(editor.draft(), "");
        assert!(editor.conflict_details().is_none());
        assert!(editor.conflict().is_none());
        editor.finish_load(&token, Ok(read("theirs", "v1:theirs")));
        assert!(!editor.is_dirty());
        assert_eq!(editor.revision(), &Revision::Known("v1:theirs".into()));
    }

    #[test]
    fn conflict_reload_for_a_deleted_file_closes_it() {
        let mut editor = loaded("base");
        editor.set_draft("mine");
        let SaveStart::Write(request) = editor.begin_save(false) else {
            panic!()
        };
        let SaveEffect::Conflict(c) = editor.finish_save(&request, Err(conflict(None, false)))
        else {
            panic!()
        };
        let g = editor.conflict_generation();
        editor.resolve_conflict_details(g, &c, None);
        assert!(!editor.conflict_details().unwrap().exists);
        assert_eq!(
            editor.conflict_reload(),
            ConflictReload::CloseTab("/r/a.txt".into())
        );
        assert_eq!(editor.state(), &DocState::Empty);
    }

    #[test]
    fn overwrite_sends_the_known_revision_with_the_force_flag() {
        let (mut editor, c) = conflicted();
        let g = editor.conflict_generation();
        editor.resolve_conflict_details(g, &c, None);
        let SaveStart::Write(request) = editor.conflict_overwrite() else {
            panic!()
        };
        assert!(request.options.overwrite);
        assert_eq!(
            request.options.expected_revision,
            Some(Some("v1:rev".into()))
        );
        assert_eq!(request.content, "mine");
        let effect = editor.finish_save(&request, write_ok("v1:forced"));
        assert!(matches!(effect, SaveEffect::Saved { .. }));
        editor.conflict_close();
        assert!(editor.conflict_details().is_none());
        assert!(!editor.is_dirty());
    }

    #[test]
    fn closing_the_conflict_dialog_keeps_the_draft() {
        let (mut editor, c) = conflicted();
        let g = editor.conflict_generation();
        editor.resolve_conflict_details(g, &c, None);
        editor.set_show_conflict_compare(true);
        editor.conflict_close();
        assert!(!editor.show_conflict_compare());
        assert_eq!(editor.draft(), "mine");
        assert!(editor.is_dirty());
        assert_eq!(
            editor.conflict_overwrite(),
            SaveStart::Refused,
            "no dialog, no overwrite"
        );
    }

    // ---- useFileStatReconciliation.test.ts

    fn snap(size: u64, mtime: Option<f64>, revision: Option<&str>) -> StatSnapshot {
        StatSnapshot {
            path: "/tmp/file".into(),
            size,
            mtime_ms: mtime,
            revision: revision.map(Into::into),
        }
    }

    #[test]
    fn detects_size_and_authoritative_mtime_changes() {
        assert!(did_file_stat_change(
            &snap(2, Some(10.0), None),
            &snap(3, Some(10.0), None)
        ));
        assert!(did_file_stat_change(
            &snap(2, Some(10.0), None),
            &snap(2, Some(11.0), None)
        ));
    }

    #[test]
    fn revision_mismatch_is_an_external_change() {
        assert!(did_file_stat_change(
            &snap(2, Some(10.0), Some("v1:2:10:aaa")),
            &snap(2, Some(10.0), Some("v1:2:10:bbb"))
        ));
        assert!(!did_file_stat_change(
            &snap(2, Some(10.0), Some("v1:2:10:aaa")),
            &snap(2, Some(10.0), Some("v1:2:10:aaa"))
        ));
    }

    #[test]
    fn falls_back_to_size_and_mtime_when_a_side_omits_the_revision() {
        assert!(!did_file_stat_change(
            &snap(2, Some(10.0), None),
            &snap(2, Some(10.0), Some("v1:2:10:bbb"))
        ));
        assert!(did_file_stat_change(
            &snap(2, Some(10.0), Some("v1:2:10:aaa")),
            &snap(3, Some(10.0), None)
        ));
    }

    #[test]
    fn does_not_infer_an_mtime_change_when_a_snapshot_omits_it() {
        assert!(!did_file_stat_change(
            &snap(2, Some(10.0), None),
            &snap(2, None, None)
        ));
        assert!(!did_file_stat_change(
            &snap(2, None, None),
            &snap(2, Some(11.0), None)
        ));
    }

    #[test]
    fn reconciler_adopts_a_first_baseline_and_ignores_dirty_changes() {
        let mut r = StatReconciler::default();
        let s1 = StatSnapshot {
            path: "/f".into(),
            size: 1,
            mtime_ms: Some(1.0),
            revision: Some("v1:a".into()),
        };
        assert!(!r.observe("/f", s1.clone(), false), "no baseline: adopt");
        assert_eq!(r.known_revision("/f"), Some("v1:a"));
        assert_eq!(r.known_revision("/other"), None);
        assert!(!r.observe("/f", s1.clone(), false), "unchanged");
        let s2 = StatSnapshot {
            size: 2,
            revision: Some("v1:b".into()),
            ..s1.clone()
        };
        assert!(
            !r.observe("/f", s2.clone(), true),
            "dirty drafts always win"
        );
        assert_eq!(
            r.known_revision("/f"),
            Some("v1:a"),
            "baseline kept so the change is seen later"
        );
        assert!(r.observe("/f", s2, false));
        assert_eq!(r.known_revision("/f"), Some("v1:b"));
        r.record(None);
        assert_eq!(r.known_revision("/f"), None);
    }

    #[test]
    fn open_tab_stat_check() {
        let present = Ok(FsStat {
            path: None,
            is_file: true,
            size: 1,
            mtime_ms: None,
            revision: None,
            exists: true,
        });
        assert!(!should_close_after_stat(&present));
        let dir = Ok(FsStat {
            path: None,
            is_file: false,
            size: 0,
            mtime_ms: None,
            revision: None,
            exists: true,
        });
        assert!(should_close_after_stat(&dir));
        assert!(should_close_after_stat(&Err(ClientError::from_response(
            404,
            r#"{"error":"File not found"}"#,
            None
        ))));
        assert!(!should_close_after_stat(&Err(ClientError::Timeout)));
    }

    #[test]
    fn autosave_scheduling_follows_the_document_state() {
        let mut editor = loaded("a");
        assert!(!editor.should_schedule_autosave(true, true), "clean");
        editor.set_draft("b");
        assert!(editor.should_schedule_autosave(true, true));
        let SaveStart::Write(_) = editor.begin_save(false) else {
            panic!()
        };
        assert!(!editor.should_schedule_autosave(true, true), "saving");
    }
}
