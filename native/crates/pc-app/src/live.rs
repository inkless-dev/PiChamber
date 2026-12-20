//! The live connection: `pc-client` transport feeding the `pc-sync` store.
//!
//! Threads never touch UI state. HTTP calls run on `Workers` and land in the inbox as `Reply`s;
//! the SSE supervisor pushes events into the same inbox. The inbox waker pings the UI thread,
//! which drains a bounded slice per frame (`DRAIN_VISIBLE`) in `Shell::render` and asks for
//! another frame while items remain, so a burst never blocks a frame.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use pc_client::SendError;
use pc_client::{
    ClientError, Drained, EventStream, HttpClient, Inbox, Item, LinkStatus, ResumePoint, Secret,
    StreamConfig, Waker, Workers,
};
use pc_protocol::enums::ThinkingLevel;
use pc_protocol::model::{ModelRef, Provider};
use pc_protocol::rest::{
    PromptResult, ProviderListResponse, RuntimeHealth, SessionDetailResponse, SessionListResponse,
};
use pc_protocol::server::UiSettings;
use pc_sync::{Changes, Hydration, LoadError, SendOutcome, SendRefused, SendRequest, Store};

use crate::model::{NeedingInput, Project, SessionRow, ShellModel};

/// Results of HTTP calls, delivered through the inbox.
/// A session operation in flight, with the ticket its result settles.
#[derive(Debug)]
pub enum SessionOp {
    Rename(pc_sync::RenameTicket),
    Archive(pc_sync::ArchiveTicket),
    Delete(pc_sync::DeleteTicket),
}

/// An attachment upload's progress or end.
#[derive(Debug)]
pub enum UploadEvent {
    Progress { sent: u64, total: u64 },
    Done(Result<pc_protocol::composer::UploadedAttachment, ClientError>),
}

/// A draft session call's answer (`draft_runtime`), for the shell to feed back.
#[derive(Debug)]
pub enum DraftAnswer {
    Health {
        generation: u64,
        result: Result<RuntimeHealth, ()>,
    },
    Created {
        generation: u64,
        result: Box<Result<SessionDetailResponse, ()>>,
    },
    Control {
        token: crate::draft_runtime::PickToken,
        result: Result<bool, crate::draft_runtime::ControlError>,
    },
    PushFailed {
        kind: crate::draft_runtime::PushKind,
        echo_token: u64,
        session: String,
        gone: bool,
    },
}

/// What a draft session's stream brought since the shell last looked.
#[derive(Debug, Default)]
pub struct DraftInbox {
    /// The stream restarted or missed events: the draft session is gone (`onReset`).
    pub reset: bool,
    /// `draft: true` events, oldest first.
    pub events: Vec<pc_protocol::events::EventEnvelope>,
    pub answers: Vec<DraftAnswer>,
    /// Highest draft event sequence heard (`draftSequence`): a replay is dropped.
    sequence: Option<u64>,
}

impl DraftInbox {
    /// What arrived since the last call; the replay guard stays.
    pub fn take(&mut self) -> Self {
        Self {
            reset: std::mem::take(&mut self.reset),
            events: std::mem::take(&mut self.events),
            answers: std::mem::take(&mut self.answers),
            sequence: self.sequence,
        }
    }
}

/// What a new session takes from its draft before the first send.
#[derive(Debug, Default)]
pub struct Prepare {
    /// Plugin switches flipped in the draft (`applyDraftSwitches`).
    pub switches: Vec<crate::draft_switches::SwitchWrite>,
    /// Control values chosen in the draft that the session does not show yet
    /// (`applyDraftControlPicks`).
    pub picks: Vec<(String, crate::composer_toggles::ControlValue)>,
}

/// A prepared session: what to send, and what did not carry over.
#[derive(Debug)]
pub struct Prepared {
    pub session: String,
    pub first: crate::draft::FirstSend,
    /// Switches the server took: `(plugin, its overrides for the session)`.
    pub saved: Vec<(
        String,
        std::collections::BTreeMap<String, pc_protocol::plugins::PluginStateValue>,
    )>,
    /// Labels of the switches that did not save.
    pub failed_switches: Vec<String>,
    /// How many control values did not apply.
    pub failed_picks: usize,
}

#[derive(Debug)]
pub enum Reply {
    /// A draft session call finished.
    Draft(DraftAnswer),
    /// An attachment upload moved on: `(card, generation, event)`.
    Upload(u64, u32, UploadEvent),
    /// A draft's new session took its switches and picks.
    Prepared(Box<Prepared>),
    /// A call whose only result is a log line.
    Nothing,
    /// Something for the user to see as a toast (and maybe act on).
    Notice(Notice),
    /// `POST /api/pi/sessions` for a draft's first send.
    /// A project's worktree list (`refreshProject`).
    Worktrees {
        root: String,
        result: Result<Vec<pc_git::model::GitWorktree>, String>,
    },
    /// A worktree task moved on (already applied to `worktree_tasks`); repaint.
    WorktreeProgress,
    /// A worktree task's run ended.
    WorktreeDone(Box<WorktreeDone>),
    Created {
        result: Box<Result<pc_protocol::rest::SessionDetailResponse, ClientError>>,
        then: crate::draft::Then,
    },
    Runtime(Result<RuntimeHealth, ClientError>),
    /// UI settings carry the sidebar's projects (`projects: [{id, path, label}]`).
    Settings(Result<UiSettings, ClientError>),
    /// `GET /api/pi/themes`: the server's custom themes.
    Themes(Result<serde_json::Value, ClientError>),
    /// The server's wallpaper picture (`GET /api/wallpaper-image`), decoded; `None` when it
    /// could not be loaded.
    WallpaperPicture {
        version: String,
        picture: Option<Arc<crate::wallpaper_view::DecodedPicture>>,
    },
    /// A folder's prompt templates (`GET /api/pi/resources`), for the draft starters.
    Prompts {
        directory: String,
        result: Box<Result<Vec<crate::draft_starters::PromptTemplate>, ClientError>>,
    },
    /// A project's pinned starters, read from its config.
    ProjectStarters {
        project: String,
        refs: Vec<crate::draft_starters::StarterRef>,
    },
    Sessions {
        directory: String,
        result: Result<SessionListResponse, ClientError>,
    },
    Detail {
        id: String,
        // Boxed: a detail is large and the other replies are small.
        result: Box<Result<SessionDetailResponse, ClientError>>,
    },
    /// An older page of a session's messages, fetched with `cursor`.
    Older {
        id: String,
        cursor: String,
        result: Box<Result<pc_protocol::rest::SessionMessagesResponse, ClientError>>,
    },
    Send {
        operation_id: String,
        result: Box<Result<PromptResult, SendError>>,
    },
    Providers(Box<Result<ProviderListResponse, ClientError>>),
    GitStatus {
        directory: String,
        result: Box<Result<pc_git::model::GitStatus, ClientError>>,
    },
    GitBranches {
        directory: String,
        result: Box<Result<pc_git::model::GitBranches, ClientError>>,
    },
    Branch(Box<BranchReply>),
    /// A Git panel operation finished (`crate::git_panel::GitOpReply`).
    GitOp(Box<crate::git_panel::GitOpReply>),
    GitDiff(Box<crate::git_diff::DiffReply>),
    GitRemotes {
        directory: String,
        result: Box<Result<Vec<pc_git::model::GitRemote>, ClientError>>,
    },
    DialogAnswer {
        ticket: pc_ext::ResponseTicket,
        result: Result<pc_ext::RespondOutcome, ClientError>,
    },
    Receipt {
        entry: String,
        status: crate::message_queue::ReceiptStatus,
    },
    SessionOp {
        op: SessionOp,
        result: Result<(), ClientError>,
    },
    Mentions {
        token: u64,
        /// `(files, directories)`.
        result: Result<
            (
                Vec<pc_protocol::composer::FileSearchHit>,
                Vec<pc_protocol::composer::FileSearchHit>,
            ),
            ClientError,
        >,
    },
    Commands {
        directory: String,
        result: Box<Result<pc_protocol::rest::CommandListResponse, ClientError>>,
    },
    Plugins {
        directory: String,
        result: Box<Result<pc_protocol::plugins::PluginListResponse, ClientError>>,
    },
    PluginSession {
        session: String,
        result: Result<pc_protocol::plugins::PluginSessionStateResponse, ClientError>,
    },
    PluginSet {
        session: String,
        plugin: String,
        key: String,
        before: Option<pc_protocol::plugins::PluginStateValue>,
        result: Result<pc_protocol::plugins::PluginSessionStateUpdate, ClientError>,
    },
    Control {
        session: String,
        id: String,
        valued: bool,
        result: Result<bool, ClientError>,
    },
}

