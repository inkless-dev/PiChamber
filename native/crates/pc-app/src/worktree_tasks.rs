//! "New worktree" creation for a draft, ported from
//! `useWorktreeCreationStore.ts`, `worktreeName.ts`, `useWorktreeStore.ts`
//! and the `DraftWorktreeIntent` / `DraftWorktreeCreationReceipt` types of
//! `session-ui-types.ts`.
//!
//! - [`Tasks`]: the store's entries map and its synchronous transitions.
//!   Time is passed in as `now` (milliseconds), never read here.
//! - [`run_creation`]: the store's `request` IO sequence as one blocking
//!   function for a worker thread. It reads and writes no task state: it
//!   reports through [`Hooks`] and the shell applies each [`Progress`] with
//!   [`Tasks::apply_progress`], then the result with [`Tasks::complete`] or
//!   [`Tasks::fail`].
//! - [`WorktreeList`]: the per-project worktree list cache.
//! - Name derivation: [`normalize_worktree_name`],
//!   [`derive_local_worktree_name`], [`read_generated_worktree_name`].
//!
//! The React runtime-key fields and checks are left out. Native has one
//! runtime per connection, so a runtime switch drops the connection and
//! these tasks with it (`resetForRuntimeSwitch` becomes [`Tasks::reset`]).
//! The "git is unavailable for this runtime" check is gone too: the typed
//! `GitApi` always has the worktree routes.
//!
//! Attachments: native has none yet, so [`FailedSend`] holds the prompt and
//! the confirmed mentions only. Add the attachment snapshot when the native
//! composer grows attachments.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use pc_client::ClientError;
use pc_git::GitApi;
use pc_git::model::{
    GitWorktree, GitWorktreeBootstrapStatus, GitWorktreeCreateInput, GitWorktreeCreateResult,
};

use crate::draft_branch::normalize_path;

/// Wall-clock milliseconds, the `now` the transitions take.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// `BOOTSTRAP_POLL_MS`.
pub const BOOTSTRAP_POLL: Duration = Duration::from_millis(500);

/// `WORKTREE_CREATION_SUPERSEDED`.
pub const WORKTREE_CREATION_SUPERSEDED: &str = "Worktree creation superseded.";

/// `WORKTREE_REFRESH_FRESHNESS_MS`.
pub const WORKTREE_REFRESH_FRESHNESS_MS: u64 = 30_000;

/// `MAX_WORKTREE_NAME_LENGTH`.
const MAX_WORKTREE_NAME_LENGTH: usize = 48;

// ------------------------------------------------------------------ types

/// `DraftWorktreeIntent` without the runtime key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeIntent {
    pub project_root: String,
    pub source_directory: String,
    pub start_ref: String,
}

/// `DraftWorktreeCreationReceipt`: the intent plus what was created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeReceipt {
    pub intent: WorktreeIntent,
    pub path: String,
    pub branch: String,
}

/// `toReceipt`.
fn to_receipt(intent: &WorktreeIntent, created: &GitWorktreeCreateResult) -> WorktreeReceipt {
    WorktreeReceipt {
        intent: intent.clone(),
        path: created.path.clone(),
        branch: created.branch.clone(),
    }
}

/// `WorktreeCreationPhase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Naming,
    Creating,
    CheckingOut,
    SettingUp,
    Failed,
}

/// `WorktreeCreationState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreationState {
    pub phase: Phase,
    pub label: String,
    pub error: Option<String>,
}

impl CreationState {
    fn new(phase: Phase, label: &str) -> Self {
        Self {
            phase,
            label: label.to_owned(),
            error: None,
        }
    }

    fn failed(label: &str, error: &str) -> Self {
        Self {
            phase: Phase::Failed,
            label: label.to_owned(),
            error: Some(error.to_owned()),
        }
    }

    pub fn is_failed(&self) -> bool {
        self.phase == Phase::Failed
    }
}

/// `WorktreeFailedSend` without attachments (native has none yet).
///
/// React compares payloads by object identity. Here [`Tasks::begin`] gives
/// each retained snapshot a unique `id`; the guarded transitions compare it.
/// A payload built with [`FailedSend::new`] has id `0` and never matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedSend {
    pub prompt: String,
    pub confirmed_mentions: Vec<String>,
    id: u64,
}

impl FailedSend {
    /// `cloneFailedSend`: mentions are de-duplicated, first occurrence wins.
    pub fn new(prompt: impl Into<String>, confirmed_mentions: &[String]) -> Self {
        let mut seen = BTreeSet::new();
        let confirmed_mentions = confirmed_mentions
            .iter()
            .filter(|m| seen.insert((*m).clone()))
            .cloned()
            .collect();
        Self {
            prompt: prompt.into(),
            confirmed_mentions,
            id: 0,
        }
    }

    fn same_generation(&self, other: &FailedSend) -> bool {
        self.id != 0 && self.id == other.id
    }
}

/// `WorktreeCreationEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub intent: WorktreeIntent,
    pub state: Option<CreationState>,
    pub receipt: Option<WorktreeReceipt>,
    /// Task-owned prompt/mentions snapshot, kept through receipt until the
    /// prompt dispatch settles. Memory-only.
    pub failed_send: Option<FailedSend>,
    pub notification_sent: bool,
    pub path: Option<String>,
    pub branch: Option<String>,
    pub started_at: u64,
    pub updated_at: u64,
}

// -------------------------------------------------------------------- keys

/// `intentKey`: JSON of the normalized paths and the start ref (React also
/// holds the runtime key).
fn intent_key(intent: &WorktreeIntent) -> String {
    let root = normalize_path(&intent.project_root).unwrap_or_else(|| intent.project_root.clone());
    let source =
        normalize_path(&intent.source_directory).unwrap_or_else(|| intent.source_directory.clone());
    serde_json::to_string(&[root, source, intent.start_ref.clone()]).unwrap_or_default()
}

/// `getWorktreeCreationKey`.
#[cfg(test)]
pub fn worktree_creation_key(intent: Option<&WorktreeIntent>) -> Option<String> {
    intent.map(intent_key)
}

/// `worktreeCreationIntentMatches`.
#[cfg(test)]
pub fn intent_matches(left: Option<&WorktreeIntent>, right: Option<&WorktreeIntent>) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    normalize_path(&left.project_root) == normalize_path(&right.project_root)
        && normalize_path(&left.source_directory) == normalize_path(&right.source_directory)
        && left.start_ref == right.start_ref
}

// ------------------------------------------------------------------- tasks

/// One `request` generation. The shell keeps it while the worker runs and
/// hands it back for every transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub key: String,
    pub intent: WorktreeIntent,
    /// The snapshot taken at `begin`, with its identity token.
    pub failed_send: Option<FailedSend>,
    generation: u64,
}

/// What `request` does with a new call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begin {
    /// A request for this key is already in flight: join it, start nothing.
    Coalesced { key: String },
    /// This call owns the key now: run [`run_creation`].
    Started(Run),
}

/// `useWorktreeCreationStore`'s `entries` and its synchronous transitions.
#[derive(Debug, Default)]
pub struct Tasks {
    entries: HashMap<String, Entry>,
    /// `generations`: the live generation per key. Removing a key makes any
    /// running request for it stale.
    generations: HashMap<String, u64>,
    /// `inFlight`: key to the generation that owns it.
    in_flight: HashMap<String, u64>,
    // Never reset, so a request that outlives `reset` cannot match a newer
    // generation for the same key.
    next_generation: u64,
    next_snapshot: u64,
}

impl Tasks {
    /// `getEntry`.
    #[cfg(test)]
    pub fn get_entry(&self, intent: Option<&WorktreeIntent>) -> Option<&Entry> {
        let key = worktree_creation_key(intent)?;
        self.entries.get(&key)
    }

    /// `getEntryByKey`.
    pub fn get_entry_by_key(&self, key: &str) -> Option<&Entry> {
        self.entries.get(key)
    }