pub struct Live {
    http: HttpClient,
    inbox: Arc<Inbox<Reply>>,
    workers: Workers,
    stream: Option<EventStream>,
    resume: Arc<Mutex<ResumePoint>>,
    pub store: Store,
    pub link: LinkStatus,
    pub projects: Vec<Project>,
    /// `GET /api/pi/providers`; `None` until it loads (a failure is not an empty catalog).
    pub providers: Option<Vec<Provider>>,
    /// When the providers were last requested for each folder (`_providersLoadedAt`).
    providers_at: HashMap<String, std::time::Instant>,
    /// Git status per folder (the pending-changes bar).
    pub git: crate::git_changes::GitCache,
    /// Each folder's last branch list (`useGitStore.branches`), and the folders with a load in
    /// flight. A failed load keeps the previous list.
    pub branches: std::collections::HashMap<String, pc_git::model::GitBranches>,
    pub branches_loading: std::collections::HashSet<String>,
    /// Finished draft branch steps (preflight and checkout); the shell drains them.
    pub branch_replies: Vec<BranchReply>,
    /// Finished Git panel operations, for the shell to show.
    pub git_ops: Vec<crate::git_panel::GitOpReply>,
    /// Loaded Git panel diffs, for the shell to file.
    pub git_diffs: Vec<crate::git_diff::DiffReply>,
    /// Each folder's remotes (`GET /api/git/remotes`), once loaded.
    pub git_remotes: std::collections::HashMap<String, Vec<pc_git::model::GitRemote>>,
    git_remotes_loading: std::collections::HashSet<String>,
    /// The latest mention search answer: `(token, rows)`; failures keep the previous rows.
    pub mentions: Option<(u64, crate::composer_data::MentionRows)>,
    /// Failures to show as toasts, oldest first; the shell drains them.
    pub notices: Vec<Notice>,
    /// Finished draft creates: the new session and what to send to it, or the error copy (`None`
    /// for a soft network failure) and the send to give back to the composer.
    pub created: Vec<CreatedSession>,
    /// New worktree tasks (`useWorktreeCreationStore`), shared with their creation threads.
    pub worktree_tasks: std::sync::Arc<std::sync::Mutex<crate::worktree_tasks::Tasks>>,
    /// Each project's worktrees (`useWorktreeStore`).
    pub worktrees: crate::worktree_tasks::WorktreeList,
    /// Finished worktree runs; the shell drains them.
    pub worktree_done: Vec<WorktreeDone>,
    /// The draft starters' lists and prompt catalogs (`useDraftStarters`).
    pub starters: crate::starters_io::Starters,
    /// The `/` palette's catalog per folder (`catalog_from_server`).
    pub commands: std::collections::HashMap<String, Vec<crate::composer_data::CatalogCommand>>,
    /// The theme choice from the UI settings; `None` until they load.
    pub theme_prefs: Option<crate::theme_prefs::Prefs>,
    /// The `draftWallpaper*` settings.
    pub wallpaper: crate::wallpaper_prefs::WallpaperPrefs,
    /// The loaded picture, and the version being fetched or that failed.
    pub wallpaper_picture: Option<Arc<crate::wallpaper_view::DecodedPicture>>,
    wallpaper_loading: Option<String>,
    wallpaper_failed: Option<String>,
    /// Sessions with an older page in flight (`historyInflightById`).
    older_in_flight: BTreeSet<String>,
    /// `favoriteModels` and `recentModels` from UI settings.
    pub favorite_models: Vec<pc_protocol::model::ModelRef>,
    pub recent_models: Vec<pc_protocol::model::ModelRef>,
    /// `shortcutOverrides` from UI settings, sanitized.
    pub shortcut_overrides: std::collections::BTreeMap<String, String>,
    /// The cursor whose page last failed, per session: not asked again until the user scrolls
    /// (React re-checks on the next scroll event).
    older_failed: std::collections::BTreeMap<String, String>,
    /// Built-in and server themes.
    pub themes: pc_theme::ThemeRegistry,
    /// Attachment upload progress and results; the shell drains them.
    pub uploads: Vec<(u64, u32, UploadEvent)>,
    /// Draft sessions ready for their first send; the shell drains them.
    pub prepared: Vec<Prepared>,
    /// The draft session's stream events and call answers.
    pub draft_inbox: DraftInbox,
    /// Plugin switches flipped in the open draft.
    pub draft_switches: crate::draft_switches::DraftSwitches,
    /// Plugin toggles and extension controls for the composer.
    pub toggles: crate::composer_toggles::State,
    /// Sends the message queue dispatched (by operation id), awaiting their outcome.
    queued_ops: BTreeSet<String>,
    /// Outcomes of the queue's sends, for `Shell` to hand to the queue.
    pub queued_results: Vec<(String, crate::message_queue::QueuedSendResult)>,
    /// Answers to "Check status": `(queue entry id, status)`.
    pub receipts: Vec<(String, crate::message_queue::ReceiptStatus)>,
    /// Extension dialog answers that came back, for the dock.
    pub dialog_results: Vec<(
        pc_ext::ResponseTicket,
        Result<pc_ext::RespondOutcome, ClientError>,
    )>,
    /// Folders and sessions whose plugin data was requested (each once per connection).
    requested: BTreeSet<String>,
    server_label: String,
}

/// What a drain did, for the view.
#[derive(Debug, Default)]
pub struct Drain {
    /// Sidebar data changed.
    pub catalog: bool,
    /// The selected transcript changed.
    pub transcript: bool,
    /// Items are still queued: draw another frame and drain again.
    pub remaining: usize,
}

impl Live {
    /// Connect to `base` (e.g. `http://127.0.0.1:3902`). `waker` runs on any thread when the
    /// inbox goes from empty to non-empty.
    pub fn connect(
        base: &str,
        token: Option<Secret>,
        headers: std::collections::BTreeMap<String, String>,
        waker: Waker,
    ) -> Self {
        let http = HttpClient::with_headers(base, token, headers);
        let inbox: Arc<Inbox<Reply>> = Arc::new(Inbox::new());
        inbox.set_waker(waker);
        let workers = Workers::new(4);
        let live = Self {
            http,
            inbox,
            workers,
            stream: None,
            resume: Arc::new(Mutex::new(ResumePoint::default())),
            store: Store::new(),
            link: LinkStatus::Connecting,
            projects: Vec::new(),
            providers: None,
            providers_at: HashMap::new(),
            git: Default::default(),
            branches: Default::default(),
            branches_loading: Default::default(),
            branch_replies: Vec::new(),
            git_ops: Vec::new(),
            git_diffs: Vec::new(),
            git_remotes: Default::default(),
            git_remotes_loading: Default::default(),
            worktree_tasks: Default::default(),
            worktrees: Default::default(),
            worktree_done: Vec::new(),
            toggles: Default::default(),
            starters: Default::default(),
            draft_switches: Default::default(),
            draft_inbox: DraftInbox::default(),
            prepared: Vec::new(),
            uploads: Vec::new(),
            theme_prefs: None,
            wallpaper: Default::default(),
            wallpaper_picture: None,
            wallpaper_loading: None,
            wallpaper_failed: None,
            older_in_flight: BTreeSet::new(),
            shortcut_overrides: std::collections::BTreeMap::new(),
            favorite_models: Vec::new(),
            recent_models: Vec::new(),
            older_failed: std::collections::BTreeMap::new(),
            themes: pc_theme::ThemeRegistry::new(),
            commands: std::collections::HashMap::new(),
            mentions: None,
            notices: Vec::new(),
            created: Vec::new(),
            requested: BTreeSet::new(),
            queued_ops: BTreeSet::new(),
            queued_results: Vec::new(),
            receipts: Vec::new(),
            dialog_results: Vec::new(),
            server_label: "This server".into(),
        };
        live.fetch(|h| Reply::Runtime(h.runtime()));
        live.fetch(|h| Reply::Settings(h.ui_settings()));
        live.fetch(|h| {
            Reply::Themes(h.json(
                pc_client::Method::Get,
                "/api/pi/themes",
                &[],
                None::<&()>,
                pc_client::CallOptions::default(),
            ))
        });
        live.fetch(|h| Reply::Providers(Box::new(h.providers())));
        live
    }

    /// `activateDirectory`: a folder became active. The list is the server's, but a folder's
    /// extensions can register providers when it loads, so it is fetched again unless this
    /// folder's copy is fresh (`isConfigFresh`, `CONFIG_REFRESH_TTL_MS` = 30 s).
    pub fn activate_directory(&mut self, directory: &str) {
        const TTL: std::time::Duration = std::time::Duration::from_secs(30);
        let now = std::time::Instant::now();
        if self
            .providers_at
            .get(directory)
            .is_some_and(|at| now.duration_since(*at) < TTL)
        {
            return;
        }
        self.providers_at.insert(directory.to_owned(), now);
        self.fetch(|h| Reply::Providers(Box::new(h.providers())));
    }

    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    /// Turn timing for a sidebar row: `(started_at, settled_ms)`. `started_at` is client-epoch
    /// ms of the running turn (elapsed = now - it); `settled_ms` is the last finished turn's
    /// duration. Format either with `pc_sync::format_session_activity_duration`.
    pub fn session_activity(&self, id: &str) -> (Option<f64>, Option<f64>) {
        (
            self.store.activity_started_at(id),
            self.store.activity_settled_ms(id),
        )
    }

    fn fetch(&self, call: impl FnOnce(&HttpClient) -> Reply + Send + 'static) {
        let http = self.http.clone();
        self.workers
            .run_into(&self.inbox, move || call(&http), |reply| reply);
    }

    /// Load `id`'s transcript unless it is resident or loading (the queue's hydration demand).
    pub fn ensure_hydrated(&mut self, id: &str) {
        self.fetch_detail(id);
    }

    /// The runtime this connection talks to (the queue's `runtime_key`).
    pub fn runtime_key(&self) -> &str {
        self.http.base_url()
    }

    /// Send an extension dialog answer (`POST /api/pi/extensions/respond`) on a worker.
    pub fn respond_dialog(&mut self, submit: pc_ext::DialogSubmit) {
        self.fetch(move |h| {
            use pc_ext::ExtensionApi as _;
            Reply::DialogAnswer {
                result: h.respond_to_dialog(&submit.request),
                ticket: submit.ticket,
            }
        });
    }

    /// "Check status": ask the server whether a queued send ran. Read-only; never resends.
    pub fn check_receipt(
        &mut self,
        entry: &str,
        session_id: &str,
        attempt: &crate::message_queue::DeliveryAttempt,
    ) {
        let directory = self
            .store
            .catalog()
            .get(session_id)
            .map(|e| e.directory.clone());
        let input = pc_protocol::rest::SendReceiptInput {
            kind: attempt.kind.clone(),
            operation_id: attempt.operation_id.clone(),
            stream_epoch: attempt.stream_epoch.clone(),
        };
        let (entry, session) = (entry.to_string(), session_id.to_string());
        self.fetch(move |h| Reply::Receipt {
            status: match h.send_receipt(&session, &input, directory.as_deref()) {
                Ok(pc_protocol::rest::SendReceiptResult::Accepted { .. }) => {
                    crate::message_queue::ReceiptStatus::Accepted
                }
                Ok(pc_protocol::rest::SendReceiptResult::Pending) => {
                    crate::message_queue::ReceiptStatus::Pending
                }
                Ok(_) => crate::message_queue::ReceiptStatus::Unknown,
                Err(e) => {
                    log::warn!("send receipt {entry}: {e}");
                    crate::message_queue::ReceiptStatus::Unknown
                }
            },
            entry,
        });
    }