    /// `getActiveEntries`: in flight, not failed. Ordered by start time, then
    /// key (React's `Map` order is insertion order).
    #[cfg(test)]
    pub fn active_entries(&self) -> Vec<&Entry> {
        let mut active: Vec<&Entry> = self
            .entries
            .values()
            .filter(|e| e.state.as_ref().is_some_and(|s| !s.is_failed()))
            .collect();
        active.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.key.cmp(&b.key))
        });
        active
    }

    /// Every entry, in no particular order.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `request` start plus `runRequest`'s opening: coalesce onto an in-flight
    /// key, else take a new generation and enter "Naming worktree...". A
    /// retry clears the previous `failedSend` (`setEntryState`).
    ///
    /// `task_id` is React's `taskId`; without one the intent key is used.
    pub fn begin(
        &mut self,
        task_id: Option<&str>,
        intent: &WorktreeIntent,
        failed_send: Option<FailedSend>,
        now: u64,
    ) -> Begin {
        let key = task_id.map_or_else(|| intent_key(intent), str::to_owned);
        if self.in_flight.contains_key(&key) {
            return Begin::Coalesced { key };
        }
        self.next_generation += 1;
        let generation = self.next_generation;
        self.generations.insert(key.clone(), generation);
        self.in_flight.insert(key.clone(), generation);
        let failed_send = failed_send.map(|mut f| {
            self.next_snapshot += 1;
            f.id = self.next_snapshot;
            f
        });
        let run = Run {
            key,
            intent: intent.clone(),
            failed_send,
            generation,
        };
        self.set_entry_state(
            &run,
            Some(CreationState::new(Phase::Naming, "Naming worktree...")),
            now,
        );
        Begin::Started(run)
    }

    /// The `isStale` generation check (the runtime-key half is gone).
    pub fn is_stale(&self, run: &Run) -> bool {
        self.generations.get(&run.key) != Some(&run.generation)
    }

    /// The `finally` of `request`: release the key if this run still owns it.
    pub fn finish(&mut self, run: &Run) {
        if self.in_flight.get(&run.key) == Some(&run.generation) {
            self.in_flight.remove(&run.key);
        }
    }

    /// Applies one [`Progress`] from [`run_creation`]; ignored when stale.
    pub fn apply_progress(&mut self, run: &Run, progress: Progress, now: u64) {
        if self.is_stale(run) {
            return;
        }
        match progress {
            Progress::State(state) => self.set_entry_state(run, Some(state), now),
            Progress::Created { path, branch } => self.set_entry_path(&run.key, path, branch, now),
        }
    }

    /// The success tail of `runRequest`: `setEntryReceipt`. `false` when the
    /// run went stale (nothing written).
    pub fn complete(&mut self, run: &Run, receipt: &WorktreeReceipt, now: u64) -> bool {
        if self.is_stale(run) {
            return false;
        }
        let existing = self.entries.get(&run.key);
        let entry = Entry {
            key: run.key.clone(),
            intent: run.intent.clone(),
            state: None,
            receipt: Some(receipt.clone()),
            // Kept through receipt: prompt acceptance consumes this exact
            // generation, a post-receipt failure fails the same entry.
            failed_send: run.failed_send.clone(),
            notification_sent: existing.is_some_and(|e| e.notification_sent),
            path: Some(receipt.path.clone()),
            branch: Some(receipt.branch.clone()),
            started_at: existing.map_or(now, |e| e.started_at),
            updated_at: now,
        };
        self.entries.insert(run.key.clone(), entry);
        true
    }

    /// The catch block of `runRequest`: `setEntryFailed` with the label
    /// "Worktree creation failed". Nothing is written when the run is stale
    /// or `error` is [`WORKTREE_CREATION_SUPERSEDED`]. `true` when written.
    pub fn fail(&mut self, run: &Run, error: &str, now: u64) -> bool {
        if self.is_stale(run) || error == WORKTREE_CREATION_SUPERSEDED {
            return false;
        }
        let existing = self.entries.get(&run.key);
        let entry = Entry {
            key: run.key.clone(),
            intent: run.intent.clone(),
            state: Some(CreationState::failed("Worktree creation failed", error)),
            receipt: None,
            failed_send: run.failed_send.clone(),
            notification_sent: existing.is_some_and(|e| e.notification_sent),
            path: existing.and_then(|e| e.path.clone()),
            branch: existing.and_then(|e| e.branch.clone()),
            started_at: existing.map_or(now, |e| e.started_at),
            updated_at: now,
        };
        self.entries.insert(run.key.clone(), entry);
        true
    }

    /// `setEntryState`: an existing entry keeps its receipt and path but
    /// drops `failedSend`, so a stale failure cannot linger or be restored.
    fn set_entry_state(&mut self, run: &Run, state: Option<CreationState>, now: u64) {
        match self.entries.get_mut(&run.key) {
            Some(existing) => {
                existing.state = state;
                existing.failed_send = None;
                existing.updated_at = now;
            }
            None => {
                self.entries.insert(
                    run.key.clone(),
                    Entry {
                        key: run.key.clone(),
                        intent: run.intent.clone(),
                        state,
                        receipt: None,
                        failed_send: None,
                        notification_sent: false,
                        path: None,
                        branch: None,
                        started_at: now,
                        updated_at: now,
                    },
                );
            }
        }
    }

    /// `setEntryPath`: only on an existing entry.
    fn set_entry_path(&mut self, key: &str, path: String, branch: String, now: u64) {
        if let Some(existing) = self.entries.get_mut(key) {
            existing.path = Some(path);
            existing.branch = Some(branch);
            existing.updated_at = now;
        }
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
        self.generations.remove(key);
    }

    /// `clearEntry`.
    pub fn clear_entry(&mut self, key: &str) {
        if self.entries.contains_key(key) {
            self.remove(key);
        }
    }

    /// `consumeFailedSend`: delete only the same failed entry and payload
    /// that was read.
    pub fn consume_failed_send(&mut self, key: &str, expected: &FailedSend) -> bool {
        let Some(live) = self.entries.get(key) else {
            return false;
        };
        let failed = live.state.as_ref().is_some_and(CreationState::is_failed);
        if !failed
            || !live
                .failed_send
                .as_ref()
                .is_some_and(|f| f.same_generation(expected))
        {
            return false;
        }
        self.remove(key);
        true
    }

    /// `markWorktreePromptSucceeded`: delete only an entry that has a receipt
    /// and still holds the exact snapshot.
    pub fn mark_prompt_succeeded(&mut self, key: &str, expected: &FailedSend) -> bool {
        if !self.holds_receipt_snapshot(key, expected) {
            return false;
        }
        self.remove(key);
        true
    }

    /// `markWorktreePromptFailed`: the same receipt entry turns into a failed
    /// send with the snapshot intact.
    pub fn mark_prompt_failed(
        &mut self,
        key: &str,
        expected: &FailedSend,
        error: &str,
        now: u64,
    ) -> bool {
        if !self.holds_receipt_snapshot(key, expected) {
            return false;
        }
        if let Some(live) = self.entries.get_mut(key) {
            live.state = Some(CreationState::failed("Prompt failed to send", error));
            live.updated_at = now;
        }
        true
    }

    fn holds_receipt_snapshot(&self, key: &str, expected: &FailedSend) -> bool {
        self.entries.get(key).is_some_and(|live| {
            live.receipt.is_some()
                && live
                    .failed_send
                    .as_ref()
                    .is_some_and(|f| f.same_generation(expected))
        })
    }

    /// `markNotificationSent`: once; later calls change nothing.
    pub fn mark_notification_sent(&mut self, key: &str, now: u64) {
        if let Some(existing) = self.entries.get_mut(key)
            && !existing.notification_sent
        {
            existing.notification_sent = true;
            existing.updated_at = now;
        }
    }

    /// `dismissFailed`: drops the entry only when it is failed.
    pub fn dismiss_failed(&mut self, key: &str) {
        if self
            .entries
            .get(key)
            .and_then(|e| e.state.as_ref())
            .is_some_and(CreationState::is_failed)
        {
            self.remove(key);
        }
    }

    /// `resetForRuntimeSwitch`: forget everything. Native drops the whole connection on a
    /// runtime switch instead, so only the tests call it. Running requests go stale
    /// (the generation counter keeps counting up).
    #[cfg(test)]
    pub fn reset(&mut self) {
        self.entries.clear();
        self.generations.clear();
        self.in_flight.clear();
    }
}

// ------------------------------------------------------------------- names

/// Latin-1 and Latin Extended-A letters that NFKD splits into a base letter
/// and a combining mark, mapped to the base (lower case), plus the few
/// compatibility decompositions in that range. Letters NFKD leaves whole
/// (`ß æ ð ø þ đ ħ ı ĸ ł ŉ-less ŋ œ ŧ`) are absent, so they become `-`
/// exactly as in React.
///
/// Deviation: React runs full `String.normalize('NFKD')`, which also folds
/// the rest of Unicode (fullwidth forms, ligatures, Greek tonos, ...). No
/// normalization crate is available, so those characters become `-` here.
fn fold_char(c: char) -> Option<&'static str> {
    Some(match c {
        'À'..='Å' | 'à'..='å' | 'Ā'..='ą' => "a",
        'Ç' | 'ç' | 'Ć'..='č' => "c",
        'È'..='Ë' | 'è'..='ë' | 'Ē'..='ě' => "e",
        'Ì'..='Ï' | 'ì'..='ï' | 'Ĩ'..='İ' => "i",
        'Ñ' | 'ñ' | 'Ń'..='ň' => "n",
        'Ò'..='Ö' | 'ò'..='ö' | 'Ō'..='ő' => "o",
        'Ù'..='Ü' | 'ù'..='ü' | 'Ũ'..='ų' => "u",
        'Ý' | 'ý' | 'ÿ' | 'Ŷ'..='Ÿ' => "y",
        'Ď' | 'ď' => "d",
        'Ĝ'..='ģ' => "g",
        'Ĥ' | 'ĥ' => "h",
        'Ĳ' | 'ĳ' => "ij",
        'Ĵ' | 'ĵ' => "j",
        'Ķ' | 'ķ' => "k",
        'Ĺ'..='ľ' => "l",
        'Ŀ' | 'ŀ' => "l-",
        'Ŕ'..='ř' => "r",
        'Ś'..='š' | 'ſ' => "s",
        'Ţ'..='ť' => "t",
        'Ŵ' | 'ŵ' => "w",
        'Ź'..='ž' => "z",
        _ => return None,
    })
}

/// `normalizeWorktreeName`: fold accents, lower-case, runs of anything but
/// `a-z0-9` to one `-`, trim `-`, cut to 48, trim a trailing `-`.
pub fn normalize_worktree_name(value: &str) -> String {
    let mut folded = String::with_capacity(value.len());
    for c in value.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&c) {
            continue;
        }
        if c.is_ascii() {
            folded.push(c.to_ascii_lowercase());
        } else if let Some(base) = fold_char(c) {
            folded.push_str(base);
        } else {
            folded.push('-');
        }
    }
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out = out.trim_matches('-').to_owned();
    out.truncate(MAX_WORKTREE_NAME_LENGTH);
    out.trim_end_matches('-').to_owned()
}

/// `readGeneratedWorktreeName`: the model's text only when it is already a
/// slug (`^[a-z0-9]+(?:-[a-z0-9]+)*$`) of at most 48 characters.
pub fn read_generated_worktree_name(value: &str) -> Option<String> {
    let candidate = value.trim();
    if candidate.is_empty() || candidate.len() > MAX_WORKTREE_NAME_LENGTH {
        return None;
    }
    let slug = candidate.split('-').all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    });
    slug.then(|| candidate.to_owned())
}

/// `deriveLocalWorktreeName`: the first seven words of the normalized prompt.
pub fn derive_local_worktree_name(prompt: &str) -> Option<String> {
    let normalized = normalize_worktree_name(prompt.trim());
    if normalized.is_empty() {
        return None;
    }
    let words: Vec<&str> = normalized
        .split('-')
        .filter(|w| !w.is_empty())
        .take(7)
        .collect();
    let mut result = words.join("-");
    result.truncate(MAX_WORKTREE_NAME_LENGTH);
    let result = result.trim_end_matches('-');
    (!result.is_empty()).then(|| result.to_owned())
}

/// `deriveWorktreeName`. `generate` stands in for
/// `POST /api/pi/small-model/generate`: it gets the trimmed prompt and the
/// directory and returns the raw `text`, or `None` when the call failed.
/// Naming is convenience only, so every miss falls back to the local name.
pub fn derive_worktree_name(
    prompt: &str,
    directory: &str,
    generate: &dyn Fn(&str, &str) -> Option<String>,
) -> Option<String> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() || directory.is_empty() {
        return derive_local_worktree_name(trimmed);
    }
    generate(trimmed, directory)
        .as_deref()
        .and_then(read_generated_worktree_name)
        .or_else(|| derive_local_worktree_name(trimmed))
}

// ---------------------------------------------------------------- request

/// One update from [`run_creation`] for [`Tasks::apply_progress`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// `setEntryState`.
    State(CreationState),
    /// `setEntryPath`: the worktree exists on disk, bootstrap pending.
    Created { path: String, branch: String },
}

/// The small-model call: `(trimmed prompt, directory)` to raw text.
pub type GenerateName<'a> = Box<dyn Fn(&str, &str) -> Option<String> + 'a>;

/// The callbacks `run_creation` needs from the shell.
pub struct Hooks<'a> {
    /// `POST /api/pi/small-model/generate`.
    pub generate_name: GenerateName<'a>,
    pub progress: Box<dyn FnMut(Progress) + 'a>,
    /// Waits between bootstrap polls (`delay`).
    pub sleep: Box<dyn Fn(Duration) + 'a>,
    /// `isStale()`: [`Tasks::is_stale`] for this run.
    pub is_stale: Box<dyn Fn() -> bool + 'a>,
    /// A forced `refreshProject`, best effort. Called after setup-ready and
    /// after a failure (creation may have partly succeeded).
    pub refresh_project: Box<dyn FnMut() + 'a>,
}

/// The message of a failed call: the server's text when it sent one.
fn client_message(error: &ClientError) -> String {
    match error {
        ClientError::Server {
            message: Some(m), ..
        } if !m.is_empty() => m.clone(),
        other => other.to_string(),
    }
}

/// `runRequest` after the opening transitions: name, validate, create, poll
/// bootstrap, refresh, receipt. Blocking; run it on a worker thread.
///
/// Returns the receipt, like React. A run that went stale after the worktree
/// was created still returns `Ok(receipt)` and the shell drops it
/// ([`Tasks::complete`] refuses). `Err` is the user-facing message to give to
/// [`Tasks::fail`], which skips stale runs and the superseded message.
///
/// Like React there is no poll limit: it ends when the server reports ready
/// or failed, a poll fails, or the run goes stale.
pub fn run_creation(
    api: &impl GitApi,
    intent: &WorktreeIntent,
    prompt: &str,
    hooks: &mut Hooks<'_>,
) -> Result<WorktreeReceipt, String> {
    let result = create_worktree(api, intent, prompt, hooks);
    if let Err(message) = &result
        && !(hooks.is_stale)()
        && message != WORKTREE_CREATION_SUPERSEDED
    {
        (hooks.refresh_project)();
    }
    result
}

fn create_worktree(
    api: &impl GitApi,
    intent: &WorktreeIntent,
    prompt: &str,
    hooks: &mut Hooks<'_>,
) -> Result<WorktreeReceipt, String> {
    let worktree_name =
        derive_worktree_name(prompt, &intent.source_directory, &*hooks.generate_name);
    if (hooks.is_stale)() {
        return Err(WORKTREE_CREATION_SUPERSEDED.to_owned());
    }

    let input = GitWorktreeCreateInput::New {
        start_ref: intent.start_ref.clone(),
        worktree_name,
        branch_name: None,
        return_after_directory_created: Some(true),
    };

    let validation = api
        .git_worktree_validate(&intent.source_directory, &input)
        .map_err(|e| client_message(&e))?;
    if !validation.ok {
        let joined = validation
            .errors
            .iter()
            .map(|e| e.message.as_str())
            .filter(|m| !m.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(if joined.is_empty() {
            "The worktree request is invalid.".to_owned()
        } else {
            joined
        });
    }
    if (hooks.is_stale)() {
        return Err(WORKTREE_CREATION_SUPERSEDED.to_owned());
    }

    (hooks.progress)(Progress::State(CreationState::new(
        Phase::Creating,
        "Creating worktree...",
    )));
    let created = api
        .git_worktree_create(&intent.source_directory, &input)
        .map_err(|e| client_message(&e))?;
    let receipt = to_receipt(intent, &created);
    if (hooks.is_stale)() {
        return Ok(receipt);
    }
    (hooks.progress)(Progress::Created {
        path: created.path.clone(),
        branch: created.branch.clone(),
    });

    let mut bootstrap = created.bootstrap_status.clone();
    while bootstrap.status == "pending" {
        if (hooks.is_stale)() {
            return Ok(receipt);
        }
        let state = if bootstrap.phase.as_deref() == Some("directory-created") {
            CreationState::new(Phase::CheckingOut, "Checking out files...")
        } else {
            CreationState::new(Phase::SettingUp, "Setting up project...")
        };
        (hooks.progress)(Progress::State(state));
        (hooks.sleep)(BOOTSTRAP_POLL);
        if (hooks.is_stale)() {
            return Ok(receipt);
        }
        bootstrap = api
            .git_worktree_bootstrap_status(&created.path)
            .map_err(|e| client_message(&e))?;
    }
    if bootstrap.status == "failed" || bootstrap.phase.as_deref() != Some("setup-ready") {
        return Err(bootstrap_error(&bootstrap));
    }

    // Forced: this follows a setup-ready mutation, not background polling.
    // The worktree is already ready, so a failed refresh is the shell's to
    // swallow.
    (hooks.refresh_project)();
    Ok(receipt)
}

/// `bootstrap.error || 'Worktree setup failed.'`.
fn bootstrap_error(status: &GitWorktreeBootstrapStatus) -> String {
    status
        .error
        .clone()
        .flatten()
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "Worktree setup failed.".to_owned())
}

// ------------------------------------------------------------- worktree list

/// `WorktreeLoadStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStatus {
    Idle,
    Loading,
    Ready,
    Failed,
}

/// `ProjectWorktreeState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectWorktrees {
    pub worktrees: Vec<GitWorktree>,
    pub status: LoadStatus,
    pub error: Option<String>,
    pub fetched_at: u64,
}

impl Default for ProjectWorktrees {
    /// `initialProjectState`.
    fn default() -> Self {
        Self {
            worktrees: Vec::new(),
            status: LoadStatus::Idle,
            error: None,
            fetched_at: 0,
        }
    }
}

/// `sameWorktrees`.
pub fn same_worktrees(left: &[GitWorktree], right: &[GitWorktree]) -> bool {
    left == right
}

/// `useWorktreeStore`: the per-project worktree list, keyed by normalized
/// project root. The shell fetches (see [`fetch_worktrees`]) between
/// [`WorktreeList::begin`] and [`WorktreeList::finish`].
#[derive(Debug, Default)]
pub struct WorktreeList {
    projects: HashMap<String, ProjectWorktrees>,
    in_flight: BTreeSet<String>,
}

impl WorktreeList {
    /// The state of one project, if it was ever requested.
    pub fn project(&self, root: &str) -> Option<&ProjectWorktrees> {
        self.projects.get(&normalize_path(root)?)
    }

    /// `refreshProject`'s gate. `false` when the root is blank, a refresh for
    /// it is already running, or (without `force`) the last success is under
    /// 30 s old. Failures are never fresh.
    pub fn should_refresh(&self, root: &str, force: bool, now: u64) -> bool {
        let Some(root) = normalize_path(root) else {
            return false;
        };
        if self.in_flight.contains(&root) {
            return false;
        }
        if force {
            return true;
        }
        let Some(previous) = self.projects.get(&root) else {
            return true;
        };
        let fresh = previous.status == LoadStatus::Ready
            && previous.error.is_none()
            && now.saturating_sub(previous.fetched_at) < WORKTREE_REFRESH_FRESHNESS_MS;
        !fresh
    }

    /// The start of a refresh: marks the root in flight and an idle project
    /// as loading. Call only after [`WorktreeList::should_refresh`].
    pub fn begin(&mut self, root: &str) {
        let Some(root) = normalize_path(root) else {
            return;
        };
        self.in_flight.insert(root.clone());
        let project = self.projects.entry(root).or_default();
        if project.status == LoadStatus::Idle {
            project.status = LoadStatus::Loading;
        }
    }