    /// Whether the session has older messages still on the server.
    pub fn has_older(&self, id: &str) -> bool {
        self.store.older_cursor(id).is_some()
    }

    /// `loadOlderMessages`: fetch the page before the session's oldest resident message,
    /// one request at a time per session.
    pub fn load_older(&mut self, id: &str) {
        let Some(cursor) = self.store.older_cursor(id) else {
            return;
        };
        if self.older_failed.get(id) == Some(&cursor)
            || !self.older_in_flight.insert(id.to_string())
        {
            return;
        }
        let directory = self.store.catalog().get(id).map(|e| e.directory.clone());
        let id = id.to_string();
        self.fetch(move |h| {
            let query = pc_protocol::rest::MessagesQuery {
                directory,
                before: Some(cursor.clone()),
                limit: None,
            };
            Reply::Older {
                result: Box::new(h.session_messages(&id, &query)),
                id,
                cursor,
            }
        });
    }

    /// The user scrolled: a failed older page may be asked for again.
    pub fn retry_older(&mut self) {
        self.older_failed.clear();
    }

    fn fetch_detail(&mut self, id: &str) {
        if !self.store.begin_hydrate(id) {
            return;
        }
        self.request_detail(id);
    }

    /// GET a detail the store already marked `Loading` (`begin_hydrate` or a recovery claim).
    fn request_detail(&mut self, id: &str) {
        let directory = self.store.catalog().get(id).map(|e| e.directory.clone());
        let id = id.to_string();
        self.fetch(move |h| Reply::Detail {
            result: Box::new(h.session(&id, directory.as_deref())),
            id,
        });
    }

    fn fetch_list(&mut self, directory: &str) {
        self.store.begin_list(directory);
        let directory = directory.to_string();
        self.fetch(move |h| Reply::Sessions {
            result: h.list_sessions(Some(&directory)),
            directory,
        });
    }

    fn relist_all(&mut self) {
        let dirs: Vec<String> = self.projects.iter().map(|p| p.directory.clone()).collect();
        for d in dirs {
            self.fetch_list(&d);
        }
    }

    fn start_stream(&mut self) {
        if self.stream.is_some() {
            return;
        }
        let resume = Arc::clone(&self.resume);
        self.stream = Some(EventStream::start(
            self.http.clone(),
            Arc::clone(&self.inbox),
            Arc::new(move || {
                resume
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            }),
            StreamConfig::default(),
        ));
    }

    /// Select a session; hydrate it unless it is resident (switching to a resident session
    /// paints in the next frame).
    /// The selected session failed to load and has no transcript to show: its error code
    /// (`None` inside when the server sent none). React's `sessionMessageLoadState` error.
    pub fn load_failure(&self) -> Option<LoadFailure> {
        let id = self.store.selected()?;
        // A transcript an event started after the failure is a skeleton: still failed.
        if self
            .store
            .transcript(id)
            .is_some_and(|t| !t.messages().is_empty())
        {
            return None;
        }
        match self.store.hydration(id) {
            Hydration::Failed { code, reason, .. } => Some(LoadFailure { code, reason }),
            _ => None,
        }
    }

    /// "Try again" on a failed load.
    /// The selected session is loading with nothing to show yet (ChatContainer's
    /// `isSessionLoading` without an error).
    pub fn selected_loading(&self) -> bool {
        self.store.selected().is_some_and(|id| {
            self.store.transcript(id).is_none()
                && matches!(
                    self.store.hydration(id),
                    Hydration::Loading | Hydration::NotLoaded
                )
        })
    }

    /// The selected session's transcript came from a successful load.
    pub fn selected_resident(&self) -> bool {
        self.store
            .selected()
            .is_some_and(|id| self.store.hydration(id) == Hydration::Resident)
    }

    pub fn retry_load(&mut self) {
        if let Some(id) = self.store.selected().map(str::to_string) {
            self.fetch_detail(&id);
        }
    }

    pub fn open_session(&mut self, id: Option<&str>) {
        self.store.select(id);
        if let Some(id) = id
            && matches!(
                self.store.hydration(id),
                Hydration::NotLoaded | Hydration::Failed { .. }
            )
        {
            self.fetch_detail(id);
        }
    }