    /// The end of a refresh. `Ok` holds the discovered worktrees (empty for a
    /// folder that is not a repository). A failure keeps the last list and
    /// marks the project failed. Returns the list as stored on success.
    pub fn finish(
        &mut self,
        root: &str,
        result: Result<Vec<GitWorktree>, String>,
        now: u64,
    ) -> Option<Vec<GitWorktree>> {
        let root = normalize_path(root)?;
        self.in_flight.remove(&root);
        let current = self.projects.entry(root).or_default();
        match result {
            Ok(worktrees) => {
                let unchanged = same_worktrees(&current.worktrees, &worktrees);
                if unchanged && current.status == LoadStatus::Ready && current.error.is_none() {
                    // Keeps `fetched_at`, like the React early return.
                    return Some(current.worktrees.clone());
                }
                if !unchanged {
                    current.worktrees = worktrees;
                }
                current.status = LoadStatus::Ready;
                current.error = None;
                current.fetched_at = now;
                Some(current.worktrees.clone())
            }
            Err(message) => {
                current.status = LoadStatus::Failed;
                current.error = Some(message);
                None
            }
        }
    }

    /// `linkedWorktreesForProject`: not the primary, not prunable.
    pub fn linked_worktrees(&self, root: &str) -> Vec<GitWorktree> {
        self.project(root)
            .map(|p| linked_worktrees(&p.worktrees))
            .unwrap_or_default()
    }

    /// `resetForRuntimeSwitch` (tests only, as for [`Tasks::reset`]).
    #[cfg(test)]
    pub fn reset(&mut self) {
        self.projects.clear();
        self.in_flight.clear();
    }
}

/// The linked-worktree filter of `linkedWorktreesForProject`.
pub fn linked_worktrees(worktrees: &[GitWorktree]) -> Vec<GitWorktree> {
    worktrees
        .iter()
        .filter(|w| !w.is_primary && !w.prunable)
        .cloned()
        .collect()
}