    /// Send a prompt to `session_id`: the user row appears now (optimistic), the POST runs on a
    /// worker and its outcome reconciles the row (`Store::begin_send`). `commit`: the
    /// composer's model and thinking choices that differ from the session's
    /// (`selection::commits`), set in order before the prompt; if either fails the prompt is
    /// not sent and the send reads as rejected.
    ///
    /// `operation_id` is the message queue's entry id for its sends (so the receipt key
    /// matches the queue's delivery attempt); their outcome lands in `queued_results`.
    pub fn send(
        &mut self,
        session_id: &str,
        text: &str,
        kind: pc_protocol::enums::SendKind,
        commit: (Option<ModelRef>, Option<ThinkingLevel>),
        operation_id: Option<String>,
        // Runs on the worker before the request (the queue's save of its delivery marker).
        before: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(), SendRefused> {
        self.send_with(session_id, text, kind, commit, operation_id, before, None)
    }

    /// [`send`](Self::send) with uploaded attachments (`{ id }` each).
    #[allow(clippy::too_many_arguments)]
    pub fn send_with(
        &mut self,
        session_id: &str,
        text: &str,
        kind: pc_protocol::enums::SendKind,
        commit: (Option<ModelRef>, Option<ThinkingLevel>),
        operation_id: Option<String>,
        before: Option<Box<dyn FnOnce() + Send>>,
        attachments: Option<Vec<pc_protocol::rest::AttachmentRef>>,
    ) -> Result<(), SendRefused> {
        let queued = operation_id.is_some();
        let operation_id = operation_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let (mut input, _changes) = self.store.begin_send(SendRequest {
            session_id: session_id.to_string(),
            text: text.to_string(),
            kind: kind.clone(),
            operation_id: operation_id.clone(),
        })?;
        input.attachments = attachments.filter(|a| !a.is_empty());
        if queued {
            self.queued_ops.insert(operation_id.clone());
        }
        let directory = self
            .store
            .catalog()
            .get(session_id)
            .map(|e| e.directory.clone());
        let session = session_id.to_string();
        self.fetch(move |h| {
            if let Some(before) = before {
                before();
            }
            let committed = commit
                .0
                .as_ref()
                .map_or(Ok(()), |m| h.set_model(&session, m))
                .and_then(|()| {
                    commit
                        .1
                        .as_ref()
                        .map_or(Ok(()), |t| h.set_thinking(&session, t))
                });
            let result = match committed {
                Ok(()) => h.send_with_receipt(kind, &input, directory.as_deref()),
                Err(e) => Err(SendError::Rejected(Box::new(e))),
            };
            Reply::Send {
                result: Box::new(result),
                operation_id,
            }
        });
        Ok(())
    }

    /// Load the command catalog for `directory`, once per connection. A failed load is
    /// retried the next time the palette opens; the palette shows nothing new meanwhile.
    pub fn ensure_commands(&mut self, directory: &str) {
        if self.commands.contains_key(directory)
            || !self.requested.insert(format!("commands:{directory}"))
        {
            return;
        }
        let directory = directory.to_string();
        self.fetch(move |h| Reply::Commands {
            result: Box::new(h.commands(Some(&directory))),
            directory,
        });
    }

    /// Run the `@` picker's file and folder searches for `query` (raw text after the `@`).
    pub fn search_mentions(&mut self, token: u64, directory: &str, query: &str) {
        let query = crate::composer_data::normalize_file_query(query);
        if query.is_empty() {
            // React searches nothing for a bare `@`.
            self.mentions = Some((token, Default::default()));
            return;
        }
        let directory = directory.to_string();
        self.fetch(move |h| {
            let [files, dirs] = crate::composer_data::mention_searches(&directory, &query, false);
            let result = h
                .find_files(&files)
                .and_then(|f| h.find_files(&dirs).map(|d| (f, d)));
            Reply::Mentions { token, result }
        });
    }

    /// Rename `id` now; the server call runs on a worker and a refusal rolls it back.
    pub fn rename_session(&mut self, id: &str, title: &str) {
        match self.store.begin_rename(id, title) {
            Ok((ticket, _)) => self.fetch(move |h| Reply::SessionOp {
                result: h.rename_session(&ticket.session_id, &ticket.title),
                op: SessionOp::Rename(ticket),
            }),
            Err(refused) => log::warn!("rename {id}: {refused:?}"),
        }
    }

    /// Archive (or restore) `id` now, like `rename_session`.
    pub fn archive_session(&mut self, id: &str, archived: bool) {
        match self.store.begin_archive(id, archived) {
            Ok((ticket, _)) => self.fetch(move |h| Reply::SessionOp {
                result: h.archive_session(
                    &ticket.session_id,
                    ticket.archived,
                    ticket.directory.as_deref(),
                ),
                op: SessionOp::Archive(ticket),
            }),
            Err(refused) => log::warn!("archive {id}: {refused:?}"),
        }
    }

    /// Hide `id` now and delete it on a worker; it is tombstoned when the server confirms.
    pub fn delete_session(&mut self, id: &str) {
        match self.store.begin_delete(id) {
            Ok((ticket, _)) => self.fetch(move |h| Reply::SessionOp {
                result: h.delete_session(&ticket.session_id, ticket.directory.as_deref()),
                op: SessionOp::Delete(ticket),
            }),
            Err(refused) => log::warn!("delete {id}: {refused:?}"),
        }
    }

    /// Stop the session's running turn on a worker. A failure is logged; the turn keeps
    /// running and the button stays.
    pub fn abort(&mut self, session_id: &str) {
        let id = session_id.to_string();
        self.fetch(move |h| {
            if let Err(e) = h.abort(&id) {
                log::warn!("abort {id}: {e}");
            }
            Reply::Nothing
        });
    }

    /// Create a session for a draft's first send (`createSession` with the derived title and the
    /// composer's model and thinking). The result lands in `created`.
    pub fn create_session(
        &mut self,
        directory: &str,
        title: Option<String>,
        model: Option<ModelRef>,
        thinking: Option<ThinkingLevel>,
        draft_session_id: Option<String>,
        then: crate::draft::Then,
    ) {
        let input = pc_protocol::rest::SessionCreateInput {
            cwd: directory.to_string(),
            parent_id: None,
            title,
            model,
            thinking,
            engine: None,
            draft: None,
            draft_session_id,
        };
        self.fetch(move |h| Reply::Created {
            result: Box::new(h.create_session(&input)),
            then,
        });
    }

    /// Upload one attachment on its own thread (uploads are long; the workers stay free).
    /// Progress is reported at whole percents; `cancel` stops the body.
    pub fn upload(
        &self,
        job: crate::composer_data::attachments::UploadJob,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) {
        use crate::composer_data::attachments::AttachmentData;
        let http = self.http.clone();
        let inbox = Arc::clone(&self.inbox);
        let spawned = std::thread::Builder::new()
            .name("upload".into())
            .spawn(move || {
                let (id, generation) = (job.id, job.generation);
                let mut last = None;
                let mut progress = |sent: u64, total: u64| {
                    let pct = (total > 0).then(|| sent * 100 / total);
                    if pct != last {
                        last = pct;
                        inbox.push_reply(Reply::Upload(
                            id,
                            generation,
                            UploadEvent::Progress { sent, total },
                        ));
                    }
                };
                let result = match &job.data {
                    AttachmentData::Path(path) => std::fs::File::open(path)
                        .map_err(|e| ClientError::Invalid(format!("read {}: {e}", path.display())))
                        .and_then(|file| {
                            http.upload_attachment(
                                std::io::BufReader::new(file),
                                job.size,
                                &job.filename,
                                &job.mime,
                                &mut progress,
                                &cancel,
                            )
                        }),
                    AttachmentData::Bytes(bytes) => http.upload_attachment(
                        std::io::Cursor::new(bytes.clone()),
                        job.size,
                        &job.filename,
                        &job.mime,
                        &mut progress,
                        &cancel,
                    ),
                };
                inbox.push_reply(Reply::Upload(id, generation, UploadEvent::Done(result)));
            });
        if let Err(e) = spawned {
            log::error!("upload thread: {e}");
        }
    }

    /// Write the draft's switches to the new session, then run its control picks there, one at
    /// a time, before the first send (React awaits both). The result lands in `prepared`.
    pub fn prepare_session(
        &self,
        session: String,
        directory: Option<String>,
        prepare: Prepare,
        first: crate::draft::FirstSend,
    ) {
        self.fetch(move |h| {
            let mut done = Prepared {
                session: session.clone(),
                first,
                saved: Vec::new(),
                failed_switches: Vec::new(),
                failed_picks: 0,
            };
            for w in prepare.switches {
                let input = pc_protocol::plugins::PluginSessionStateInput {
                    key: w.key.clone(),
                    value: Some(w.value),
                };
                match h.set_plugin_session_state(&w.plugin, &session, &input) {
                    Ok(update) => done.saved.push((w.plugin, update.overrides)),
                    Err(e) => {
                        log::warn!("draft switch {}.{} for {session}: {e}", w.plugin, w.key);
                        done.failed_switches.push(w.label);
                    }
                }
            }
            for (id, value) in prepare.picks {
                let input = pc_protocol::plugins::ExtensionControlInput {
                    session_id: session.clone(),
                    id: id.clone(),
                    value: value.json(),
                    client_id: None,
                    directory: directory.clone(),
                };
                let ok = match h.run_extension_control(&input) {
                    Ok(true) => true,
                    // Nothing ran: applied if the session shows the value anyway.
                    Ok(false) => h.session(&session, directory.as_deref()).is_ok_and(|d| {
                        let after = d
                            .extras
                            .extension_controls
                            .as_deref()
                            .and_then(|cs| cs.iter().find(|c| c.id == id));
                        crate::draft_runtime::applied(after, &value)
                    }),
                    Err(e) => {
                        log::warn!("draft control {id} for {session}: {e}");
                        false
                    }
                };
                if !ok {
                    done.failed_picks += 1;
                }
            }
            Reply::Prepared(Box::new(done))
        });
    }

    /// Run a user shell command in the session (`runBash`). Its row arrives on the stream.
    pub fn run_bash(&mut self, session_id: &str, command: &str, exclude_from_context: bool) {
        let id = session_id.to_string();
        let command = command.to_string();
        self.fetch(
            move |h| match h.run_bash(&id, &command, exclude_from_context) {
                Ok(_) => Reply::Nothing,
                Err(e) => {
                    log::warn!("run shell command {id}: {e}");
                    match send_error_message(&e) {
                        Some(message) => Reply::Notice(Notice::ShellFailed {
                            session: id,
                            command,
                            exclude_from_context,
                            message,
                        }),
                        None => Reply::Nothing,
                    }
                }
            },
        );
    }

    /// Load `directory`'s git status unless one is under 5 s old; `force` (a refresh hint)
    /// loads it regardless (`ensureStatus` / `fetchStatus`).
    pub fn ensure_git_status(&mut self, directory: &str, force: bool) {
        if self.git.want(directory, force, std::time::Instant::now()) {
            self.fetch_git_status(directory);
        }
    }

    /// Run a Git panel operation off the UI thread; its reply lands in `git_ops`.
    pub fn git_op(
        &self,
        op: impl FnOnce(&HttpClient) -> crate::git_panel::GitOpReply + Send + 'static,
    ) {
        self.fetch(move |h| Reply::GitOp(Box::new(op(h))));
    }

    /// Fetch, parse and highlight one file's diff off the UI thread.
    pub fn git_diff(
        &self,
        directory: String,
        path: String,
        source: pc_git::model::GitDiffSource,
        signature: String,
    ) {
        use pc_git::api::GitApi;
        self.fetch(move |h| {
            let query = pc_git::DiffQuery {
                path: path.clone(),
                source,
                context_lines: Some(3),
            };
            let result = h
                .git_diff(&directory, &query)
                .map(|r| crate::git_diff::prepare(&path, &r.diff))
                .map_err(|e| pc_git::ops::error_text(&e, "Failed to load diff"));
            Reply::GitDiff(Box::new(crate::git_diff::DiffReply {
                directory,
                path,
                source,
                signature,
                result,
            }))
        });
    }

    /// Load `directory`'s remotes once (again after `force`, as a sync or fetch may add some).
    pub fn ensure_git_remotes(&mut self, directory: &str, force: bool) {
        use pc_git::GitHistoryApi;
        if (!force && self.git_remotes.contains_key(directory))
            || !self.git_remotes_loading.insert(directory.to_owned())
        {
            return;
        }
        let directory = directory.to_string();
        self.fetch(move |h| {
            let result = Box::new(h.git_remotes(&directory));
            Reply::GitRemotes { directory, result }
        });
    }

    fn fetch_git_status(&self, directory: &str) {
        use pc_git::api::GitApi;
        let directory = directory.to_string();
        self.fetch(move |h| {
            let result = Box::new(h.git_status(&directory, false));
            Reply::GitStatus { directory, result }
        });
    }

    /// Fetch the wallpaper picture the settings ask for, unless it is loaded, loading or failed.
    fn want_wallpaper_picture(&mut self) {
        let Some(version) = self.wallpaper.picture_version().map(str::to_owned) else {
            return;
        };
        let have = self.wallpaper_picture.as_ref().map(|p| p.version.as_str());
        if have == Some(version.as_str())
            || self.wallpaper_loading.as_deref() == Some(version.as_str())
            || self.wallpaper_failed.as_deref() == Some(version.as_str())
        {
            return;
        }
        self.wallpaper_loading = Some(version.clone());
        self.fetch(move |h| {
            // `MAX_WALLPAPER_IMAGE_BYTES` is 8 MB.
            let picture = h
                .get_bytes(
                    "/api/wallpaper-image",
                    &[],
                    &[],
                    9 * 1024 * 1024,
                    pc_client::CallOptions::default(),
                )
                .ok()
                .filter(|r| !r.oversized && !r.body.is_empty())
                .and_then(|r| {
                    crate::wallpaper_view::DecodedPicture::decode(version.clone(), &r.body)
                })
                .map(Arc::new);
            Reply::WallpaperPicture { version, picture }
        });
    }

    /// The wallpaper's picture for this frame: `Err(())` while the wanted one loads (React
    /// draws nothing then), `Ok(None)` without one or when it failed.
    pub fn wallpaper_picture_now(
        &self,
    ) -> Result<Option<&Arc<crate::wallpaper_view::DecodedPicture>>, ()> {
        let Some(version) = self.wallpaper.picture_version() else {
            return Ok(None);
        };
        match &self.wallpaper_picture {
            Some(p) if p.version == version => Ok(Some(p)),
            _ if self.wallpaper_failed.as_deref() == Some(version) => Ok(None),
            _ => Err(()),
        }
    }

    /// The draft starters for a draft in `directory` of `project`: `loadPrompts` for the folder
    /// (unless fresh) and, when `reload_project`, `getProjectDraftStarters`.
    pub fn load_starters(&mut self, directory: &str, project: Option<&str>, reload_project: bool) {
        if self.starters.begin_prompts(directory) {
            let directory = directory.to_string();
            self.fetch(move |h| Reply::Prompts {
                result: Box::new(crate::starters_io::load_prompts(h, &directory)),
                directory,
            });
        }
        if reload_project && let Some(project) = project {
            let project = project.to_string();
            self.fetch(move |h| Reply::ProjectStarters {
                refs: crate::starters_io::load_project_starters(h, &project),
                project,
            });
        }
    }

    /// Favourite or recent models changed: in effect now, saved to the UI settings.
    pub fn save_model_lists(
        &mut self,
        favorites: Vec<pc_protocol::model::ModelRef>,
        recent: Vec<pc_protocol::model::ModelRef>,
    ) {
        let mut patch = serde_json::Map::new();
        if favorites != self.favorite_models {
            patch.insert(
                "favoriteModels".into(),
                crate::model_lists::to_json(&favorites),
            );
        }
        if recent != self.recent_models {
            patch.insert("recentModels".into(), crate::model_lists::to_json(&recent));
        }
        if patch.is_empty() {
            return;
        }
        self.favorite_models = favorites;
        self.recent_models = recent;
        self.fetch(move |h| {
            if let Err(e) = h.put_ui_settings(&UiSettings(patch)) {
                log::warn!("favourite and recent models: {e}");
            }
            Reply::Nothing
        });
    }

    /// Save the favourites as they are now (after an in-place reorder).
    pub fn save_model_lists_now(&mut self) {
        let mut patch = serde_json::Map::new();
        patch.insert(
            "favoriteModels".into(),
            crate::model_lists::to_json(&self.favorite_models),
        );
        self.fetch(move |h| {
            if let Err(e) = h.put_ui_settings(&UiSettings(patch)) {
                log::warn!("favourite models: {e}");
            }
            Reply::Nothing
        });
    }

    /// `persistGlobal`: the list takes effect now and is saved to the UI settings (the server
    /// merges the one key).
    pub fn save_global_starters(&mut self, refs: Vec<crate::draft_starters::StarterRef>) {
        let mut patch = serde_json::Map::new();
        patch.insert(
            "draftStarters".into(),
            crate::draft_starters::refs_to_json(&refs),
        );
        self.starters.global = Some(refs);
        self.fetch(move |h| {
            if let Err(e) = h.put_ui_settings(&UiSettings(patch)) {
                log::warn!("draft starters: {e}");
            }
            Reply::Nothing
        });
    }

    /// `persistProject`: the list takes effect now and is merged into the project's config.
    pub fn save_project_starters(
        &mut self,
        project: &str,
        refs: Vec<crate::draft_starters::StarterRef>,
    ) {
        self.starters
            .project
            .insert(project.to_string(), refs.clone());
        let project = project.to_string();
        self.fetch(move |h| {
            if !crate::starters_io::save_project_starters(h, &project, &refs) {
                log::warn!("draft starters: could not save {project}'s config");
            }
            Reply::Nothing
        });
    }

    /// Load (or reload) a folder's branches unless a load is already running.
    pub fn load_branches(&mut self, directory: &str) {
        use pc_git::GitHistoryApi;
        if !self.branches_loading.insert(directory.to_string()) {
            return;
        }
        let directory = directory.to_string();
        self.fetch(move |h| {
            let result = Box::new(h.git_branches(&directory));
            Reply::GitBranches { directory, result }
        });
    }

    /// `request`'s reads: the folder's branches and light status, for `draft_branch::preflight`.
    pub fn branch_preflight(&mut self, intent: crate::draft_branch::BranchIntent) {
        use pc_git::{GitApi, GitHistoryApi};
        self.fetch(move |h| {
            let result = h
                .git_branches(&intent.directory)
                .and_then(|b| h.git_status(&intent.directory, true).map(|s| (b, s)))
                .map_err(|e| request_message(&e, "Failed to inspect the selected branch."));
            Reply::Branch(Box::new(BranchReply::Preflight { intent, result }))
        });
    }

    /// `confirm`'s git half: re-read the branches, check out when needed and verify; a failure
    /// reads the branch again to classify it (`draft_branch::failure`).
    pub fn branch_checkout(&mut self, pending: crate::draft_branch::Pending) {
        use crate::draft_branch::{CheckoutPlan, failure, plan_checkout, verify_checkout};
        use pc_git::GitHistoryApi;
        self.fetch(move |h| {
            let fallback = "Failed to check out the selected branch.";
            let dir = pending.directory.clone();
            // (message, terminal, BRANCH_CHANGED)
            let fail = |e: &ClientError| {
                let changed = e.code().is_some_and(|c| c.as_str() == "BRANCH_CHANGED");
                (request_message(e, fallback), false, changed)
            };
            let run = || -> Result<(), (String, bool, bool)> {
                let latest = h.git_branches(&dir).map_err(|e| fail(&e))?;
                match plan_checkout(&pending, &latest) {
                    CheckoutPlan::Skip => Ok(()),
                    CheckoutPlan::Terminal(message) => Err((message, true, false)),
                    CheckoutPlan::Checkout { expected_current } => {
                        let options = pc_git::CheckoutOptions {
                            expected_current: Some(expected_current),
                            local_only: true,
                        };
                        let result = h
                            .git_checkout(&dir, &pending.branch, &options)
                            .map_err(|e| fail(&e))?;
                        verify_checkout(&pending, result.current_branch.as_deref())
                            .map_err(|m| (m, true, false))
                    }
                }
            };
            let outcome = run().map_err(|(message, terminal, changed)| {
                let after = h.git_branches(&dir).ok().map(|b| {
                    let current = b.current.trim();
                    (!current.is_empty()).then(|| current.to_string())
                });
                failure(&pending, &message, terminal, changed, after)
            });
            Reply::Branch(Box::new(BranchReply::Checkout { pending, outcome }))
        });
    }

    /// The worktree tasks, locked.
    pub fn tasks(&self) -> std::sync::MutexGuard<'_, crate::worktree_tasks::Tasks> {
        self.worktree_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `refreshProject`: load `root`'s worktrees unless a load is running or (without
    /// `force`) the last one is under 30 s old.
    pub fn refresh_worktrees(&mut self, root: &str, force: bool) {
        let now = crate::worktree_tasks::now_ms();
        if !self.worktrees.should_refresh(root, force, now) {
            return;
        }
        self.worktrees.begin(root);
        let root = root.to_string();
        self.fetch(move |h| Reply::Worktrees {
            result: crate::worktree_tasks::fetch_worktrees(h, &root),
            root,
        });
    }

    /// Start a New worktree run (`request`): name, create and set up the worktree on its own
    /// thread (setup can take minutes, longer than a pool worker should be held), reporting
    /// each step into `worktree_tasks`.
    pub fn create_worktree(&mut self, run: crate::worktree_tasks::Run, prompt: String) {
        use crate::worktree_tasks::{Hooks, fetch_worktrees, now_ms, run_creation};
        let http = self.http.clone();
        let tasks = std::sync::Arc::clone(&self.worktree_tasks);
        let inbox = std::sync::Arc::clone(&self.inbox);
        let spawned = std::thread::Builder::new()
            .name("pc-worktree".into())
            .spawn(move || {
                let lock = || {
                    tasks
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                };
                let root = run.intent.project_root.clone();
                let result = {
                    let mut hooks = Hooks {
                        generate_name: Box::new(|prompt, directory| {
                            generate_small_text(&http, prompt, directory)
                        }),
                        progress: Box::new(|progress| {
                            lock().apply_progress(&run, progress, now_ms());
                            inbox.push_reply(Reply::WorktreeProgress);
                        }),
                        sleep: Box::new(std::thread::sleep),
                        is_stale: Box::new(|| lock().is_stale(&run)),
                        refresh_project: Box::new(|| {
                            inbox.push_reply(Reply::Worktrees {
                                result: fetch_worktrees(&http, &root),
                                root: root.clone(),
                            });
                        }),
                    };
                    run_creation(&http, &run.intent, &prompt, &mut hooks)
                };
                inbox.push_reply(Reply::WorktreeDone(Box::new(WorktreeDone { run, result })));
            });
        if let Err(e) = spawned {
            log::warn!("worktree thread: {e}");
        }
    }

    /// The session has a `!command` running.
    pub fn bash_running(&self, session_id: &str) -> bool {
        self.store.transcript(session_id).is_some_and(|t| {
            t.extensions()
                .bash
                .iter()
                .any(|b| b.phase == pc_protocol::BashPhase::Running)
        })
    }

    /// Stop the session's running shell command (`abortShellCommand`).
    pub fn abort_bash(&mut self, session_id: &str) {
        let id = session_id.to_string();
        self.fetch(move |h| {
            if let Err(e) = h.abort_bash(&id) {
                log::warn!("stop shell command {id}: {e}");
            }
            Reply::Nothing
        });
    }

    /// Load what the open session's composer row needs: its folder's plugins and its own
    /// plugin values. Each is requested once per connection.
    pub fn ensure_composer_data(&mut self) {
        let Some(session) = self.store.selected().map(str::to_string) else {
            return;
        };
        if self.requested.insert(format!("session:{session}")) {
            let id = session.clone();
            self.fetch(move |h| Reply::PluginSession {
                result: h.plugin_session_state(&id),
                session: id,
            });
        }
        let Some(directory) = self
            .store
            .catalog()
            .get(&session)
            .map(|e| e.directory.clone())
        else {
            return;
        };
        if self.requested.insert(format!("dir:{directory}")) {
            self.fetch(move |h| Reply::Plugins {
                result: Box::new(h.plugins(Some(&directory))),
                directory,
            });
        }
    }

    /// Load `directory`'s plugin list once per connection (a draft's composer switches).
    pub fn ensure_plugins(&mut self, directory: &str) {
        if self.requested.insert(format!("dir:{directory}")) {
            let directory = directory.to_string();
            self.fetch(move |h| Reply::Plugins {
                result: Box::new(h.plugins(Some(&directory))),
                directory,
            });
        }
    }

    /// Flip a plugin toggle for `session`: shown now, written on a worker.
    pub fn flip_toggle(&mut self, session: &str, item: &crate::composer_toggles::ToggleItem) {
        let Some((stored, before)) = self.toggles.begin_flip(session, item) else {
            return;
        };
        let (session, plugin, key) = (
            session.to_string(),
            item.plugin_id.clone(),
            item.toggle.state.clone(),
        );
        self.fetch(move |h| {
            let input = pc_protocol::plugins::PluginSessionStateInput {
                key: key.clone(),
                value: stored,
            };
            Reply::PluginSet {
                result: h.set_plugin_session_state(&plugin, &session, &input),
                session,
                plugin,
                key,
                before,
            }
        });
    }

    /// Click an extension control: its next value shows until the extension confirms it.
    pub fn run_control(
        &mut self,
        session: &str,
        control: &pc_protocol::extension::ComposerControl,
        choice: Option<crate::composer_toggles::ControlValue>,
    ) {
        let Some(value) =
            self.toggles
                .begin_click(session, control, choice, std::time::Instant::now())
        else {
            return;
        };
        let directory = self
            .store
            .catalog()
            .get(session)
            .map(|e| e.directory.clone());
        let input = pc_protocol::plugins::ExtensionControlInput {
            session_id: session.to_string(),
            id: control.id.clone(),
            value,
            client_id: None,
            directory,
        };
        let valued = crate::composer_toggles::has_value(control);
        self.fetch(move |h| Reply::Control {
            result: h.run_extension_control(&input),
            session: input.session_id,
            id: input.id,
            valued,
        });
    }

    /// Apply up to one frame's worth of queued items.
    pub fn drain(&mut self, visible: bool) -> Drain {
        let (max, budget) = if visible {
            pc_client::DRAIN_VISIBLE
        } else {
            pc_client::DRAIN_OFFSCREEN
        };
        let Drained { items, remaining } = self.inbox.drain(max, budget);
        let mut out = Drain {
            remaining,
            ..Drain::default()
        };
        let selected = self.store.selected().map(str::to_string);
        for item in items {
            let changes = match item {
                // A draft session's events stay out of the list and transcripts.
                Item::Event { event, .. } if event.draft == Some(true) => {
                    self.on_draft_event(event);
                    Changes::default()
                }
                Item::Event { event, .. } => self.store.apply_event(&event),
                Item::Reply(reply) => self.on_reply(reply),
                Item::Opened { reconnect, .. } => {
                    self.link = LinkStatus::Connected;
                    if reconnect {
                        // Lists may have moved while we were away.
                        self.relist_all();
                    }
                    out.catalog = true;
                    Changes::default()
                }
                Item::Link { status, .. } => {
                    self.link = status;
                    out.catalog = true;
                    Changes::default()
                }
                Item::Resync { reason, .. } => {
                    log::info!("stream resync: {reason:?}");
                    if reason != pc_client::ResyncReason::Malformed {
                        // Events were lost: the draft may have missed its reports or its end.
                        self.draft_inbox.reset = true;
                        self.draft_inbox.sequence = None;
                    }
                    if let Some(id) = selected.as_deref() {
                        self.fetch_detail(id);
                    }
                    Changes::default()
                }
            };
            self.follow_up(&changes, &mut out, selected.as_deref());
        }
        let cursor = self.store.cursor_for_reconnect();
        *self
            .resume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ResumePoint {
            from_sequence: cursor.from_sequence,
            stream_epoch: cursor.stream_epoch,
            cursor: cursor.project_cursor,
        };
        out
    }

    /// `emitDraftEvent`: only the current daemon lifetime's draft events, each once.
    fn on_draft_event(&mut self, event: pc_protocol::events::EventEnvelope) {
        log::debug!("draft event #{} {}", event.sequence, event.name());
        if let pc_sync::StreamEpoch::Established(epoch) = self.store.epoch() {
            if event.stream_epoch.as_deref().is_some_and(|e| e != epoch) {
                return;
            }
            if self
                .draft_inbox
                .sequence
                .is_some_and(|s| event.sequence <= s)
            {
                return;
            }
            self.draft_inbox.sequence = Some(event.sequence);
        }
        self.draft_inbox.events.push(event);
    }

    /// Perform a draft runtime's HTTP effect on a worker; the answer lands in `draft_inbox`.
    /// Other effects are the shell's.
    pub fn draft_call(&self, effect: crate::draft_runtime::Effect) {
        use crate::draft_runtime::{ControlError, Effect, PushKind};
        let gone =
            |e: &ClientError| e.code() == Some(&pc_protocol::enums::ErrorCode::InvalidSession);
        log::debug!("draft: {effect:?}");
        match effect {
            Effect::Health { generation } => self.fetch(move |h| {
                Reply::Draft(DraftAnswer::Health {
                    generation,
                    result: h.runtime().map_err(|e| log::warn!("draft health: {e}")),
                })
            }),
            Effect::Create {
                generation,
                directory,
                model,
                thinking,
            } => {
                let input = pc_protocol::rest::SessionCreateInput {
                    cwd: directory,
                    parent_id: None,
                    title: None,
                    model,
                    thinking,
                    engine: None,
                    draft: Some(true),
                    draft_session_id: None,
                };
                self.fetch(move |h| {
                    Reply::Draft(DraftAnswer::Created {
                        generation,
                        result: Box::new(
                            h.create_session(&input)
                                .map_err(|e| log::warn!("draft session: {e}")),
                        ),
                    })
                });
            }
            Effect::Discard { session, directory } => self.fetch(move |h| {
                if let Err(e) = h.discard_draft(&session, Some(&directory)) {
                    log::info!("discard draft {session}: {e}");
                }
                Reply::Nothing
            }),
            Effect::SetModel {
                session,
                model,
                echo_token,
                ..
            } => self.fetch(move |h| match h.set_model(&session, &model) {
                Ok(()) => Reply::Nothing,
                Err(e) => Reply::Draft(DraftAnswer::PushFailed {
                    kind: PushKind::Model,
                    echo_token,
                    gone: gone(&e),
                    session,
                }),
            }),
            Effect::SetThinking {
                session,
                thinking,
                echo_token,
                ..
            } => self.fetch(move |h| match h.set_thinking(&session, &thinking) {
                Ok(()) => Reply::Nothing,
                Err(e) => Reply::Draft(DraftAnswer::PushFailed {
                    kind: PushKind::Thinking,
                    echo_token,
                    gone: gone(&e),
                    session,
                }),
            }),
            Effect::RunControl {
                session,
                directory,
                id,
                value,
                pick_token,
            } => {
                let input = pc_protocol::plugins::ExtensionControlInput {
                    session_id: session,
                    id,
                    value: value.json(),
                    client_id: None,
                    directory: Some(directory),
                };
                self.fetch(move |h| {
                    Reply::Draft(DraftAnswer::Control {
                        token: pick_token,
                        result: h.run_extension_control(&input).map_err(|e| {
                            log::warn!("draft control {}: {e}", input.id);
                            if gone(&e) {
                                ControlError::Gone
                            } else {
                                ControlError::Other
                            }
                        }),
                    })
                });
            }
            other => log::warn!("draft effect not for Live: {other:?}"),
        }
    }

    fn on_reply(&mut self, reply: Reply) -> Changes {
        match reply {
            Reply::Draft(answer) => {
                self.draft_inbox.answers.push(answer);
                Changes::default()
            }
            Reply::Upload(id, generation, event) => {
                self.uploads.push((id, generation, event));
                Changes::default()
            }
            Reply::Prepared(done) => {
                if let Some(own) = self.toggles.overrides.get_mut(&done.session) {
                    for (plugin, values) in &done.saved {
                        own.insert(plugin.clone(), values.clone());
                    }
                }
                self.prepared.push(*done);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Created { result, then } => {
                let outcome = match *result {
                    Ok(detail) => {
                        let id = detail.session.id.clone();
                        let changes = self.store.apply_detail(&detail).unwrap_or_else(|rejected| {
                            log::warn!("created session {id} rejected: {rejected:?}");
                            Changes::default()
                        });
                        self.created.push(Ok((id, then)));
                        return Changes {
                            catalog_changed: true,
                            ..changes
                        };
                    }
                    Err(e) => {
                        log::warn!("create session: {e}");
                        Err((send_error_message(&e), then))
                    }
                };
                self.created.push(outcome);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Notice(notice) => {
                self.notices.push(notice);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Runtime(Ok(health)) => {
                if let Some(epoch) = health.stream_epoch.as_deref() {
                    self.store.establish_epoch(epoch);
                }
                self.start_stream();
                Changes::default()
            }
            Reply::Runtime(Err(e)) => {
                log::warn!("runtime: {e}");
                // Stream anyway: the supervisor retries and reports the link state.
                self.start_stream();
                Changes::default()
            }
            Reply::Settings(Ok(settings)) => {
                self.projects = projects_from_settings(&settings);
                self.starters.apply_settings(&settings);
                self.theme_prefs = Some(
                    self.theme_prefs
                        .clone()
                        .unwrap_or_default()
                        .synced(&settings),
                );
                self.wallpaper = self.wallpaper.synced(&settings);
                self.favorite_models = crate::model_lists::parse(settings.0.get("favoriteModels"));
                self.recent_models = crate::model_lists::parse(settings.0.get("recentModels"));
                self.shortcut_overrides = settings
                    .0
                    .get("shortcutOverrides")
                    .and_then(pc_settings::fields::sanitize_shortcut_overrides)
                    .map(|m| {
                        m.into_iter()
                            .filter_map(|(k, v)| Some((k, v.as_str()?.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                self.want_wallpaper_picture();
                self.relist_all();
                // `WorktreeDiscovery`: sessions in linked worktrees resolve to their project.
                let roots: Vec<String> =
                    self.projects.iter().map(|p| p.directory.clone()).collect();
                for root in roots {
                    self.refresh_worktrees(&root, false);
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Providers(result) => match *result {
                Ok(list) => {
                    self.providers = Some(list.providers);
                    Changes {
                        catalog_changed: true,
                        ..Changes::default()
                    }
                }
                Err(e) => {
                    // Keep whatever loaded before; the picker shows its loading state.
                    log::warn!("providers: {e}");
                    Changes::default()
                }
            },
            Reply::GitStatus { directory, result } => {
                let status = match *result {
                    Ok(status) => Some(status),
                    Err(e) => {
                        log::warn!("git status {directory}: {e}");
                        None
                    }
                };
                if self
                    .git
                    .settle(&directory, status, std::time::Instant::now())
                {
                    self.fetch_git_status(&directory);
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::GitBranches { directory, result } => {
                self.branches_loading.remove(&directory);
                match *result {
                    Ok(branches) => {
                        self.branches.insert(directory, branches);
                    }
                    Err(e) => log::warn!("git branches {directory}: {e}"),
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::GitDiff(reply) => {
                self.git_diffs.push(*reply);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::GitOp(reply) => {
                self.git_ops.push(*reply);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::GitRemotes { directory, result } => {
                self.git_remotes_loading.remove(&directory);
                match *result {
                    Ok(remotes) => {
                        self.git_remotes.insert(directory, remotes);
                    }
                    Err(e) => log::warn!("git remotes {directory}: {e}"),
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Branch(reply) => {
                self.branch_replies.push(*reply);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Worktrees { root, result } => {
                if let Err(e) = &result {
                    log::warn!("worktrees for {root}: {e}");
                }
                let now = crate::worktree_tasks::now_ms();
                self.worktrees.finish(&root, result, now);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::WorktreeProgress => Changes {
                catalog_changed: true,
                ..Changes::default()
            },
            Reply::WorktreeDone(done) => {
                self.worktree_done.push(*done);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Nothing => Changes::default(),
            Reply::DialogAnswer { ticket, result } => {
                if let Err(e) = &result {
                    log::warn!("extension dialog answer: {e}");
                }
                self.dialog_results.push((ticket, result));
                Changes::default()
            }
            Reply::Receipt { entry, status } => {
                self.receipts.push((entry, status));
                Changes::default()
            }
            Reply::SessionOp { op, result } => {
                let result = result.map_err(|e| {
                    log::warn!("session operation failed: {e}");
                    LoadError {
                        code: e.code().cloned(),
                        message: e.to_string(),
                        reason: e.reason().map(str::to_string),
                    }
                });
                match op {
                    SessionOp::Rename(t) => self.store.on_rename_result(&t, result),
                    SessionOp::Archive(t) => self.store.on_archive_result(&t, result),
                    SessionOp::Delete(t) => self.store.on_delete_result(&t, result),
                }
            }
            Reply::Mentions { token, result } => {
                match result {
                    Ok((files, dirs)) => {
                        let rows =
                            crate::composer_data::compose_mention_rows(dirs, Vec::new(), files);
                        self.mentions = Some((token, rows));
                    }
                    Err(e) => log::warn!("file search: {e}"),
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Themes(result) => {
                match result {
                    Ok(body) => {
                        let documents = crate::theme_prefs::custom_theme_documents(&body);
                        for e in self
                            .themes
                            .set_custom_json(documents.iter().map(String::as_str))
                        {
                            log::warn!("custom theme skipped: {e:#}");
                        }
                    }
                    // React keeps the built-ins only; nothing to retry.
                    Err(e) => log::warn!("themes: {e}"),
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::WallpaperPicture { version, picture } => {
                self.wallpaper_loading = None;
                if self.wallpaper.picture_version() == Some(version.as_str()) {
                    if picture.is_none() {
                        log::warn!("wallpaper picture {version} could not be loaded");
                        self.wallpaper_failed = Some(version);
                    } else {
                        self.wallpaper_picture = picture;
                    }
                }
                self.want_wallpaper_picture();
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Prompts { directory, result } => {
                self.starters.finish_prompts(directory, *result);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::ProjectStarters { project, refs } => {
                self.starters.project.insert(project, refs);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Commands { directory, result } => {
                match *result {
                    Ok(list) => {
                        let catalog = crate::composer_data::catalog_from_server(&list.commands);
                        self.commands.insert(directory, catalog);
                    }
                    Err(e) => {
                        log::warn!("commands for {directory}: {e}");
                        self.requested.remove(&format!("commands:{directory}"));
                    }
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Plugins { directory, result } => {
                match *result {
                    Ok(list) => {
                        self.toggles.plugins.insert(directory, list.plugins);
                    }
                    // The row keeps what it had; nothing new is drawn from a failure.
                    Err(e) => log::warn!("plugins for {directory}: {e}"),
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::PluginSession { session, result } => {
                match result {
                    Ok(state) => {
                        // Writes made while the read was out win for their keys.
                        let mut overrides = state.overrides;
                        for (s, plugin, key) in &self.toggles.writes {
                            if *s != session {
                                continue;
                            }
                            let mine = self
                                .toggles
                                .overrides
                                .get(&session)
                                .and_then(|o| o.get(plugin))
                                .and_then(|o| o.get(key))
                                .cloned();
                            let own = overrides.entry(plugin.clone()).or_default();
                            match mine {
                                Some(v) => {
                                    own.insert(key.clone(), v);
                                }
                                None => {
                                    own.remove(key);
                                }
                            }
                        }
                        self.toggles.overrides.insert(session, overrides);
                    }
                    // Unknown values: the toggles show defaults and take no clicks.
                    Err(e) => log::warn!("plugin values for {session}: {e}"),
                }
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::PluginSet {
                session,
                plugin,
                key,
                before,
                result,
            } => {
                let result = result.map(|u| u.overrides).map_err(|e| {
                    log::warn!("could not set {plugin}.{key} for {session}: {e}");
                });
                self.toggles
                    .end_flip(&session, &plugin, &key, result, before);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Control {
                session,
                id,
                valued,
                result,
            } => {
                let ran = result.map_err(|e| log::warn!("control {id}: {e}"));
                self.toggles.end_click(&session, &id, ran, valued);
                Changes {
                    catalog_changed: true,
                    ..Changes::default()
                }
            }
            Reply::Settings(Err(e)) => {
                log::warn!("ui settings: {e}");
                Changes::default()
            }
            Reply::Sessions { directory, result } => match result {
                Ok(list) => self.store.apply_list(&directory, &list),
                Err(e) => self.store.on_list_failed(&directory, &e.to_string()),
            },
            Reply::Send {
                operation_id,
                result,
            } => {
                let outcome = match result.as_ref() {
                    Ok(reply) => SendOutcome::Accepted(reply.clone()),
                    Err(SendError::Rejected(e)) => SendOutcome::Rejected {
                        code: e.code().cloned(),
                        message: e.to_string(),
                    },
                    Err(e @ SendError::Unconfirmed { .. }) => SendOutcome::Unconfirmed {
                        reason: e.to_string(),
                    },
                };
                if let SendOutcome::Rejected { message, .. } = &outcome {
                    log::warn!("send rejected: {message}");
                }
                // A direct send's refusal is the composer's to report; the queue reports its own.
                if !self.queued_ops.contains(&operation_id)
                    && let Err(SendError::Rejected(e)) = result.as_ref()
                    && let Some((title, description)) = send_failure_copy(e)
                    && let Some(entry) = self
                        .store
                        .outbox()
                        .iter()
                        .find(|o| o.operation_id == operation_id)
                {
                    self.notices.push(Notice::SendFailed {
                        session: entry.session_id.clone(),
                        text: entry.text.clone(),
                        title,
                        description,
                    });
                }
                if self.queued_ops.remove(&operation_id) {
                    self.queued_results
                        .push((operation_id.clone(), queued_result(&outcome, &result)));
                }
                self.store.on_send_result(&operation_id, outcome)
            }
            Reply::Older { id, cursor, result } => {
                self.older_in_flight.remove(&id);
                match *result {
                    // A stale page (cursor moved, session reloaded or deleted) is dropped, as
                    // React's generation checks drop it.
                    Ok(page) => self
                        .store
                        .apply_older_page(&id, &cursor, &page)
                        .unwrap_or_else(|rejected| {
                            log::debug!("older page {id} dropped: {rejected:?}");
                            Changes::default()
                        }),
                    Err(e) => {
                        log::warn!("older page {id}: {e}");
                        self.older_failed.insert(id, cursor);
                        Changes::default()
                    }
                }
            }
            Reply::Detail { id, result } => match *result {
                Ok(detail) => {
                    log::debug!(
                        "detail {id}: {} messages, lifecycle {:?}",
                        detail.messages.len(),
                        detail.lifecycle
                    );
                    self.store.apply_detail(&detail).unwrap_or_else(|rejected| {
                        log::warn!("detail {id} rejected: {rejected:?}");
                        Changes::default()
                    })
                }
                Err(e) => {
                    log::warn!("detail {id}: {e}");
                    let mut changes = self.store.on_detail_failed(
                        &id,
                        LoadError {
                            code: e.code().cloned(),
                            message: e.to_string(),
                            reason: e.reason().map(str::to_string),
                        },
                    );
                    // Repaint: the selected session may now show its load error.
                    changes.catalog_changed = true;
                    changes
                }
            },
        }
    }

    fn follow_up(&mut self, changes: &Changes, out: &mut Drain, selected: Option<&str>) {
        out.catalog |= changes.catalog_changed;
        out.transcript |= changes
            .sessions
            .iter()
            .any(|s| Some(s.session_id.as_str()) == selected);
        // Claims are already `Loading`; `fetch_detail` would refuse them (`begin_hydrate`).
        for id in self.store.next_rehydrations() {
            self.request_detail(&id);
        }
        let relist: BTreeSet<String> = changes.relist_directories.iter().cloned().collect();
        for d in relist {
            self.fetch_list(&d);
        }
        // An extension registered providers or commands (`requestProviderCatalogRefresh`,
        // `invalidateCommandCatalogCache`). Native has no separate skills catalog to reload.
        for (directory, catalog) in &changes.catalog_reloads {
            if catalog.providers == Some(true) {
                self.providers_at
                    .insert(directory.clone(), std::time::Instant::now());
                self.fetch(|h| Reply::Providers(Box::new(h.providers())));
            }
            if catalog.commands == Some(true) {
                self.commands.remove(directory);
                self.requested.remove(&format!("commands:{directory}"));
            }
        }
    }

    /// Sidebar model from the catalog: projects in server order, sessions newest first.
    pub fn shell_model(&self, previous: &ShellModel) -> ShellModel {
        let projects = self.projects.clone();
        let sessions = self
            .store
            .catalog()
            .entries()
            .filter(|e| !e.archived && e.parent_id.is_none())
            .map(|e| SessionRow {
                id: e.id.clone(),
                title: crate::model::display_title(e.title.as_deref(), e.message_count),
                // `resolveProjectForSessionDirectory`: the folder's project, or the project
                // owning the linked worktree it is in.
                project_id: self
                    .projects
                    .iter()
                    .find(|p| p.directory == e.directory)
                    .or_else(|| {
                        let dir = e.directory.trim_end_matches('/');
                        self.projects.iter().find(|p| {
                            self.worktrees
                                .linked_worktrees(&p.directory)
                                .iter()
                                .any(|w| w.path.trim_end_matches('/') == dir)
                        })
                    })
                    .map_or_else(|| e.directory.clone(), |p| p.id.clone()),
                updated_ms: e.updated_at,
                sandboxed: false,
                // `useGitBranchLabel`: the folder's current branch, once its status loaded.
                branch: self
                    .git
                    .status(&e.directory)
                    .and_then(|s| s.current.clone().flatten())
                    .map(|b| b.trim().to_string())
                    .filter(|b| !b.is_empty()),
                needs_input: waiting(&e.pending_input).cloned(),
                // `useGlobalSessionStatus`: busy or retry.
                working: e.lifecycle.is_active(),
                turn_started_ms: e
                    .lifecycle
                    .is_active()
                    .then(|| self.session_activity(&e.id).0)
                    .flatten(),
            })
            .collect();
        // `selectSessionsNeedingInput`: every row (children and archived too), by `since`, then id.
        let mut needing_input: Vec<NeedingInput> = self
            .store
            .catalog()
            .entries()
            .filter_map(|e| {
                Some(NeedingInput {
                    id: e.id.clone(),
                    title: crate::model::display_title(e.title.as_deref(), e.message_count),
                    pending: waiting(&e.pending_input)?.clone(),
                })
            })
            .collect();
        needing_input.sort_by(|a, b| {
            a.pending
                .since
                .partial_cmp(&b.pending.since)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.id.cmp(&b.id))
        });
        ShellModel {
            needing_input,
            projects,
            sessions,
            selected_session: self.store.selected().map(str::to_string),
            selected_project: previous.selected_project.clone(),
            server_label: self.server_label.clone(),
        }
    }
}

/// Why the selected session could not load (`sessionMessageLoadState`'s error code and
/// reason).
#[derive(Debug, Clone, PartialEq)]
pub struct LoadFailure {
    pub code: Option<pc_protocol::enums::ErrorCode>,
    pub reason: Option<String>,
}

/// A draft branch step's result.
#[derive(Debug)]
pub enum BranchReply {
    /// The preflight reads, or the error to toast.
    Preflight {
        intent: crate::draft_branch::BranchIntent,
        result: Result<(pc_git::GitBranches, pc_git::GitStatus), String>,
    },
    /// The checkout for this dialog state: done, or the dialog to show with the error.
    Checkout {
        pending: crate::draft_branch::Pending,
        outcome: Result<(), crate::draft_branch::Pending>,
    },
}

/// An error's own message (`error.message`), or `fallback` when it has none.
fn request_message(e: &ClientError, fallback: &str) -> String {
    match e {
        ClientError::Server {
            message: Some(m), ..
        } if !m.trim().is_empty() => m.clone(),
        ClientError::Server { .. } => send_error_message(e).unwrap_or_else(|| fallback.into()),
        other => {
            let text = other.to_string();
            if text.trim().is_empty() {
                fallback.into()
            } else {
                text
            }
        }
    }
}

/// A draft create's outcome: the session and its first send, or why it failed.
pub type CreatedSession =
    Result<(String, crate::draft::Then), (Option<String>, crate::draft::Then)>;

/// A worktree run's end: the receipt, or the failure for `Tasks::fail`.
#[derive(Debug)]
pub struct WorktreeDone {
    pub run: crate::worktree_tasks::Run,
    pub result: Result<crate::worktree_tasks::WorktreeReceipt, String>,
}

/// `POST /api/pi/small-model/generate { prompt, directory }`: the generated text, or `None`
/// when the call fails (naming is convenience only).
fn generate_small_text(http: &HttpClient, prompt: &str, directory: &str) -> Option<String> {
    let reply: serde_json::Value = http
        .json(
            pc_client::Method::Post,
            "/api/pi/small-model/generate",
            &[],
            Some(&serde_json::json!({ "prompt": prompt, "directory": directory })),
            pc_client::CallOptions::timeout(std::time::Duration::from_secs(30)).no_retry(),
        )
        .ok()?;
    reply.get("text")?.as_str().map(str::to_string)
}

/// A failure the user hears about (a toast).
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// `runBash` was refused: the command comes back to the composer.
    ShellFailed {
        session: String,
        command: String,
        exclude_from_context: bool,
        message: String,
    },
    /// A prompt the server refused: the text comes back to the composer.
    SendFailed {
        session: String,
        text: String,
        title: String,
        description: Option<String>,
    },
}

/// ChatInput's send-failure copy: the error's message, or `None` for a soft network failure
/// (timeouts and failed fetches stay quiet; the turn may still be running).
pub fn send_error_message(e: &ClientError) -> Option<String> {
    match e {
        ClientError::Network(_) | ClientError::Timeout => None,
        ClientError::Server {
            message: Some(m), ..
        } if !m.trim().is_empty() => Some(m.clone()),
        // `PiRequestError`'s default message.
        ClientError::Server { code, .. } => Some(format!(
            "Pi request failed: {}",
            code.as_ref()
                .map_or("DAEMON_REQUEST_FAILED", |c| c.as_str())
        )),
        other => Some(other.to_string()),
    }
}

/// ChatInput's toast for a refused send: `(title, description)`, or `None` for a soft network
/// failure. Sandbox refusals say why (`describeSandboxSendError`); a too-large body names the
/// attachments; anything else shows the error's message.
pub fn send_failure_copy(e: &ClientError) -> Option<(String, Option<String>)> {
    use pc_protocol::enums::ErrorCode;
    match e.code() {
        Some(ErrorCode::SandboxUnavailable) => {
            return Some((
                "Message not sent".into(),
                Some(format!(
                    "This project is sandboxed, but its sandbox cannot start. {}",
                    crate::sandbox_text::reason_text(e.reason())
                )),
            ));
        }
        Some(ErrorCode::SessionInUse) if e.reason() == Some("SESSION_SWITCHING") => {
            return Some((
                "Message not sent".into(),
                Some(
                    "This session is finishing its turn before its project's sandbox setting \
                     applies. Send again when the turn ends."
                        .into(),
                ),
            ));
        }
        _ => {}
    }
    let message = send_error_message(e)?;
    let normalized = message.to_lowercase();
    if normalized.contains("payload too large")
        || normalized.contains("413")
        || matches!(e, ClientError::Server { status: 413, .. })
        || normalized.contains("entity too large")
    {
        return Some((
            "Attachments are too large to send. Please try reducing the number or size of images."
                .into(),
            None,
        ));
    }
    if normalized.contains("runtime changed") {
        return Some((
            "Message failed to send. Attachments remain available.".into(),
            None,
        ));
    }
    Some((message, None))
}

/// `hasPendingInput`: open requests the daemon reported.
fn waiting(pending: &pc_sync::PendingInput) -> Option<&pc_protocol::model::PendingInputSummary> {
    match pending {
        pc_sync::PendingInput::Waiting(p) if p.count > 0 => Some(p),
        _ => None,
    }
}

/// `projects` from UI settings: `{id, path, label}`; the label falls back to the folder name.
fn projects_from_settings(settings: &UiSettings) -> Vec<Project> {
    let Some(list) = settings.0.get("projects").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|p| {
            let path = p.get("path")?.as_str()?.to_string();
            let id = p
                .get("id")
                .and_then(|v| v.as_str())
                .map_or_else(|| path.clone(), str::to_string);
            let label = p
                .get("label")
                .and_then(|v| v.as_str())
                .filter(|l| !l.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    path.trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or(&path)
                        .to_string()
                });
            Some(Project {
                id,
                label,
                directory: path,
                icon: None,
            })
        })
        .collect()
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        // Workers finish their current request; nothing waits on them.
    }
}

/// How a queued send ended, for the queue. `SESSION_IN_USE` with reason
/// `SESSION_SWITCHING` is a refusal that will work later unchanged; `SendOutcome` drops
/// the reason, so it is read from the client error here.
fn queued_result(
    outcome: &SendOutcome,
    result: &Result<PromptResult, SendError>,
) -> crate::message_queue::QueuedSendResult {
    if let Err(SendError::Rejected(e)) = result
        && let ClientError::Server {
            code: Some(pc_protocol::enums::ErrorCode::SessionInUse),
            reason: Some(reason),
            ..
        } = e.as_ref()
        && reason == "SESSION_SWITCHING"
    {
        return crate::message_queue::QueuedSendResult::RefusedSwitching;
    }
    crate::message_queue::QueuedSendResult::from(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(message: Option<&str>) -> ClientError {
        ClientError::Server {
            status: 409,
            code: None,
            message: message.map(str::to_string),
            reason: None,
            messages: None,
            retry_after: None,
            locked: false,
        }
    }

    #[test]
    fn send_failures_toast_the_server_message_and_skip_soft_network_errors() {
        assert_eq!(
            send_error_message(&server(Some("Session is in use"))).as_deref(),
            Some("Session is in use")
        );
        assert_eq!(
            send_error_message(&server(None)).as_deref(),
            Some("Pi request failed: DAEMON_REQUEST_FAILED")
        );
        assert_eq!(send_error_message(&ClientError::Timeout), None);
        assert_eq!(
            send_error_message(&ClientError::Network("reset".into())),
            None
        );
    }

    #[test]
    fn refused_sends_explain_sandboxes_and_name_the_code() {
        let coded = |status, body: &str| ClientError::from_response(status, body, None);
        assert_eq!(
            send_failure_copy(&coded(400, r#"{"error":{"code":"INVALID_REQUEST"}}"#)),
            Some(("Pi request failed: INVALID_REQUEST".into(), None))
        );
        let (title, description) = send_failure_copy(&coded(
            503,
            r#"{"error":{"code":"SANDBOX_UNAVAILABLE","reason":"NOT_INSTALLED"}}"#,
        ))
        .unwrap();
        assert_eq!(title, "Message not sent");
        assert_eq!(
            description.as_deref(),
            Some(
                "This project is sandboxed, but its sandbox cannot start. nono is not installed \
                 on the server machine."
            )
        );
        let switching = send_failure_copy(&coded(
            409,
            r#"{"error":{"code":"SESSION_IN_USE","reason":"SESSION_SWITCHING"}}"#,
        ))
        .unwrap();
        assert!(
            switching
                .1
                .unwrap()
                .starts_with("This session is finishing its turn")
        );
        assert_eq!(send_failure_copy(&ClientError::Timeout), None);
    }
}