/// The fetch inside `refreshProject`: a folder that is not a repository is a
/// successful empty list; any call error is the failure message.
pub fn fetch_worktrees(api: &impl GitApi, root: &str) -> Result<Vec<GitWorktree>, String> {
    let root =
        normalize_path(root).ok_or_else(|| "Failed to discover Git worktrees.".to_owned())?;
    let is_repository = api.git_check(&root).map_err(|e| client_message(&e))?;
    if !is_repository {
        return Ok(Vec::new());
    }
    api.git_worktrees(&root).map_err(|e| client_message(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_git::DiffQuery;
    use pc_git::RangeDiffQuery;
    use pc_git::model::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    // ---- helpers

    fn intent() -> WorktreeIntent {
        WorktreeIntent {
            project_root: "/repo".into(),
            source_directory: "/repo".into(),
            start_ref: "main".into(),
        }
    }

    fn fs(prompt: &str) -> FailedSend {
        FailedSend::new(prompt, &[])
    }

    fn started(begin: Begin) -> Run {
        match begin {
            Begin::Started(run) => run,
            other => panic!("expected a started run, got {other:?}"),
        }
    }

    fn receipt_for(run: &Run, path: &str) -> WorktreeReceipt {
        WorktreeReceipt {
            intent: run.intent.clone(),
            path: path.into(),
            branch: "pichamber/named-tree".into(),
        }
    }

    fn status(status: &str, phase: &str) -> GitWorktreeBootstrapStatus {
        GitWorktreeBootstrapStatus {
            status: status.into(),
            phase: Some(phase.into()),
            error: None,
            updated_at: None,
        }
    }

    fn created(bootstrap: GitWorktreeBootstrapStatus) -> GitWorktreeCreateResult {
        GitWorktreeCreateResult {
            head: "abc".into(),
            name: "named-tree".into(),
            branch: "pichamber/named-tree".into(),
            path: "/worktrees/named-tree".into(),
            directory_created: Some(true),
            bootstrap_status: bootstrap,
        }
    }

    /// Runs the whole task like the shell would: begin, worker, apply.
    fn drive(
        tasks: &mut Tasks,
        api: &Fake,
        task_id: Option<&str>,
        prompt: &str,
    ) -> Result<WorktreeReceipt, String> {
        let run = started(tasks.begin(
            task_id,
            &intent(),
            Some(FailedSend::new(prompt, &["src/a.ts".to_owned()])),
            1,
        ));
        let progress = RefCell::new(Vec::new());
        let result = {
            let mut hooks = Hooks {
                generate_name: Box::new(|_, _| Some("named-tree".into())),
                progress: Box::new(|p| progress.borrow_mut().push(p)),
                sleep: Box::new(|_| {}),
                is_stale: Box::new(|| false),
                refresh_project: Box::new(|| {}),
            };
            run_creation(api, &run.intent, prompt, &mut hooks)
        };
        for p in progress.into_inner() {
            tasks.apply_progress(&run, p, 2);
        }
        match &result {
            Ok(receipt) => {
                tasks.complete(&run, receipt, 3);
            }
            Err(message) => {
                tasks.fail(&run, message, 3);
            }
        }
        tasks.finish(&run);
        result
    }

    // ---- fake GitApi

    #[derive(Default)]
    struct Fake {
        validate: RefCell<Option<Result<GitWorktreeValidationResult, ClientError>>>,
        create: RefCell<Option<Result<GitWorktreeCreateResult, ClientError>>>,
        polls: RefCell<VecDeque<Result<GitWorktreeBootstrapStatus, ClientError>>>,
        poll_count: Cell<usize>,
        created_input: RefCell<Vec<GitWorktreeCreateInput>>,
        check: Cell<bool>,
        listed: RefCell<Option<Result<Vec<GitWorktree>, ClientError>>>,
        check_calls: Cell<usize>,
        list_calls: Cell<usize>,
    }

    impl Fake {
        fn ready() -> Self {
            let fake = Fake::default();
            *fake.create.borrow_mut() = Some(Ok(created(status("ready", "setup-ready"))));
            fake
        }
    }

    impl GitApi for Fake {
        fn git_check(&self, _: &str) -> Result<bool, ClientError> {
            self.check_calls.set(self.check_calls.get() + 1);
            Ok(self.check.get())
        }
        fn git_init(&self, _: &str) -> Result<GitInitResult, ClientError> {
            unimplemented!()
        }
        fn git_status(&self, _: &str, _: bool) -> Result<GitStatus, ClientError> {
            unimplemented!()
        }
        fn git_primary_root(&self, _: &str) -> Result<GitRoot, ClientError> {
            unimplemented!()
        }
        fn git_toplevel(&self, _: &str) -> Result<GitRoot, ClientError> {
            unimplemented!()
        }
        fn git_diff(&self, _: &str, _: &DiffQuery) -> Result<GitDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_range_diff(
            &self,
            _: &str,
            _: &RangeDiffQuery,
        ) -> Result<GitDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_file_diff(
            &self,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<GitFileDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_stage(&self, _: &str, _: &[&str]) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_unstage(&self, _: &str, _: &[&str]) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_revert_file(
            &self,
            _: &str,
            _: &str,
            _: RevertScope,
        ) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_apply_hunk(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: HunkAction,
        ) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_commit_summaries(
            &self,
            _: &str,
            _: &[&str],
        ) -> Result<GitCommitSummaries, ClientError> {
            unimplemented!()
        }
        fn git_worktrees(&self, _: &str) -> Result<Vec<GitWorktree>, ClientError> {
            self.list_calls.set(self.list_calls.get() + 1);
            self.listed.borrow().clone().unwrap_or(Ok(Vec::new()))
        }
        fn git_worktree_validate(
            &self,
            _: &str,
            _: &GitWorktreeCreateInput,
        ) -> Result<GitWorktreeValidationResult, ClientError> {
            self.validate
                .borrow()
                .clone()
                .unwrap_or(Ok(GitWorktreeValidationResult {
                    ok: true,
                    errors: Vec::new(),
                    resolved: None,
                }))
        }
        fn git_worktree_create(
            &self,
            _: &str,
            input: &GitWorktreeCreateInput,
        ) -> Result<GitWorktreeCreateResult, ClientError> {
            self.created_input.borrow_mut().push(input.clone());
            self.create.borrow().clone().expect("create result")
        }
        fn git_worktree_remove(
            &self,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_worktree_bootstrap_status(
            &self,
            _: &str,
        ) -> Result<GitWorktreeBootstrapStatus, ClientError> {
            self.poll_count.set(self.poll_count.get() + 1);
            self.polls
                .borrow_mut()
                .pop_front()
                .expect("unexpected extra poll")
        }
    }

    fn server_error(message: &str) -> ClientError {
        ClientError::Server {
            status: 500,
            code: None,
            message: Some(message.into()),
            reason: None,
            messages: None,
            retry_after: None,
            locked: false,
        }
    }

    // ---- worktreeName.test.ts

    #[test]
    fn normalizes_model_output_into_a_bounded_branch_safe_name() {
        assert_eq!(
            normalize_worktree_name("  Fix Auth Timeout!  "),
            "fix-auth-timeout"
        );
        assert_eq!(normalize_worktree_name(&"A".repeat(80)).len(), 48);
    }

    #[test]
    fn normalize_folds_accents_and_trims_trailing_dash_after_cut() {
        assert_eq!(
            normalize_worktree_name("Café Crème Brûlée"),
            "cafe-creme-brulee"
        );
        assert_eq!(normalize_worktree_name("e\u{0301}cole"), "ecole");
        assert_eq!(normalize_worktree_name("straße"), "stra-e");
        assert_eq!(normalize_worktree_name("naïve   façade"), "naive-facade");
        assert_eq!(normalize_worktree_name("日本語"), "");
        let cut = format!("{}-b", "a".repeat(47));
        assert_eq!(normalize_worktree_name(&cut), "a".repeat(47));
    }

    #[test]
    fn uses_a_model_response_only_when_it_is_already_a_valid_slug() {
        let name = derive_worktree_name("Fix the authentication timeout", "/repo", &|_, _| {
            Some("fix-auth-timeout".into())
        });
        assert_eq!(name.as_deref(), Some("fix-auth-timeout"));
        assert_eq!(
            read_generated_worktree_name("  fix-auth-timeout\n").as_deref(),
            Some("fix-auth-timeout")
        );
    }

    #[test]
    fn rejects_conversational_model_output_and_falls_back_to_the_prompt() {
        let name = derive_worktree_name("Fix the authentication timeout", "/repo", &|_, _| {
            Some("I'll start by exploring the authentication flow.".into())
        });
        assert_eq!(name.as_deref(), Some("fix-the-authentication-timeout"));
    }

    #[test]
    fn rejects_an_overlong_generated_slug_instead_of_truncating() {
        let name = derive_worktree_name("Fix the authentication timeout", "/repo", &|_, _| {
            Some("a".repeat(49))
        });
        assert_eq!(name.as_deref(), Some("fix-the-authentication-timeout"));
        assert_eq!(
            read_generated_worktree_name(&"a".repeat(48)).map(|s| s.len()),
            Some(48)
        );
        assert_eq!(read_generated_worktree_name(&"a".repeat(49)), None);
    }

    #[test]
    fn generated_name_must_match_the_slug_pattern() {
        for bad in ["", "  ", "-a", "a-", "a--b", "A-b", "a_b", "a b"] {
            assert_eq!(read_generated_worktree_name(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_failed_model_call_falls_back_to_the_prompt() {
        let name = derive_worktree_name("Fix login bug", "/repo", &|_, _| None);
        assert_eq!(name.as_deref(), Some("fix-login-bug"));
    }

    #[test]
    fn blank_prompt_or_directory_skips_the_model() {
        let calls = Cell::new(0);
        let generate = |_: &str, _: &str| {
            calls.set(calls.get() + 1);
            Some("model-name".to_owned())
        };
        assert_eq!(derive_worktree_name("   ", "/repo", &generate), None);
        assert_eq!(
            derive_worktree_name("Fix login", "", &generate).as_deref(),
            Some("fix-login")
        );
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn model_gets_the_trimmed_prompt_and_directory() {
        let seen = RefCell::new(None);
        derive_worktree_name("  Fix login  ", "/repo", &|p, d| {
            *seen.borrow_mut() = Some((p.to_owned(), d.to_owned()));
            None
        });
        assert_eq!(
            seen.into_inner(),
            Some(("Fix login".to_owned(), "/repo".to_owned()))
        );
    }

    #[test]
    fn derives_a_deterministic_fallback_without_retaining_the_whole_prompt() {
        assert_eq!(
            derive_local_worktree_name(
                "Fix authentication timeout when refreshing a very old access token in mobile clients"
            )
            .as_deref(),
            Some("fix-authentication-timeout-when-refreshing-a-ver")
        );
    }

    #[test]
    fn local_name_keeps_at_most_seven_words() {
        assert_eq!(
            derive_local_worktree_name("a b c d e f g h i").as_deref(),
            Some("a-b-c-d-e-f-g")
        );
    }

    #[test]
    fn returns_none_when_no_safe_name_can_be_derived() {
        assert_eq!(derive_local_worktree_name("---"), None);
        assert_eq!(derive_local_worktree_name("   "), None);
    }

    // ---- keys and matching

    #[test]
    fn normalizes_intent_paths_when_looking_up_entries() {
        let slashed = WorktreeIntent {
            project_root: "/repo/".into(),
            source_directory: "/repo/".into(),
            start_ref: "main".into(),
        };
        let key = worktree_creation_key(Some(&slashed));
        assert_eq!(key, worktree_creation_key(Some(&intent())));
        assert!(key.is_some());
        assert_eq!(worktree_creation_key(None), None);
    }

    #[test]
    fn key_differs_by_directory_and_ref() {
        let mut other = intent();
        other.source_directory = "/repo/other".into();
        assert_ne!(
            worktree_creation_key(Some(&other)),
            worktree_creation_key(Some(&intent()))
        );
        other = intent();
        other.start_ref = "dev".into();
        assert_ne!(
            worktree_creation_key(Some(&other)),
            worktree_creation_key(Some(&intent()))
        );
    }

    #[test]
    fn intent_matching() {
        let mut other = intent();
        other.project_root = "/repo/".into();
        assert!(intent_matches(Some(&intent()), Some(&other)));
        other.start_ref = "dev".into();
        assert!(!intent_matches(Some(&intent()), Some(&other)));
        assert!(!intent_matches(Some(&intent()), None));
        assert!(!intent_matches(None, None));
    }

    // ---- useWorktreeCreationStore.test.ts

    #[test]
    fn stores_a_receipt_after_bootstrap_becomes_setup_ready() {
        let mut tasks = Tasks::default();
        let receipt = drive(&mut tasks, &Fake::ready(), None, "named tree").unwrap();
        let entry = tasks.get_entry(Some(&intent())).unwrap();
        assert_eq!(receipt.path, "/worktrees/named-tree");
        assert_eq!(receipt.branch, "pichamber/named-tree");
        assert!(entry.state.is_none());
        assert_eq!(entry.receipt.as_ref(), Some(&receipt));
    }

    #[test]
    fn polls_pending_bootstrap_until_setup_ready() {
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Ok(created(status("pending", "directory-created"))));
        api.polls.borrow_mut().extend([
            Ok(status("pending", "git-ready")),
            Ok(status("ready", "setup-ready")),
        ]);
        let phases = RefCell::new(Vec::new());
        let sleeps = RefCell::new(Vec::new());
        let mut hooks = Hooks {
            generate_name: Box::new(|_, _| None),
            progress: Box::new(|p| phases.borrow_mut().push(p)),
            sleep: Box::new(|d| sleeps.borrow_mut().push(d)),
            is_stale: Box::new(|| false),
            refresh_project: Box::new(|| {}),
        };
        let receipt = run_creation(&api, &intent(), "named tree", &mut hooks).unwrap();
        drop(hooks);
        assert_eq!(api.poll_count.get(), 2);
        assert_eq!(receipt.path, "/worktrees/named-tree");
        let labels: Vec<_> = phases
            .borrow()
            .iter()
            .filter_map(|p| match p {
                Progress::State(s) => Some(s.label.clone()),
                Progress::Created { .. } => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                "Creating worktree...",
                "Checking out files...",
                "Setting up project..."
            ]
        );
        assert!(phases.borrow().contains(&Progress::Created {
            path: "/worktrees/named-tree".into(),
            branch: "pichamber/named-tree".into()
        }));
        assert_eq!(*sleeps.borrow(), [BOOTSTRAP_POLL, BOOTSTRAP_POLL]);
    }

    #[test]
    fn coalesces_concurrent_requests_for_the_same_intent() {
        let mut tasks = Tasks::default();
        let first = started(tasks.begin(None, &intent(), None, 1));
        let second = tasks.begin(None, &intent(), None, 2);
        assert_eq!(
            second,
            Begin::Coalesced {
                key: first.key.clone()
            }
        );
        assert_eq!(tasks.active_entries().len(), 1);
        tasks.finish(&first);
        assert!(matches!(
            tasks.begin(None, &intent(), None, 3),
            Begin::Started(_)
        ));
    }

    #[test]
    fn tracks_separate_draft_tasks_for_the_same_intent() {
        let mut tasks = Tasks::default();
        let a = started(tasks.begin(Some("draft-1"), &intent(), None, 1));
        let b = started(tasks.begin(Some("draft-2"), &intent(), None, 1));
        tasks.complete(&a, &receipt_for(&a, "/worktrees/named-tree-1"), 2);
        tasks.complete(&b, &receipt_for(&b, "/worktrees/named-tree-2"), 2);
        let path = |key| {
            tasks
                .get_entry_by_key(key)
                .and_then(|e| e.receipt.as_ref())
                .map(|r| r.path.clone())
        };
        assert_eq!(path("draft-1").as_deref(), Some("/worktrees/named-tree-1"));
        assert_eq!(path("draft-2").as_deref(), Some("/worktrees/named-tree-2"));
    }

    #[test]
    fn marks_a_completed_task_notification_once_without_removing_its_receipt() {
        let mut tasks = Tasks::default();
        drive(
            &mut tasks,
            &Fake::ready(),
            Some("draft-notification"),
            "named tree",
        )
        .unwrap();
        assert!(
            !tasks
                .get_entry_by_key("draft-notification")
                .unwrap()
                .notification_sent
        );
        tasks.mark_notification_sent("draft-notification", 10);
        let after_first = tasks
            .get_entry_by_key("draft-notification")
            .unwrap()
            .updated_at;
        tasks.mark_notification_sent("draft-notification", 20);
        let after = tasks.get_entry_by_key("draft-notification").unwrap();
        assert!(after.notification_sent);
        assert_eq!(after.updated_at, after_first);
        assert_eq!(
            after.receipt.as_ref().unwrap().path,
            "/worktrees/named-tree"
        );
        tasks.mark_notification_sent("missing", 30);
        assert!(tasks.get_entry_by_key("missing").is_none());
    }

    #[test]
    fn keeps_the_receipt_when_project_refresh_is_best_effort() {
        // The refresh hook has no result: a failing refresh cannot fail the run.
        let api = Fake::ready();
        let refreshed = Cell::new(0);
        let mut hooks = Hooks {
            generate_name: Box::new(|_, _| None),
            progress: Box::new(|_| {}),
            sleep: Box::new(|_| {}),
            is_stale: Box::new(|| false),
            refresh_project: Box::new(|| refreshed.set(refreshed.get() + 1)),
        };
        let receipt = run_creation(&api, &intent(), "named tree", &mut hooks).unwrap();
        drop(hooks);
        assert_eq!(receipt.path, "/worktrees/named-tree");
        assert_eq!(refreshed.get(), 1);
    }

    #[test]
    fn records_failure_without_clearing_an_unrelated_intent() {
        let mut tasks = Tasks::default();
        let mut other = intent();
        other.source_directory = "/repo/other".into();
        other.start_ref = "dev".into();
        let run = started(tasks.begin(None, &other, None, 1));
        tasks.complete(&run, &receipt_for(&run, "/worktrees/named-tree"), 2);
        tasks.finish(&run);

        let api = Fake::default();
        *api.create.borrow_mut() = Some(Err(server_error("disk full")));
        assert_eq!(
            drive(&mut tasks, &api, None, "named tree"),
            Err("disk full".into())
        );

        let failed = tasks.get_entry(Some(&intent())).unwrap();
        let state = failed.state.as_ref().unwrap();
        assert_eq!(state.phase, Phase::Failed);
        assert_eq!(state.label, "Worktree creation failed");
        assert_eq!(state.error.as_deref(), Some("disk full"));
        assert_eq!(
            tasks
                .get_entry(Some(&other))
                .unwrap()
                .receipt
                .as_ref()
                .unwrap()
                .path,
            "/worktrees/named-tree"
        );
    }

    #[test]
    fn a_stale_run_does_not_overwrite_a_newer_entry_after_reset() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(Some("t"), &intent(), None, 1));
        assert_eq!(tasks.active_entries().len(), 1);
        tasks.reset();
        assert!(tasks.is_empty());
        assert!(tasks.is_stale(&run));
        assert!(!tasks.complete(&run, &receipt_for(&run, "/w"), 2));
        assert!(!tasks.fail(&run, "boom", 2));
        tasks.apply_progress(
            &run,
            Progress::State(CreationState::new(
                Phase::SettingUp,
                "Setting up project...",
            )),
            2,
        );
        assert!(tasks.is_empty());
        // A fresh run on the same key owns it; the old run's finish is a no-op.
        let newer = started(tasks.begin(Some("t"), &intent(), None, 3));
        tasks.finish(&run);
        assert!(!tasks.is_stale(&newer));
        assert!(matches!(
            tasks.begin(Some("t"), &intent(), None, 4),
            Begin::Coalesced { .. }
        ));
    }

    #[test]
    fn clearing_an_entry_makes_its_run_stale() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(Some("t"), &intent(), None, 1));
        tasks.clear_entry("t");
        assert!(tasks.is_stale(&run));
        assert!(tasks.get_entry_by_key("t").is_none());
        tasks.clear_entry("t");
    }

    #[test]
    fn begin_enters_naming() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(None, &intent(), None, 5));
        let entry = tasks.get_entry_by_key(&run.key).unwrap();
        assert_eq!(
            entry.state.as_ref().unwrap(),
            &CreationState::new(Phase::Naming, "Naming worktree...")
        );
        assert_eq!((entry.started_at, entry.updated_at), (5, 5));
        assert_eq!(tasks.active_entries().len(), 1);
    }

    #[test]
    fn failed_entries_are_not_active_and_dismiss_removes_only_failed() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(Some("t"), &intent(), None, 1));
        tasks.dismiss_failed("t");
        assert!(tasks.get_entry_by_key("t").is_some());
        assert!(tasks.fail(&run, "disk full", 2));
        assert!(tasks.active_entries().is_empty());
        tasks.dismiss_failed("t");
        assert!(tasks.get_entry_by_key("t").is_none());
        assert!(tasks.is_stale(&run));
    }

    #[test]
    fn superseded_failures_are_not_recorded() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(Some("t"), &intent(), None, 1));
        assert!(!tasks.fail(&run, WORKTREE_CREATION_SUPERSEDED, 2));
        assert_eq!(
            tasks
                .get_entry_by_key("t")
                .unwrap()
                .state
                .as_ref()
                .unwrap()
                .phase,
            Phase::Naming
        );
    }

    #[test]
    fn a_failure_after_created_keeps_path_and_notification() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(Some("t"), &intent(), None, 1));
        tasks.apply_progress(
            &run,
            Progress::Created {
                path: "/w".into(),
                branch: "b".into(),
            },
            2,
        );
        tasks.mark_notification_sent("t", 3);
        assert!(tasks.fail(&run, "setup broke", 4));
        let entry = tasks.get_entry_by_key("t").unwrap();
        assert_eq!(entry.path.as_deref(), Some("/w"));
        assert_eq!(entry.branch.as_deref(), Some("b"));
        assert!(entry.notification_sent);
        assert_eq!(entry.started_at, 1);
        assert!(entry.receipt.is_none());
    }

    // ---- useWorktreeCreationFailedSend.test.ts

    fn fail_task(tasks: &mut Tasks, task_id: &str, prompt: &str) -> Run {
        let run = started(tasks.begin(
            Some(task_id),
            &intent(),
            Some(FailedSend::new(prompt, &["src/a.ts".to_owned()])),
            1,
        ));
        assert!(tasks.fail(&run, "disk full", 2));
        tasks.finish(&run);
        run
    }

    fn succeed_task(tasks: &mut Tasks, task_id: &str, prompt: &str, path: &str) -> Run {
        let run = started(tasks.begin(
            Some(task_id),
            &intent(),
            Some(FailedSend::new(prompt, &[])),
            1,
        ));
        assert!(tasks.complete(&run, &receipt_for(&run, path), 2));
        tasks.finish(&run);
        run
    }

    fn snapshot(tasks: &Tasks, key: &str) -> FailedSend {
        tasks
            .get_entry_by_key(key)
            .unwrap()
            .failed_send
            .clone()
            .unwrap()
    }

    #[test]
    fn a_failed_background_creation_retains_the_prompt_and_mentions() {
        let mut tasks = Tasks::default();
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Err(server_error("disk full")));
        assert!(drive(&mut tasks, &api, Some("t"), "fix the flaky test @src/a.ts").is_err());
        let entry = tasks.get_entry_by_key("t").unwrap();
        assert_eq!(entry.state.as_ref().unwrap().phase, Phase::Failed);
        let kept = entry.failed_send.as_ref().unwrap();
        assert_eq!(kept.prompt, "fix the flaky test @src/a.ts");
        assert_eq!(kept.confirmed_mentions, ["src/a.ts"]);
    }

    #[test]
    fn failed_send_deduplicates_mentions_in_order() {
        let f = FailedSend::new(
            "p",
            &[
                "b".to_owned(),
                "a".to_owned(),
                "b".to_owned(),
                "a".to_owned(),
            ],
        );
        assert_eq!(f.confirmed_mentions, ["b", "a"]);
    }

    #[test]
    fn clears_stale_failed_send_when_a_failed_entry_retries_into_naming() {
        let mut tasks = Tasks::default();
        fail_task(&mut tasks, "t", "old prompt");
        let old = snapshot(&tasks, "t");
        assert_eq!(old.prompt, "old prompt");

        let retry = started(tasks.begin(Some("t"), &intent(), Some(fs("new prompt")), 3));
        let live = tasks.get_entry_by_key("t").unwrap();
        assert_ne!(live.state.as_ref().unwrap().phase, Phase::Failed);
        assert!(live.failed_send.is_none());
        assert!(!tasks.consume_failed_send("t", &old));
        assert!(tasks.get_entry_by_key("t").is_some());

        assert!(tasks.complete(&retry, &receipt_for(&retry, "/worktrees/named-tree"), 4));
        let done = tasks.get_entry_by_key("t").unwrap();
        assert_eq!(done.receipt.as_ref().unwrap().path, "/worktrees/named-tree");
        assert_eq!(done.failed_send.as_ref().unwrap().prompt, "new prompt");
    }

    #[test]
    fn guarded_consume_deletes_only_the_same_failed_payload_it_read() {
        let mut tasks = Tasks::default();
        fail_task(&mut tasks, "t", "same text");
        let expected = snapshot(&tasks, "t");
        // Same text, different identity.
        assert!(
            !tasks
                .consume_failed_send("t", &FailedSend::new("same text", &["src/a.ts".to_owned()]))
        );
        assert_eq!(snapshot(&tasks, "t"), expected);
        assert!(tasks.consume_failed_send("t", &expected));
        assert!(tasks.get_entry_by_key("t").is_none());
        assert!(!tasks.consume_failed_send("t", &expected));
    }

    #[test]
    fn a_newer_failure_supersedes_the_old_payload() {
        let mut tasks = Tasks::default();
        fail_task(&mut tasks, "t", "old prompt");
        let old = snapshot(&tasks, "t");
        fail_task(&mut tasks, "t", "new prompt");
        assert_eq!(snapshot(&tasks, "t").prompt, "new prompt");
        assert!(!tasks.consume_failed_send("t", &old));
        assert_eq!(snapshot(&tasks, "t").prompt, "new prompt");
        let new = snapshot(&tasks, "t");
        assert!(tasks.consume_failed_send("t", &new));
    }

    #[test]
    fn a_newer_completed_receipt_survives_a_stale_failed_consume() {
        let mut tasks = Tasks::default();
        fail_task(&mut tasks, "t", "old prompt");
        let old = snapshot(&tasks, "t");
        // Retry without a snapshot, as React's `retry` call does.
        let run = started(tasks.begin(Some("t"), &intent(), None, 3));
        assert!(tasks.complete(&run, &receipt_for(&run, "/worktrees/named-tree"), 4));
        let done = tasks.get_entry_by_key("t").unwrap();
        assert_eq!(done.receipt.as_ref().unwrap().path, "/worktrees/named-tree");
        assert!(done.failed_send.is_none());
        assert!(!tasks.consume_failed_send("t", &old));
        assert!(tasks.get_entry_by_key("t").unwrap().receipt.is_some());
    }

    #[test]
    fn a_successful_receipt_retains_the_task_snapshot_while_dispatch_is_pending() {
        let mut tasks = Tasks::default();
        let api = Fake::ready();
        let receipt = drive(&mut tasks, &api, Some("t"), "ship the worktree prompt").unwrap();
        assert_eq!(receipt.path, "/worktrees/named-tree");
        let entry = tasks.get_entry_by_key("t").unwrap();
        assert!(entry.state.is_none());
        let kept = entry.failed_send.as_ref().unwrap();
        assert_eq!(kept.prompt, "ship the worktree prompt");
        assert_eq!(kept.confirmed_mentions, ["src/a.ts"]);
    }

    #[test]
    fn prompt_acceptance_consumes_only_the_exact_receipt_generation() {
        let mut tasks = Tasks::default();
        succeed_task(&mut tasks, "t", "accepted prompt", "/worktrees/named-tree");
        let expected = snapshot(&tasks, "t");
        assert!(!tasks.mark_prompt_succeeded("t", &fs("accepted prompt")));
        assert!(tasks.mark_prompt_succeeded("t", &expected));
        assert!(tasks.get_entry_by_key("t").is_none());
        assert!(!tasks.mark_prompt_succeeded("t", &expected));
    }

    #[test]
    fn prompt_acceptance_requires_a_receipt() {
        let mut tasks = Tasks::default();
        fail_task(&mut tasks, "t", "p");
        let expected = snapshot(&tasks, "t");
        assert!(!tasks.mark_prompt_succeeded("t", &expected));
        assert!(!tasks.mark_prompt_failed("t", &expected, "x", 9));
        assert!(tasks.get_entry_by_key("t").is_some());
    }

    #[test]
    fn post_receipt_prompt_failure_exposes_failed_send_recovery() {
        let mut tasks = Tasks::default();
        succeed_task(&mut tasks, "t", "failing prompt", "/worktrees/named-tree");
        let expected = snapshot(&tasks, "t");
        assert!(tasks.mark_prompt_failed("t", &expected, "Prompt failed to send.", 7));
        let failed = tasks.get_entry_by_key("t").unwrap();
        let state = failed.state.as_ref().unwrap();
        assert_eq!(state.phase, Phase::Failed);
        assert_eq!(state.label, "Prompt failed to send");
        assert_eq!(state.error.as_deref(), Some("Prompt failed to send."));
        assert_eq!(
            failed.receipt.as_ref().unwrap().path,
            "/worktrees/named-tree"
        );
        assert_eq!(failed.failed_send.as_ref(), Some(&expected));
        assert_eq!(failed.updated_at, 7);
        assert!(tasks.consume_failed_send("t", &expected));
        assert!(tasks.get_entry_by_key("t").is_none());
    }

    #[test]
    fn a_late_prompt_success_cannot_clear_a_newer_generation() {
        let mut tasks = Tasks::default();
        succeed_task(&mut tasks, "t", "old prompt", "/worktrees/old");
        let stale = snapshot(&tasks, "t");
        succeed_task(&mut tasks, "t", "new prompt", "/worktrees/new");
        assert_eq!(snapshot(&tasks, "t").prompt, "new prompt");
        assert!(!tasks.mark_prompt_succeeded("t", &stale));
        let entry = tasks.get_entry_by_key("t").unwrap();
        assert_eq!(entry.failed_send.as_ref().unwrap().prompt, "new prompt");
        assert_eq!(entry.receipt.as_ref().unwrap().path, "/worktrees/new");
        let current = snapshot(&tasks, "t");
        assert!(tasks.mark_prompt_succeeded("t", &current));
        assert!(tasks.get_entry_by_key("t").is_none());
    }

    #[test]
    fn a_late_prompt_failure_cannot_overwrite_a_newer_generation() {
        let mut tasks = Tasks::default();
        succeed_task(&mut tasks, "t", "old prompt", "/worktrees/old");
        let stale = snapshot(&tasks, "t");
        succeed_task(&mut tasks, "t", "new prompt", "/worktrees/new");
        assert!(!tasks.mark_prompt_failed("t", &stale, "stale failure", 9));
        let current = tasks.get_entry_by_key("t").unwrap();
        assert!(current.state.is_none());
        assert_eq!(current.failed_send.as_ref().unwrap().prompt, "new prompt");
        assert_eq!(current.receipt.as_ref().unwrap().path, "/worktrees/new");
    }

    // ---- run_creation

    fn collect_hooks<'a>(
        progress: &'a RefCell<Vec<Progress>>,
        refreshes: &'a Cell<usize>,
        stale: &'a dyn Fn() -> bool,
    ) -> Hooks<'a> {
        Hooks {
            generate_name: Box::new(|_, _| Some("named-tree".into())),
            progress: Box::new(|p| progress.borrow_mut().push(p)),
            sleep: Box::new(|_| {}),
            is_stale: Box::new(stale),
            refresh_project: Box::new(|| refreshes.set(refreshes.get() + 1)),
        }
    }

    #[test]
    fn run_sends_the_new_mode_input_with_the_generated_name() {
        let api = Fake::ready();
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        run_creation(&api, &intent(), "named tree", &mut hooks).unwrap();
        assert_eq!(
            *api.created_input.borrow(),
            [GitWorktreeCreateInput::New {
                start_ref: "main".into(),
                worktree_name: Some("named-tree".into()),
                branch_name: None,
                return_after_directory_created: Some(true),
            }]
        );
        assert_eq!(refreshes.get(), 1);
        assert_eq!(api.poll_count.get(), 0);
    }

    #[test]
    fn run_falls_back_to_the_local_name_when_the_model_misses() {
        let api = Fake::ready();
        let progress = RefCell::new(Vec::new());
        let refreshes = Cell::new(0);
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        hooks.generate_name = Box::new(|_, _| Some("Sure! Here is a name.".into()));
        run_creation(&api, &intent(), "Fix the login bug", &mut hooks).unwrap();
        let input = api.created_input.borrow()[0].clone();
        assert!(matches!(
            input,
            GitWorktreeCreateInput::New { worktree_name: Some(ref n), .. } if n == "fix-the-login-bug"
        ));
    }

    #[test]
    fn run_omits_the_name_when_none_can_be_derived() {
        let api = Fake::ready();
        let progress = RefCell::new(Vec::new());
        let refreshes = Cell::new(0);
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        hooks.generate_name = Box::new(|_, _| None);
        run_creation(&api, &intent(), "!!!", &mut hooks).unwrap();
        assert!(matches!(
            api.created_input.borrow()[0],
            GitWorktreeCreateInput::New {
                worktree_name: None,
                ..
            }
        ));
    }

    #[test]
    fn run_create_failure_refreshes_and_reports_the_server_message() {
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Err(server_error("disk full")));
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err("disk full".into())
        );
        assert_eq!(refreshes.get(), 1);
        assert_eq!(
            progress.borrow().as_slice(),
            [Progress::State(CreationState::new(
                Phase::Creating,
                "Creating worktree..."
            ))]
        );
    }

    #[test]
    fn run_non_server_errors_use_their_display_text() {
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Err(ClientError::Timeout));
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err("request timed out".into())
        );
    }

    #[test]
    fn run_validation_errors_are_joined_without_creating() {
        let api = Fake::ready();
        *api.validate.borrow_mut() = Some(Ok(GitWorktreeValidationResult {
            ok: false,
            errors: vec![
                GitWorktreeValidationError {
                    code: "A".into(),
                    message: "Branch exists.".into(),
                },
                GitWorktreeValidationError {
                    code: "B".into(),
                    message: String::new(),
                },
                GitWorktreeValidationError {
                    code: "C".into(),
                    message: "Bad ref.".into(),
                },
            ],
            resolved: None,
        }));
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err("Branch exists.\nBad ref.".into())
        );
        assert!(api.created_input.borrow().is_empty());
        assert!(progress.borrow().is_empty());

        *api.validate.borrow_mut() = Some(Ok(GitWorktreeValidationResult {
            ok: false,
            errors: Vec::new(),
            resolved: None,
        }));
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err("The worktree request is invalid.".into())
        );
    }

    #[test]
    fn run_bootstrap_failure_uses_the_server_error() {
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Ok(created(status("pending", "directory-created"))));
        let mut failed = status("failed", "git-ready");
        failed.error = Some(Some("hook exited 1".into()));
        api.polls.borrow_mut().push_back(Ok(failed));
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err("hook exited 1".into())
        );
        assert_eq!(refreshes.get(), 1);
    }

    #[test]
    fn run_bootstrap_without_message_or_setup_ready_phase_fails_generically() {
        for (st, ph, err) in [
            ("failed", "git-ready", None),
            ("failed", "git-ready", Some(Some(String::new()))),
            ("ready", "git-ready", None),
        ] {
            let api = Fake::default();
            let mut bootstrap = status(st, ph);
            bootstrap.error = err;
            *api.create.borrow_mut() = Some(Ok(created(bootstrap)));
            let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
            let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
            assert_eq!(
                run_creation(&api, &intent(), "p", &mut hooks),
                Err("Worktree setup failed.".into())
            );
        }
    }

    #[test]
    fn run_a_failed_poll_fails_the_run_and_there_is_no_poll_limit() {
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Ok(created(status("pending", "directory-created"))));
        for _ in 0..50 {
            api.polls
                .borrow_mut()
                .push_back(Ok(status("pending", "git-ready")));
        }
        api.polls
            .borrow_mut()
            .push_back(Err(ClientError::Network("reset".into())));
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| false);
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err("network error: reset".into())
        );
        assert_eq!(api.poll_count.get(), 51);
        assert_eq!(refreshes.get(), 1);
    }

    #[test]
    fn run_stale_before_create_is_superseded_and_does_not_refresh() {
        let api = Fake::ready();
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &|| true);
        assert_eq!(
            run_creation(&api, &intent(), "p", &mut hooks),
            Err(WORKTREE_CREATION_SUPERSEDED.into())
        );
        assert!(api.created_input.borrow().is_empty());
        assert_eq!(refreshes.get(), 0);
    }

    #[test]
    fn run_going_stale_after_create_returns_the_receipt_and_stops_polling() {
        let api = Fake::default();
        *api.create.borrow_mut() = Some(Ok(created(status("pending", "directory-created"))));
        let checks = Cell::new(0);
        let stale = || {
            checks.set(checks.get() + 1);
            // Fresh for the two pre-create checks, stale from then on.
            checks.get() > 2
        };
        let (progress, refreshes) = (RefCell::new(Vec::new()), Cell::new(0));
        let mut hooks = collect_hooks(&progress, &refreshes, &stale);
        let receipt = run_creation(&api, &intent(), "p", &mut hooks).unwrap();
        assert_eq!(receipt.path, "/worktrees/named-tree");
        assert_eq!(api.poll_count.get(), 0);
        assert_eq!(refreshes.get(), 0);
        assert!(
            !progress
                .borrow()
                .iter()
                .any(|p| matches!(p, Progress::Created { .. }))
        );
    }

    #[test]
    fn run_a_superseded_task_end_to_end_leaves_no_entry() {
        let mut tasks = Tasks::default();
        let run = started(tasks.begin(Some("t"), &intent(), None, 1));
        tasks.reset();
        let api = Fake::ready();
        let progress = RefCell::new(Vec::new());
        let refreshes = Cell::new(0);
        let stale = || tasks.is_stale(&run);
        let mut hooks = collect_hooks(&progress, &refreshes, &stale);
        let result = run_creation(&api, &run.intent, "p", &mut hooks);
        drop(hooks);
        assert_eq!(result, Err(WORKTREE_CREATION_SUPERSEDED.into()));
        assert!(!tasks.fail(&run, WORKTREE_CREATION_SUPERSEDED, 2));
        assert!(tasks.is_empty());
    }

    // ---- useWorktreeStore.test.ts

    fn wt(path: &str, primary: bool, prunable: bool) -> GitWorktree {
        GitWorktree {
            head: "a".into(),
            name: path.rsplit('/').next().unwrap().into(),
            branch: Some("main".into()),
            path: path.into(),
            is_primary: primary,
            detached: false,
            locked: false,
            prunable,
        }
    }

    fn worktrees() -> Vec<GitWorktree> {
        vec![
            wt("/repo", true, false),
            wt("/worktrees/task", false, false),
        ]
    }

    fn refresh(list: &mut WorktreeList, api: &Fake, root: &str, force: bool, now: u64) {
        if !list.should_refresh(root, force, now) {
            return;
        }
        list.begin(root);
        let result = fetch_worktrees(api, root);
        list.finish(root, result, now);
    }

    fn repo_api() -> Fake {
        let api = Fake::default();
        api.check.set(true);
        *api.listed.borrow_mut() = Some(Ok(worktrees()));
        api
    }

    #[test]
    fn discovers_worktrees_and_exposes_only_valid_linked_entries() {
        let mut list = WorktreeList::default();
        refresh(&mut list, &repo_api(), "/repo", false, 0);
        assert_eq!(list.linked_worktrees("/repo"), vec![worktrees()[1].clone()]);
        assert_eq!(list.project("/repo").unwrap().status, LoadStatus::Ready);
        assert_eq!(list.linked_worktrees("/unknown"), Vec::new());
    }

    #[test]
    fn linked_filter_drops_primary_and_prunable() {
        let all = vec![
            wt("/repo", true, false),
            wt("/w/a", false, false),
            wt("/w/b", false, true),
        ];
        assert_eq!(linked_worktrees(&all), vec![all[1].clone()]);
    }

    #[test]
    fn preserves_the_previous_authoritative_list_when_refresh_fails() {
        let mut list = WorktreeList::default();
        refresh(&mut list, &repo_api(), "/repo", false, 0);
        let failing = repo_api();
        *failing.listed.borrow_mut() = Some(Err(server_error("offline")));
        refresh(&mut list, &failing, "/repo", true, 1);
        let state = list.project("/repo").unwrap();
        assert_eq!(state.status, LoadStatus::Failed);
        assert_eq!(state.error.as_deref(), Some("offline"));
        assert_eq!(state.worktrees, worktrees());
    }

    #[test]
    fn records_a_successful_empty_result_for_a_non_repository() {
        let mut list = WorktreeList::default();
        let api = Fake::default();
        refresh(&mut list, &api, "/plain", false, 0);
        let state = list.project("/plain").unwrap();
        assert_eq!(state.status, LoadStatus::Ready);
        assert!(state.worktrees.is_empty());
        assert_eq!(api.list_calls.get(), 0);
    }

    #[test]
    fn skips_the_network_inside_the_freshness_window() {
        let mut list = WorktreeList::default();
        let api = repo_api();
        refresh(&mut list, &api, "/repo", false, 0);
        refresh(
            &mut list,
            &api,
            "/repo",
            false,
            WORKTREE_REFRESH_FRESHNESS_MS - 1,
        );
        assert_eq!((api.check_calls.get(), api.list_calls.get()), (1, 1));
    }

    #[test]
    fn force_bypasses_the_freshness_window() {
        let mut list = WorktreeList::default();
        let api = repo_api();
        refresh(&mut list, &api, "/repo", false, 0);
        refresh(&mut list, &api, "/repo", true, 1);
        assert_eq!(api.list_calls.get(), 2);
    }

    #[test]
    fn stale_successes_refetch_after_the_freshness_window() {
        let mut list = WorktreeList::default();
        let api = repo_api();
        refresh(&mut list, &api, "/repo", false, 0);
        refresh(
            &mut list,
            &api,
            "/repo",
            false,
            WORKTREE_REFRESH_FRESHNESS_MS + 1,
        );
        assert_eq!(api.list_calls.get(), 2);
    }

    #[test]
    fn failed_refreshes_never_count_as_fresh() {
        let mut list = WorktreeList::default();
        let flapping = repo_api();
        *flapping.listed.borrow_mut() = Some(Err(server_error("offline")));
        refresh(&mut list, &flapping, "/repo", false, 0);
        assert_eq!(list.project("/repo").unwrap().status, LoadStatus::Failed);
        assert!(list.should_refresh("/repo", false, 1));
        refresh(&mut list, &repo_api(), "/repo", false, 1);
        let state = list.project("/repo").unwrap();
        assert_eq!(state.status, LoadStatus::Ready);
        assert_eq!(state.error, None);
    }

    #[test]
    fn list_keys_normalize_the_root_and_ignore_blank_roots() {
        let mut list = WorktreeList::default();
        refresh(&mut list, &repo_api(), "/repo/", false, 0);
        assert!(list.project("/repo").is_some());
        assert!(!list.should_refresh("  ", true, 0));
        assert!(list.project("  ").is_none());
    }

    #[test]
    fn an_in_flight_refresh_blocks_another_even_when_forced() {
        let mut list = WorktreeList::default();
        assert!(list.should_refresh("/repo", false, 0));
        list.begin("/repo");
        assert_eq!(list.project("/repo").unwrap().status, LoadStatus::Loading);
        assert!(!list.should_refresh("/repo", true, 0));
        list.finish("/repo", Ok(worktrees()), 1);
        assert!(list.should_refresh("/repo", true, 1));
    }

    #[test]
    fn unchanged_topology_keeps_the_stored_list_and_fetch_time() {
        let mut list = WorktreeList::default();
        refresh(&mut list, &repo_api(), "/repo", false, 0);
        refresh(&mut list, &repo_api(), "/repo", true, 10_000);
        assert_eq!(list.project("/repo").unwrap().fetched_at, 0);
        let mut moved = worktrees();
        moved[1].head = "z".into();
        assert!(!same_worktrees(&worktrees(), &moved));
        assert!(same_worktrees(&worktrees(), &worktrees()));
        list.begin("/repo");
        list.finish("/repo", Ok(moved.clone()), 20_000);
        let state = list.project("/repo").unwrap();
        assert_eq!(state.worktrees, moved);
        assert_eq!(state.fetched_at, 20_000);
    }

    #[test]
    fn a_failed_project_with_unchanged_topology_turns_ready_again() {
        let mut list = WorktreeList::default();
        refresh(&mut list, &repo_api(), "/repo", false, 0);
        let failing = repo_api();
        *failing.listed.borrow_mut() = Some(Err(server_error("offline")));
        refresh(&mut list, &failing, "/repo", true, 1);
        refresh(&mut list, &repo_api(), "/repo", true, 2);
        let state = list.project("/repo").unwrap();
        assert_eq!(
            (state.status, state.error.as_deref(), state.fetched_at),
            (LoadStatus::Ready, None, 2)
        );
    }

    #[test]
    fn reset_clears_projects_and_in_flight() {
        let mut list = WorktreeList::default();
        list.begin("/repo");
        list.reset();
        assert!(list.project("/repo").is_none());
        assert!(list.should_refresh("/repo", false, 0));
    }
}
