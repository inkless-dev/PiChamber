//! The app shell: sidebar, header, chat area with composer, and the panel rail
//! (`MainLayout.tsx` desktop arrangement).

use futures::StreamExt;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, list, px,
};
use gpui_kit::{AppContext, Entity};
use pc_sync::Transcript;
use pc_ui::{Icon, Typo, TypoExt, Ui};

use crate::icons::{Icons, Wake};
use crate::live::Live;

use crate::model::{ShellModel, now_ms};
use crate::selection;
use crate::{chrome, composer, header, rail, sidebar, timeline};
use pc_protocol::enums::ThinkingLevel;
use pc_protocol::model::ModelRef;

pub struct Shell {
    pub(crate) model: ShellModel,
    /// A transcript loaded with `--detail` (no server).
    transcript: Option<Transcript>,
    /// The server connection, when there is one.
    pub(crate) live: Option<Live>,
    pub(crate) timeline: timeline::TimelineState,
    icons: Icons,
    /// Wakes the window from worker and transport threads.
    wake: Wake,
    /// The left sidebar's width, slide and resize drag.
    pub(crate) sidebar: crate::sidebar_frame::SidebarFrame,
    pub(crate) focus: FocusHandle,
    /// The right-hand panel, per folder.
    pub(crate) panels: crate::context_panel::ContextPanels,
    pub(crate) panel_focus: FocusHandle,
    pub(crate) git_panel: crate::git_panel::GitPanel,
    /// The Files surface's tree and search, and the file open in its editor.
    pub(crate) files_panel: crate::files_panel::FilesPanel,
    pub(crate) files_tabs: pc_files::FilesTabs,
    /// Every open file's editor, by path.
    pub(crate) open_files: std::collections::HashMap<String, crate::file_editor::OpenFile>,
    pub(crate) file_request: u64,
    pub(crate) files_menu: Option<crate::files_ops::FilesMenu>,
    pub(crate) files_dialog: Option<crate::files_ops::FilesDialog>,
    /// The transcript, focused by a click in it, scrolls with the keyboard.
    pub(crate) transcript_focus: FocusHandle,
    /// A keyboard scroll in flight.
    pub(crate) glide: Option<crate::transcript_keys::Glide>,
    /// The sidebar's session list scroll and its wheel glide.
    pub(crate) sidebar_scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
    /// The assistant message under the pointer (its items share one hover).
    hovered_assistant: Option<String>,
    /// How many sessions the sidebar lists before Show more (`allFoldersLimit`).
    pub(crate) sessions_limit: usize,
    /// Escape-twice-to-stop.
    pub(crate) abort_primer: crate::shortcuts::AbortPrimer,
    /// The list's scroll top when older history was last asked for.
    older_scroll_seen: f32,
    /// `DraftWallpaper` and `SessionWallpaper`.
    wallpaper: crate::wallpaper_view::WallpaperView,
    session_wallpaper: crate::wallpaper_view::WallpaperView,
    pub(crate) message_files: crate::message_files::MessageFiles,
    /// The "Scroll to bottom" button's fade (`transition-all duration-150`).
    jump: pc_ui::motion::Toggle,
    /// Wakes the reveal at the next word boundary (dropping it cancels).
    reveal_timer: Option<gpui_kit::Task<()>>,
    /// The composer's editor.
    pub(crate) composer: Entity<TextareaState>,
    /// The supervised local server (local mode).
    local: Option<crate::local_server::Local>,
    /// A session to open once the local server is up.
    pub(crate) pending_session: Option<String>,
    _quit: Option<gpui_kit::Subscription>,
    _save_on_quit: gpui_kit::Subscription,
    pub(crate) persist: crate::persist::Persist,
    /// Initial scroll offset (`--scroll`), applied once the transcript has been laid out.
    pending_scroll: Option<f32>,
    /// The composer's model and thinking controls.
    pub(crate) controls: crate::model_controls::Controls,
    /// The composer's attachments.
    pub(crate) attachments: crate::attachments_ui::Attach,
    /// The + button's bounds, for its menu.
    pub(crate) attach_anchor: std::rc::Rc<std::cell::Cell<gpui_kit::Bounds<gpui_kit::Pixels>>>,
    /// The composer card's last laid-out width.
    composer_width: std::rc::Rc<std::cell::Cell<f32>>,
    /// The live turn's status line.
    pub(crate) live_labels: crate::live_status::LiveLabels,
    /// Which server this window talks to, the saved ones, and the header menu.
    pub(crate) servers: crate::server_menu::Servers,
    /// The open "Add server" dialog.
    pub(crate) add_server: Option<crate::add_server::AddServer>,
    /// A protected server waiting for its password.
    pub(crate) sign_in: Option<crate::sign_in::SignIn>,
    /// The Git History or Graph dialog.
    pub(crate) history: Option<crate::git_history::HistoryDialog>,
    /// The Git Stashes dialog.
    pub(crate) stashes: Option<crate::git_stashes::StashesDialog>,
    /// `TimelineState::keys_epoch` the text selection was made under.
    pub(crate) selection_epoch: u64,
    /// Attachments taken by a draft's first send, sent with it once the session exists.
    pub(crate) first_attachments: Option<Vec<pc_protocol::rest::AttachmentRef>>,
    /// The draft session runtime and remembered controls.
    pub(crate) draft_rt: crate::draft_wiring::DraftWiring,
    /// `--theme` was given: the settings' theme is not applied.
    pub(crate) theme_locked: bool,
    /// The starter picker's search box.
    pub(crate) starter_search: Entity<InputState>,
    /// The draft folder and project the starters last loaded for.
    starters_for: Option<(String, Option<String>)>,
    pub(crate) autocomplete: crate::autocomplete::Autocomplete,
    pub(crate) row_menu: Option<crate::session_menu::RowMenu>,
    pub(crate) queue: crate::queue_wiring::QueueState,
    pub(crate) dialogs: crate::dialog_dock::DockState,
    /// The session the dialog dock last synced for.
    dialogs_for: Option<String>,
    pub(crate) renaming: Option<crate::session_menu::Renaming>,
    pub(crate) delete_confirm: Option<crate::session_menu::DeleteConfirm>,
    /// `showDeletionDialog`: ask before deleting ("Never ask" turns it off).
    pub(crate) ask_before_delete: bool,
    /// The composer's mode and the session it was set in (`inputMode`).
    input_mode: (Option<String>, crate::input_mode::InputMode),
    /// The mode whose placeholder the editor shows.
    /// The composer placeholder last set (`set_placeholder` only on change).
    placeholder: &'static str,
    /// The folder whose git status was last ensured.
    git_for: Option<String>,
    /// The open new-session draft (`newSessionDraft`); shown while no session is selected.
    pub(crate) draft: Option<crate::draft::Draft>,
    pub(crate) draft_ui: crate::draft_view::DraftUi,
    /// New worktree sends waiting for their worktree (`draftSnapshot` and the send config).
    worktree_sends: Vec<WorktreeSend>,
    /// Numbers New worktree tasks (React keys each by its draft's id).
    task_counter: u64,
    /// The Background tasks menu.
    pub(crate) tasks_ui: crate::background_tasks::TasksUi,
    /// Mutating tools seen running in the open session (git refresh hints).
    tool_watch: crate::git_changes::ToolWatch,
    /// The changed-files popover is open.
    changes_open: bool,
    pub(crate) toasts: crate::toast::Toasts,
    /// When the selected session started loading with nothing to show (the loading logo).
    loading_since: Option<std::time::Instant>,
    /// Where the press that closed it from outside went down: the trigger's click from that
    /// same press must not reopen it.
    changes_closed_at: Option<gpui_kit::Point<gpui_kit::Pixels>>,
}

/// A worktree row's label: its branch, else "Detached HEAD", else its folder name.
fn worktree_label(w: &pc_git::model::GitWorktree) -> String {
    match w.branch.as_deref().filter(|b| !b.is_empty()) {
        Some(b) => b.to_string(),
        None if w.detached => "Detached HEAD".into(),
        None => w.name.clone(),
    }
}

/// A New worktree send waiting for its worktree: what to create and send once it is ready.
struct WorktreeSend {
    key: String,
    title: Option<String>,
    model: Option<pc_protocol::model::ModelRef>,
    thinking: Option<pc_protocol::enums::ThinkingLevel>,
    first: crate::draft::FirstSend,
    failed_send: Option<crate::worktree_tasks::FailedSend>,
}

impl Shell {
    pub fn new(
        model: ShellModel,
        transcript: Option<Transcript>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| composer::editor_state(window, cx));
        let (persist, restored) = crate::persist::Persist::open();
        cx.subscribe_in(
            &composer,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } => this.submit(window, cx),
                InputEvent::Change => this.composer_changed(window, cx),
                _ => {}
            },
        )
        .detach();
        // The open picker takes its keys before the editor's bindings (Enter would send).
        let shell = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            let Some(shell) = shell.upgrade() else {
                return;
            };
            if shell.update(cx, |this, cx| {
                this.input_mode_key(&event.keystroke, window, cx)
            }) {
                cx.stop_propagation();
                return;
            }
            let Some(key) = crate::autocomplete::Key::from_keystroke(&event.keystroke) else {
                return;
            };
            let handled = shell.update(cx, |this, cx| this.autocomplete_key(key, window, cx));
            if handled {
                cx.stop_propagation();
            }
        })
        .detach();
        // System theme mode follows the OS: redraw (and re-resolve) when it flips.
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        // The web UI autofocuses the composer when a session opens.
        composer.update(cx, |state, cx| state.focus(window, cx));
        let controls = crate::model_controls::Controls::new(window, cx);
        cx.subscribe_in(
            &controls.search,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.pick_highlighted(window, cx),
                InputEvent::Change => this.search_changed(cx),
                _ => {}
            },
        )
        .detach();
        let starter_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search prompts\u{2026}"));
        cx.subscribe_in(
            &starter_search,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.starter_search_changed(cx);
                }
            },
        )
        .detach();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        // Transport and asset threads ping this channel; the UI thread then redraws, and the
        // redraw drains whatever arrived.
        cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = tx.unbounded_send(());
        });
        Self {
            model,
            transcript,
            live: None,
            timeline: timeline::TimelineState::default(),
            icons: {
                let w = wake.clone();
                pc_markdown::highlight::set_waker(move || w());
                cx.set_global(crate::md_images::MdImages::new(wake.clone()));
                crate::text_select::init(cx);
                Icons::new(wake.clone())
            },
            wake,
            sidebar: crate::sidebar_frame::SidebarFrame::new(restored.sidebar_width),
            focus: cx.focus_handle(),
            panels: crate::context_panel::ContextPanels::restore(&restored.context_panel),
            files_panel: crate::files_panel::FilesPanel::restore(&restored.files),
            panel_focus: cx.focus_handle(),
            git_panel: Default::default(),
            files_tabs: restored
                .files
                .get("tabs")
                .and_then(|v| serde_json::from_value::<pc_files::FilesTabs>(v.clone()).ok())
                .map(pc_files::FilesTabs::sanitize)
                .unwrap_or_default(),
            open_files: Default::default(),
            file_request: 0,
            files_menu: None,
            files_dialog: None,
            transcript_focus: cx.focus_handle(),
            glide: None,
            sidebar_scroll: Default::default(),
            hovered_assistant: None,
            sessions_limit: crate::sidebar::SESSIONS_PAGE,
            older_scroll_seen: 0.0,
            abort_primer: Default::default(),
            wallpaper: crate::wallpaper_view::WallpaperView::new(|s| &mut s.wallpaper),
            session_wallpaper: crate::wallpaper_view::WallpaperView::new(|s| {
                &mut s.session_wallpaper
            }),
            message_files: Default::default(),
            jump: pc_ui::motion::Toggle::new(false, pc_ui::motion::tween::FAST),
            reveal_timer: None,
            composer,
            local: None,
            pending_session: None,
            _quit: None,
            _save_on_quit: cx.on_app_quit(|this: &mut Self, _| {
                this.persist.flush_all();
                async {}
            }),
            persist,
            pending_scroll: None,
            controls,
            starter_search,
            starters_for: None,
            theme_locked: false,
            attachments: Default::default(),
            attach_anchor: Default::default(),
            composer_width: Default::default(),
            selection_epoch: 0,
            live_labels: Default::default(),
            add_server: None,
            sign_in: None,
            history: None,
            stashes: None,
            servers: crate::server_menu::Servers::new(
                crate::local_server::data_dir()
                    .ok()
                    .map(pc_client::hosts::SettingsPaths::new),
            ),
            first_attachments: None,
            draft_rt: crate::draft_wiring::DraftWiring::restore(restored.remembered.clone()),
            autocomplete: Default::default(),
            row_menu: None,
            queue: crate::queue_wiring::QueueState::with_queue(restored.queue),
            dialogs: Default::default(),
            dialogs_for: None,
            renaming: None,
            delete_confirm: None,
            ask_before_delete: restored.ask_before_delete,
            input_mode: (None, Default::default()),
            placeholder: crate::composer::PLACEHOLDER,
            git_for: None,
            draft: None,
            draft_ui: Default::default(),
            worktree_sends: Vec::new(),
            task_counter: 0,
            tasks_ui: Default::default(),
            tool_watch: Default::default(),
            changes_open: false,
            toasts: Default::default(),
            loading_since: None,
            changes_closed_at: None,
        }
    }

    pub fn selected_session(&self) -> Option<String> {
        self.live.as_ref()?.store.selected().map(str::to_string)
    }

    /// The new-session draft is on screen: open, with no session selected.
    /// The new-session screen's wallpaper, or an open session's when Show in open sessions is
    /// on (`DraftWallpaper`, `SessionWallpaper`).
    fn wallpaper_element(
        &mut self,
        draft_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        use crate::wallpaper::{Fade, Wallpaper};
        let live = self.live.as_ref()?;
        let prefs = &live.wallpaper;
        let wallpaper = Wallpaper::from_setting(&prefs.wallpaper).unwrap_or(Wallpaper::None);
        let session = !draft_open && self.selected_session().is_some();
        let wanted = draft_open || (session && prefs.in_sessions);
        // Nothing while the picture loads, rather than the pattern without it and then with it.
        let picture = live.wallpaper_picture_now();
        let (Ok(picture), true) = (picture, wanted) else {
            self.wallpaper.pause();
            self.session_wallpaper.pause();
            return None;
        };
        if wallpaper == Wallpaper::None && picture.is_none() {
            return None;
        }
        let ui = Ui::get(cx);
        let ink = ui.palette.c("foreground").to_rgb();
        let to_byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        let input = crate::wallpaper_view::Input {
            wallpaper,
            moving: draft_open && prefs.motion && wallpaper.can_move(),
            picture: picture.cloned(),
            fade: if draft_open {
                Fade::None
            } else {
                Fade::Session
            },
            ink: [to_byte(ink.r), to_byte(ink.g), to_byte(ink.b)],
            dark: ui.palette.dark,
            mono: ui.fonts.mono.clone().into(),
            opacity: if draft_open { 1. } else { 0.25 },
        };
        if draft_open {
            self.session_wallpaper.pause();
            self.wallpaper.element(&input, window, cx)
        } else {
            self.wallpaper.pause();
            self.session_wallpaper.element(&input, window, cx)
        }
    }

    pub(crate) fn draft_open(&self) -> bool {
        self.draft.is_some() && self.selected_session().is_none()
    }

    /// What the composer's choices and mode are keyed by: the open session, else the draft.
    pub(crate) fn composer_key(&self) -> Option<String> {
        self.selected_session().or_else(|| {
            self.draft_open()
                .then(|| crate::draft::DRAFT_KEY.to_string())
        })
    }

    /// The open session's committed model and thinking level.
    pub(crate) fn committed(&self, id: &str) -> (Option<ModelRef>, Option<ThinkingLevel>) {
        let t = self.live.as_ref().and_then(|l| l.store.transcript(id));
        (
            t.and_then(|t| t.model().cloned()),
            t.and_then(|t| t.thinking().cloned()),
        )
    }

    /// `shellRunsWithoutModel`: a shell command in an open session (a draft's first send needs
    /// a model either way).
    fn shell_runs_without_model(&self) -> bool {
        self.input_mode().is_shell() && self.selected_session().is_some() && !self.draft_open()
    }

    /// `currentProviderId && currentModelId`: the composer's model, which the catalog lists
    /// once it has loaded (an unlisted model reads "Select model").
    fn model_selected(&self) -> bool {
        let Some(key) = self.composer_key() else {
            return false;
        };
        let (model, thinking) = self.committed(&key);
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let e = self
            .controls
            .choices
            .effective(&key, model.as_ref(), thinking.as_ref(), providers);
        match (&e.model, &live.providers) {
            (None, _) => false,
            (Some(m), Some(_)) => selection::find(providers, m).is_some(),
            (Some(_), None) => true,
        }
    }

    /// What the composer's controls show for the open session.
    pub fn controls_view(&mut self, cx: &gpui_kit::App) -> Option<crate::model_controls::View> {
        let id = self.composer_key()?;
        let (model, thinking) = self.committed(&id);
        let live = self.live.as_ref()?;
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let e = self
            .controls
            .choices
            .effective(&id, model.as_ref(), thinking.as_ref(), providers);
        // React adopts a session's model only when the catalog lists it
        // (`tryApplyModelSelection`); `unknown/unknown` stays "Select model" with the pencil.
        let unlisted = e
            .model
            .as_ref()
            .is_some_and(|m| live.providers.is_some() && selection::find(providers, m).is_none());
        let label = match &e.model {
            Some(_) if unlisted => "Select model".into(),
            Some(m) if live.providers.is_some() => selection::display_name(providers, m),
            // Until the catalog loads: the footer's id-derived name.
            Some(m) => timeline::model_label(&m.model_id),
            None => "Select model".into(),
        };
        let levels = e
            .model
            .as_ref()
            .map(|m| selection::levels(providers, m))
            .unwrap_or_default();
        let dark = Ui::get(cx).palette.dark;
        let logo = e
            .model
            .as_ref()
            .filter(|_| !unlisted)
            .and_then(|m| self.icons.logo(&m.provider_id, dark));
        Some(crate::model_controls::View {
            model: e.model,
            label,
            logo,
            thinking: e.thinking,
            levels,
            favorites: self
                .live
                .as_ref()
                .map(|l| l.favorite_models.clone())
                .unwrap_or_default(),
            recent: self
                .live
                .as_ref()
                .map(|l| l.recent_models.clone())
                .unwrap_or_default(),
        })
    }

    /// Connect to a server; the store then drives the sidebar and the transcript.
    pub fn connect(&mut self, base: &str, token: Option<pc_client::Secret>) {
        self.connect_endpoint(&crate::server_menu::Endpoint {
            base: base.to_owned(),
            token,
            headers: Default::default(),
        });
    }

    /// Connect to a server with its request headers. Everything from the previous
    /// connection is dropped with its `Live`.
    pub fn connect_endpoint(&mut self, endpoint: &crate::server_menu::Endpoint) {
        // Any connection replaces a pending sign-in.
        self.sign_in = None;
        let wake = self.wake.clone();
        let live = Live::connect(
            &endpoint.base,
            endpoint.token.clone(),
            endpoint.headers.clone(),
            Box::new(move || wake()),
        );
        let mut live = live;
        if let Some(saved) = self.persist.activity_for(live.http().base_url()) {
            live.store.restore_persisted(&saved);
        }
        self.draft_rt.connect(&endpoint.base);
        self.model = live.shell_model(&self.model);
        self.live = Some(live);
    }

    /// Local mode: supervise a `pichamber serve` child and connect to each start of it.
    /// `session`: open this session once connected.
    pub fn start_local(
        &mut self,
        config: pc_client::LocalServerConfig,
        session: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let wake = self.wake.clone();
        self.local = Some(crate::local_server::Local::start(config, move || wake()));
        // Nothing selected until the server's sessions arrive (not the demo model's).
        self.model.selected_session = None;
        self.pending_session = session;
        // Ask the child to stop as the app quits; its shutdown does not hold the window open.
        self._quit = Some(cx.on_app_quit(|this, _| {
            if let Some(local) = this.local.as_mut() {
                local.stop_for_quit();
            }
            async {}
        }));
    }

    /// Apply local-server events: each (re)start has a new port and token.
    fn pump_local(&mut self) {
        let Some(local) = self.local.as_ref() else {
            return;
        };
        let mut started = None;
        while let Ok(event) = local.events.try_recv() {
            if let pc_client::LocalEvent::Started {
                base_url, token, ..
            } = event
            {
                started = Some((base_url, token));
            }
        }
        if let Some((base, token)) = started {
            self.servers.local = Some(crate::server_menu::Endpoint {
                base: base.clone(),
                token: token.clone(),
                headers: Default::default(),
            });
            // On another server (the saved default, or switched away): keep it running for
            // a switch back, but don't take the window.
            if !self.servers.is_local() {
                return;
            }
            let reopen = self
                .pending_session
                .take()
                .or_else(|| self.model.selected_session.clone());
            self.connect(&base, token);
            if let (Some(id), Some(live)) = (reopen, self.live.as_mut()) {
                live.open_session(Some(&id));
                self.model.selected_session = Some(id);
            }
        }
    }

    /// Flip a plugin toggle for the open session.
    pub fn flip_plugin_toggle(
        &mut self,
        item: &crate::composer_toggles::ToggleItem,
        cx: &mut Context<Self>,
    ) {
        if self.draft_open() {
            return self.flip_draft_toggle(item, cx);
        }
        let Some(session) = self.selected_session() else {
            return;
        };
        if let Some(live) = self.live.as_mut() {
            live.flip_toggle(&session, item);
        }
        cx.notify();
    }

    /// Click an extension control; redraw when its shown value would time out.
    pub fn run_control(
        &mut self,
        control: &pc_protocol::extension::ComposerControl,
        choice: Option<crate::composer_toggles::ControlValue>,
        cx: &mut Context<Self>,
    ) {
        if self.draft_open() {
            return self.pick_draft_control(control, choice, cx);
        }
        let Some(session) = self.selected_session() else {
            return;
        };
        if let Some(live) = self.live.as_mut() {
            live.run_control(&session, control, choice);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::composer_toggles::CONTROL_PENDING)
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    /// Open (or close) an extension control's list.
    pub fn toggle_control_list(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use crate::model_controls::Open;
        if self.controls.open == Open::Control && self.controls.open_control.as_deref() == Some(id)
        {
            self.close_controls(window, cx);
            return;
        }
        self.controls.open = Open::Control;
        self.controls.open_control = Some(id.to_string());
        cx.notify();
    }

    /// A value picked from a control's list.
    pub fn pick_control(
        &mut self,
        control: &pc_protocol::extension::ComposerControl,
        value: crate::composer_toggles::ControlValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_controls(window, cx);
        self.run_control(control, Some(value), cx);
    }

    /// The open control list's element, if a control list is open.
    fn control_list(&mut self, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        let id = self.controls.open_control.clone()?;
        if self.draft_open() {
            let (_, controls) = self.draft_pills()?;
            let (control, shown) = controls.into_iter().find(|(c, _)| c.id == id)?;
            return Some(crate::composer_toggles::list(&control, &shown, cx));
        }
        let session = self.selected_session()?;
        let live = self.live.as_mut()?;
        let control = live
            .store
            .transcript(&session)?
            .extensions()
            .controls
            .iter()
            .find(|c| c.id == id)?
            .clone();
        let shown = live
            .toggles
            .shown(&session, &control, std::time::Instant::now());
        Some(crate::composer_toggles::list(&control, &shown, cx))
    }

    /// The editor's text or caret changed: re-resolve the picker and load what it lists.
    pub(crate) fn composer_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (value, cursor) = {
            let state = self.composer.read(cx);
            (state.value().to_string(), state.cursor())
        };
        let mode = self.input_mode();
        if let Some((next, text)) = mode.consume_bang(&value) {
            // The `!` is consumed: the caret stays where it was in the remaining text.
            let at = cursor.saturating_sub(1).min(text.len());
            self.set_input_mode(next, cx);
            self.composer.update(cx, |state, cx| {
                state.set_value(text, window, cx);
                state.set_selected_range(at..at, cx);
            });
            self.autocomplete.close();
            return;
        }
        if mode.is_shell() {
            // No pickers in shell mode: `/` and `@` are shell text.
            self.autocomplete.close();
            cx.notify();
            return;
        }
        let search = self.autocomplete.update(&value, cursor);
        let command = self
            .autocomplete
            .open()
            .is_some_and(|t| t.kind == crate::composer_data::TriggerKind::Command);
        if command
            && let Some(directory) = self.session_directory()
            && let Some(live) = self.live.as_mut()
        {
            live.ensure_commands(&directory);
        }
        if let Some((token, query)) = search {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(crate::autocomplete::MENTION_DEBOUNCE)
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.autocomplete.mention_token != token {
                        return;
                    }
                    let Some(directory) = this.session_directory() else {
                        return;
                    };
                    if let Some(live) = this.live.as_mut() {
                        live.search_mentions(token, &directory, &query);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// `handleFileSelect`: replace the `@query` with `@<path> ` and move the caret past it.
    pub fn accept_mention(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(directory) = self.session_directory() else {
            return;
        };
        let Some(hit) = self
            .autocomplete
            .mentions()
            .and_then(|r| r.get(index))
            .cloned()
        else {
            return;
        };
        let root =
            crate::composer_data::mentions::project_root(None, &directory).unwrap_or_default();
        let path = crate::composer_data::mention_path(&hit, &root);
        let (value, cursor) = {
            let state = self.composer.read(cx);
            (state.value().to_string(), state.cursor())
        };
        let edit = crate::composer_data::accept_mention(&value, cursor, &path);
        self.set_composer(&edit, window, cx);
    }

    /// Replace the editor's text and put the caret at the edit's cursor, then re-resolve the
    /// picker for the new text.
    pub(crate) fn set_composer(
        &mut self,
        edit: &crate::composer_data::Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = &edit.text[..edit.cursor];
        let line = before.matches('\n').count() as u32;
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |l| l.encode_utf16().count()) as u32;
        self.composer.update(cx, |state, cx| {
            state.set_value(edit.text.clone(), window, cx);
            state.set_cursor_position(
                gpui_kit::component::input::Position::new(line, column),
                window,
                cx,
            );
        });
        self.autocomplete.update(&edit.text, edit.cursor);
        cx.notify();
    }

    /// The draft folder's project (`None` for "Don't work in a folder").
    pub(crate) fn draft_project(&self) -> Option<&crate::model::Project> {
        let directory = &self.draft.as_ref()?.directory;
        self.model
            .projects
            .iter()
            .find(|p| p.directory.trim_end_matches('/') == directory.trim_end_matches('/'))
            .or_else(|| self.draft_worktree().map(|(p, _)| p))
    }

    /// The linked worktree the draft is in, with the project that owns it.
    fn draft_worktree(&self) -> Option<(&crate::model::Project, pc_git::model::GitWorktree)> {
        let directory = self.draft.as_ref()?.directory.trim_end_matches('/');
        let live = self.live.as_ref()?;
        self.model.projects.iter().find_map(|p| {
            live.worktrees
                .linked_worktrees(&p.directory)
                .into_iter()
                .find(|w| w.path.trim_end_matches('/') == directory)
                .map(|w| (p, w))
        })
    }

    /// The draft folder's branch when it is a repository (`selectedDraftBranchLabel`): the
    /// picked branch, else the checked-out one.
    fn draft_branch(&self) -> Option<String> {
        let draft = self.draft.as_ref()?;
        let status = self.live.as_ref()?.git.status(&draft.directory)?;
        if !status.is_repository() {
            return None;
        }
        Some(
            draft
                .worktree_from
                .clone()
                .or_else(|| draft.branch.clone())
                .or_else(|| self.draft_current_branch())
                .unwrap_or_else(|| "Detached HEAD".to_string()),
        )
    }

    /// The header's crumbs for the draft: folder label and branch.
    fn draft_crumbs(&self) -> Option<(String, Option<String>)> {
        let draft = self.draft.as_ref()?;
        if let Some((_, w)) = self.draft_worktree() {
            return Some((worktree_label(&w), self.draft_branch()));
        }
        let label = match self.draft_project() {
            Some(p) => p.label.clone(),
            None if draft.directory == crate::draft::GLOBAL_SESSION_DIRECTORY => {
                crate::draft_view::HOME_LABEL.to_string()
            }
            None => draft
                .directory
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string(),
        };
        Some((label, self.draft_branch()))
    }

    /// The draft's target row: folder, branch and pending changes.
    fn draft_target(&self, window: &Window, cx: &Context<Self>) -> crate::draft_view::Target {
        let in_worktree = self.draft_worktree().map(|(_, w)| worktree_label(&w));
        let project = match self.draft_project() {
            _ if in_worktree.is_some() => in_worktree.clone().map(|l| (l, None)),
            Some(p) => Some((p.label.clone(), p.icon.clone())),
            None => self
                .draft_crumbs()
                .filter(|(l, _)| l != crate::draft_view::HOME_LABEL)
                .map(|(l, _)| (l, None)),
        };
        crate::draft_view::Target {
            project,
            branch: self.draft_branch(),
            worktree: self
                .draft
                .as_ref()
                .is_some_and(|d| d.worktree_from.is_some()),
            folder_is_worktree: in_worktree.is_some(),
            changes: crate::git_changes::summary_trigger(
                &self.changed_files(),
                self.changes_open,
                window.scale_factor(),
                cx,
            ),
        }
    }

    /// The folder select: open or close it.
    pub fn toggle_draft_folders(&mut self, cx: &mut Context<Self>) {
        self.draft_ui.folder_open = !self.draft_ui.folder_open;
        self.draft_ui.branch_open = false;
        self.draft_ui.typeahead.reset();
        self.draft_ui.highlight = self.draft_folder_options().iter().position(|o| o.selected);
        // `WorktreeDiscovery`: opening the list revalidates each project's worktrees (at
        // most every 30 s).
        if self.draft_ui.folder_open
            && let Some(live) = self.live.as_mut()
        {
            for p in &self.model.projects {
                live.refresh_worktrees(&p.directory, false);
            }
        }
        cx.notify();
    }

    /// The branch select: open or close it; opening reloads the folder's branches.
    pub fn toggle_draft_branches(&mut self, cx: &mut Context<Self>) {
        self.draft_ui.branch_open = !self.draft_ui.branch_open;
        self.draft_ui.folder_open = false;
        let (options, selected) = self.draft_branch_options();
        self.draft_ui.typeahead.reset();
        self.draft_ui.highlight = options.iter().position(|b| Some(b) == selected.as_ref());
        if self.draft_ui.branch_open
            && let Some(directory) = self.draft.as_ref().map(|d| d.directory.clone())
            && let Some(live) = self.live.as_mut()
        {
            live.load_branches(&directory);
        }
        cx.notify();
    }

    pub fn close_draft_menus(&mut self, cx: &mut Context<Self>) {
        if self.draft_ui.folder_open || self.draft_ui.branch_open {
            self.draft_ui.folder_open = false;
            self.draft_ui.branch_open = false;
            cx.notify();
        }
    }

    /// `handleDraftProjectChange`: the draft moves to the folder; its branch and changes follow.
    pub fn choose_draft_folder(&mut self, directory: String, cx: &mut Context<Self>) {
        self.draft_ui.folder_open = false;
        if let Some(draft) = self.draft.as_mut().filter(|d| !d.creating) {
            if draft.directory != directory {
                draft.branch = None;
                draft.worktree_from = None;
            }
            draft.directory = directory;
            self.changes_open = false;
        }
        cx.notify();
    }

    /// The draft's branch intent (`branchIntent`): its folder and the picked branch.
    fn draft_branch_intent(&self) -> Option<crate::draft_branch::BranchIntent> {
        let draft = self.draft.as_ref()?;
        Some(crate::draft_branch::BranchIntent {
            directory: draft.directory.clone(),
            branch: draft.branch.clone()?,
        })
    }

    /// `getActiveProjectSessions`: busy or retrying sessions in the folder or its project.
    fn branch_active_sessions(&self, directory: &str) -> Vec<crate::draft_branch::ActiveSession> {
        use crate::draft_branch::{
            ActiveSession, normalize_path, owning_project_path, project_directories,
            sort_active_sessions,
        };
        let Some(live) = self.live.as_ref() else {
            return Vec::new();
        };
        let projects: Vec<(String, String)> = self
            .model
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.directory.clone()))
            .collect();
        let selected = self.draft_project().map(|p| p.id.as_str());
        let owner = owning_project_path(directory, &projects, selected);
        // `availableWorktreesByProject`: the owning project's linked worktrees count too.
        let worktrees: Vec<String> = owner
            .map(|root| {
                live.worktrees
                    .linked_worktrees(root)
                    .into_iter()
                    .map(|w| w.path)
                    .collect()
            })
            .unwrap_or_default();
        let directories = project_directories(directory, owner, &worktrees);
        let mut sessions: Vec<ActiveSession> = live
            .store
            .catalog()
            .entries()
            .filter(|e| {
                matches!(
                    e.lifecycle,
                    pc_sync::Lifecycle::Busy { .. } | pc_sync::Lifecycle::Retry(_)
                )
            })
            .filter(|e| normalize_path(&e.directory).is_some_and(|d| directories.contains(&d)))
            .map(|e| ActiveSession {
                id: e.id.clone(),
                title: e
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string),
                directory: e.directory.clone(),
            })
            .collect();
        sort_active_sessions(&mut sessions);
        sessions
    }

    /// A preflight or checkout finished.
    fn on_branch_reply(
        &mut self,
        reply: crate::live::BranchReply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::draft_branch::{Preflight, receipt_matches};
        match reply {
            crate::live::BranchReply::Preflight { intent, result } => {
                if let Some(draft) = self.draft.as_mut() {
                    draft.preflighting = false;
                }
                // The draft moved on while the reads ran.
                if !receipt_matches(self.draft_branch_intent().as_ref(), Some(&intent)) {
                    return;
                }
                let (branches, status) = match result {
                    Ok(reads) => reads,
                    Err(message) => {
                        self.toast(crate::toast::ToastKind::Error, &message, None, cx);
                        return;
                    }
                };
                let label = self.draft_project().map(|p| p.label.clone());
                let sessions = self.branch_active_sessions(&intent.directory);
                match crate::draft_branch::preflight(
                    &intent,
                    &branches,
                    &status,
                    label.as_deref(),
                    sessions,
                ) {
                    Preflight::Ready => {
                        if let Some(draft) = self.draft.as_mut() {
                            draft.receipt = Some(intent);
                        }
                        self.submit(window, cx);
                    }
                    Preflight::Toast(message) => {
                        if let Some(live) = self.live.as_mut() {
                            live.load_branches(&intent.directory);
                        }
                        self.toast(crate::toast::ToastKind::Error, &message, None, cx);
                    }
                    Preflight::Confirm(pending) => self.draft_ui.checkout = Some(pending),
                }
            }
            crate::live::BranchReply::Checkout { pending, outcome } => {
                let current = self.draft_ui.checkout.as_ref().is_some_and(|p| {
                    p.is_checking()
                        && p.directory == pending.directory
                        && p.branch == pending.branch
                });
                if !current {
                    return;
                }
                // `refreshAfterCheckout`.
                if let Some(live) = self.live.as_mut() {
                    live.ensure_git_status(&pending.directory, true);
                    live.load_branches(&pending.directory);
                }
                match outcome {
                    Ok(()) => {
                        self.draft_ui.checkout = None;
                        if let Some(draft) = self.draft.as_mut() {
                            draft.receipt = Some(crate::draft_branch::BranchIntent {
                                directory: pending.directory,
                                branch: pending.branch,
                            });
                        }
                        self.submit(window, cx);
                    }
                    Err(failed) => self.draft_ui.checkout = Some(failed),
                }
            }
        }
        cx.notify();
    }

    /// The draft's worktree intent (`worktreeIntent`): its project, folder and start branch.
    fn draft_worktree_intent(&self) -> Option<crate::worktree_tasks::WorktreeIntent> {
        let draft = self.draft.as_ref()?;
        Some(crate::worktree_tasks::WorktreeIntent {
            project_root: self.draft_project()?.directory.clone(),
            source_directory: draft.directory.clone(),
            start_ref: draft.worktree_from.clone()?,
        })
    }

    /// Open the draft in `directory` (`openNewSessionDraft({ directoryOverride })`), or move
    /// the open draft there.
    pub fn open_draft_in(&mut self, directory: &str, cx: &mut Context<Self>) {
        match self.draft.as_mut() {
            Some(draft) if !draft.creating => {
                if draft.directory != directory {
                    draft.directory = directory.to_string();
                    draft.branch = None;
                    draft.worktree_from = None;
                    draft.receipt = None;
                }
            }
            Some(_) => return,
            None => self.draft = Some(crate::draft::Draft::new(Some(directory))),
        }
        if let Some(live) = self.live.as_mut() {
            live.open_session(None);
            live.ensure_git_status(directory, false);
            live.load_branches(directory);
        }
        self.model.selected_session = None;
        cx.notify();
    }

    /// A New worktree send (`draftWorktreeCreation.request`): start the task with the send's
    /// snapshot, toast "Worktree queued" and open a fresh draft so the user can go on. The
    /// session is created when the worktree is ready.
    fn queue_worktree(
        &mut self,
        intent: crate::worktree_tasks::WorktreeIntent,
        first: crate::draft::FirstSend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::worktree_tasks::{Begin, FailedSend, now_ms};
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let effective =
            self.controls
                .choices
                .effective(crate::draft::DRAFT_KEY, None, None, providers);
        let title = match &first {
            crate::draft::FirstSend::Prompt(text) => {
                Some(crate::draft::derive_session_title(text, 50)).filter(|t| !t.is_empty())
            }
            crate::draft::FirstSend::Shell { .. } => None,
        };
        // React keys the task by the draft's id, so every send gets its own worktree.
        let now = now_ms();
        self.task_counter += 1;
        let task_id = format!("draft-{now}-{}", self.task_counter);
        let prompt = first.text().to_string();
        let failed = FailedSend::new(prompt.clone(), &[]);
        let Begin::Started(run) = live
            .tasks()
            .begin(Some(&task_id), &intent, Some(failed), now)
        else {
            return;
        };
        self.worktree_sends.push(WorktreeSend {
            key: run.key.clone(),
            title,
            model: effective.model,
            thinking: effective.thinking,
            first,
            failed_send: run.failed_send.clone(),
        });
        live.create_worktree(run, prompt);
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.toast(crate::toast::ToastKind::Info, "Worktree queued", None, cx);
        // `openNewSessionDraft`: a fresh draft in the same folder.
        self.draft = Some(crate::draft::Draft::new(Some(&intent.source_directory)));
        cx.notify();
    }

    /// A worktree run ended: create its session in the worktree, or report the failure.
    fn on_worktree_done(&mut self, done: crate::live::WorktreeDone, cx: &mut Context<Self>) {
        let now = crate::worktree_tasks::now_ms();
        let send = self
            .worktree_sends
            .iter()
            .position(|s| s.key == done.run.key)
            .map(|i| self.worktree_sends.remove(i));
        let Some(live) = self.live.as_mut() else {
            return;
        };
        live.tasks().finish(&done.run);
        match done.result {
            Ok(receipt) => {
                if !live.tasks().complete(&done.run, &receipt, now) {
                    return;
                }
                // `WorktreeCreationToasts`: a task with nothing left to send announces itself
                // once (a send's task is settled by its prompt instead).
                let ready = {
                    let mut tasks = live.tasks();
                    let fresh = tasks.get_entry_by_key(&done.run.key).is_some_and(|e| {
                        !e.notification_sent && e.state.is_none() && e.failed_send.is_none()
                    });
                    if fresh {
                        tasks.mark_notification_sent(&done.run.key, now);
                    }
                    fresh
                };
                if ready {
                    let description = if receipt.branch.is_empty() {
                        receipt.path.clone()
                    } else {
                        receipt.branch.clone()
                    };
                    self.toast(
                        crate::toast::ToastKind::Success,
                        "Worktree ready",
                        Some(&description),
                        cx,
                    );
                }
                let Some(live) = self.live.as_mut() else {
                    return;
                };
                let Some(send) = send else {
                    return;
                };
                let task = send.failed_send.map(|failed_send| crate::draft::TaskSend {
                    key: send.key.clone(),
                    failed_send,
                });
                live.create_session(
                    &receipt.path,
                    send.title,
                    send.model,
                    send.thinking,
                    None,
                    crate::draft::Then {
                        first: send.first,
                        task,
                        draft: None,
                    },
                );
            }
            Err(message) => {
                if live.tasks().fail(&done.run, &message, now) {
                    self.toast(
                        crate::toast::ToastKind::Error,
                        "Worktree creation failed",
                        Some(
                            "Your prompt was kept in Background tasks. Use Restore draft to retry.",
                        ),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    /// A worktree send's session exists (or failed to): send its first message without opening
    /// it, and settle the task (`markWorktreePromptSucceeded` / `markWorktreePromptFailed`).
    fn on_worktree_session(
        &mut self,
        created: Result<String, Option<String>>,
        then: crate::draft::Then,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = then.task else {
            return;
        };
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let now = crate::worktree_tasks::now_ms();
        let sent = created.and_then(|id| match then.first {
            crate::draft::FirstSend::Prompt(text) => live
                .send(
                    &id,
                    &text,
                    pc_protocol::enums::SendKind::Prompt,
                    (None, None),
                    None,
                    None,
                )
                .map(|_| ())
                .map_err(|refused| Some(format!("{refused:?}"))),
            crate::draft::FirstSend::Shell {
                command,
                exclude_from_context,
            } => {
                live.run_bash(&id, &command, exclude_from_context);
                Ok(())
            }
        });
        match sent {
            Ok(()) => {
                live.tasks()
                    .mark_prompt_succeeded(&task.key, &task.failed_send);
            }
            Err(message) => {
                let message = message.unwrap_or_else(|| "Prompt failed to send.".into());
                live.tasks()
                    .mark_prompt_failed(&task.key, &task.failed_send, &message, now);
                self.toast(
                    crate::toast::ToastKind::Error,
                    "Prompt failed to send",
                    Some("Your prompt was kept in Background tasks. Use Restore draft to retry."),
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// The dialog's confirm: re-check the target and the active sessions, then check out.
    pub fn confirm_branch_checkout(&mut self, cx: &mut Context<Self>) {
        use crate::draft_branch::{begin_checking, can_confirm, failure, receipt_matches};
        let Some(pending) = self.draft_ui.checkout.clone() else {
            return;
        };
        if !can_confirm(&pending) {
            return;
        }
        let intent = crate::draft_branch::BranchIntent {
            directory: pending.directory.clone(),
            branch: pending.branch.clone(),
        };
        if !self.draft_open()
            || !receipt_matches(self.draft_branch_intent().as_ref(), Some(&intent))
        {
            self.draft_ui.checkout = Some(failure(
                &pending,
                "The draft target changed. Press Send again to review the branch.",
                true,
                false,
                Some(None),
            ));
            cx.notify();
            return;
        }
        let latest = self.branch_active_sessions(&pending.directory);
        if let Some(review) = crate::draft_branch::review_active_sessions(&pending, latest) {
            self.draft_ui.checkout = Some(review);
            cx.notify();
            return;
        }
        let checking = begin_checking(&pending);
        if let Some(live) = self.live.as_mut() {
            live.branch_checkout(checking.clone());
        }
        self.draft_ui.checkout = Some(checking);
        cx.notify();
    }

    /// Cancel or Close: drop the dialog (a checkout in flight finishes unseen).
    pub fn cancel_branch_checkout(&mut self, cx: &mut Context<Self>) {
        if self.draft_ui.checkout.take().is_some() {
            cx.notify();
        }
    }

    /// `handleDraftBranchChange`: the draft will check this branch out before its first send;
    /// picking the current branch drops the intent.
    pub fn choose_draft_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        self.draft_ui.branch_open = false;
        let current = self.draft_current_branch();
        if let Some(draft) = self.draft.as_mut().filter(|d| !d.creating) {
            let branch = branch.trim().to_string();
            if !branch.is_empty() && !branch.starts_with("remotes/") {
                if draft.worktree_from.is_some() {
                    draft.worktree_from = Some(branch);
                } else {
                    draft.branch = (current.as_deref() != Some(branch.as_str())).then_some(branch);
                }
            }
        }
        cx.notify();
    }

    /// New worktree (`handleWorktreeModeChange`): on, the worktree starts from the shown
    /// branch; off, that branch becomes a checkout again unless it is the current one.
    pub fn toggle_draft_worktree(&mut self, cx: &mut Context<Self>) {
        let current = self.draft_current_branch();
        // `selectedBranchName`: the picked branch, else the current one (never "Detached HEAD").
        let Some(shown) = self.draft.as_ref().and_then(|d| {
            d.worktree_from
                .clone()
                .or_else(|| d.branch.clone())
                .or_else(|| current.clone())
        }) else {
            return;
        };
        if self.draft_project().is_none() {
            return;
        }
        if let Some(draft) = self.draft.as_mut().filter(|d| !d.creating) {
            if draft.worktree_from.take().is_some() {
                draft.branch = (current.as_deref() != Some(shown.as_str())).then_some(shown);
            } else {
                draft.branch = None;
                draft.worktree_from = Some(shown);
            }
            draft.receipt = None;
            cx.notify();
        }
    }

    /// The draft folder's checked-out branch (`currentBranch`), from its git status.
    fn draft_current_branch(&self) -> Option<String> {
        let directory = &self.draft.as_ref()?.directory;
        let status = self.live.as_ref()?.git.status(directory)?;
        status
            .current()
            .filter(|b| *b != "HEAD")
            .map(str::to_string)
    }

    /// The branch select's options and the shown branch.
    fn draft_branch_options(&self) -> (Vec<String>, Option<String>) {
        let selected = self.draft_branch();
        let all = self
            .draft
            .as_ref()
            .zip(self.live.as_ref())
            .and_then(|(d, l)| l.branches.get(&d.directory))
            .map(|b| b.all.as_slice())
            .unwrap_or_default();
        (
            crate::draft::branch_options(all, selected.as_deref()),
            selected,
        )
    }

    /// Keys while a draft select is open (base-ui's list navigation): Up and Down move the
    /// highlight (without wrapping), Home and End jump, Enter or Space picks, and typing jumps
    /// to an item starting with what was typed. `true` when the key was the select's.
    fn draft_menu_key(&mut self, keystroke: &gpui_kit::Keystroke, cx: &mut Context<Self>) -> bool {
        let ui = &self.draft_ui;
        if !(ui.folder_open || ui.branch_open) {
            return false;
        }
        let m = &keystroke.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return false;
        }
        let folders = ui.folder_open.then(|| self.draft_folder_options());
        let branches = ui.branch_open.then(|| self.draft_branch_options());
        let now = std::time::Instant::now();
        let typed = match keystroke.key.as_str() {
            "space" => Some(" "),
            _ => keystroke
                .key_char
                .as_deref()
                .filter(|c| c.chars().all(|c| !c.is_control())),
        };
        if let Some(ch) = typed {
            let (labels, selected): (Vec<String>, Option<usize>) = match (&folders, &branches) {
                (Some(f), _) => (
                    f.iter()
                        .map(|o| {
                            o.project.as_ref().map_or_else(
                                || crate::draft_view::HOME_LABEL.to_string(),
                                |p| p.0.clone(),
                            )
                        })
                        .collect(),
                    f.iter().position(|o| o.selected),
                ),
                (None, Some((b, sel))) => {
                    (b.clone(), b.iter().position(|x| Some(x) == sel.as_ref()))
                }
                _ => (Vec::new(), None),
            };
            let highlight = self.draft_ui.highlight;
            if let Some(found) = self
                .draft_ui
                .typeahead
                .key(ch, &labels, selected, highlight, now)
            {
                if found.is_some() {
                    self.draft_ui.highlight = found;
                    cx.notify();
                }
                return true;
            }
        }
        if m.shift {
            return false;
        }
        let key = keystroke.key.as_str();
        let branches = branches.map(|b| b.0);
        let len = folders
            .as_ref()
            .map_or_else(|| branches.as_ref().map_or(0, Vec::len), Vec::len);
        if len == 0 {
            return matches!(key, "up" | "down" | "home" | "end" | "enter" | "space");
        }
        let current = self.draft_ui.highlight.filter(|&i| i < len);
        let next = match key {
            "down" => Some(current.map_or(0, |i| (i + 1).min(len - 1))),
            "up" => Some(current.map_or(len - 1, |i| i.saturating_sub(1))),
            "home" => Some(0),
            "end" => Some(len - 1),
            "enter" | "space" => {
                if let Some(i) = current {
                    if let Some(o) = folders.and_then(|f| f.into_iter().nth(i)) {
                        self.choose_draft_folder(o.directory, cx);
                    } else if let Some(b) = branches.and_then(|b| b.into_iter().nth(i)) {
                        self.choose_draft_branch(b, cx);
                    }
                }
                return true;
            }
            _ => return false,
        };
        self.draft_ui.highlight = next;
        cx.notify();
        true
    }

    /// The branch select's popup: the folder's local branches, the shown one selected.
    fn draft_branch_menu(&self, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        let directory = &self.draft.as_ref()?.directory;
        let live = self.live.as_ref()?;
        let (options, selected) = self.draft_branch_options();
        let loading = live.branches_loading.contains(directory)
            && live
                .branches
                .get(directory)
                .is_none_or(|b| b.all.is_empty());
        Some(crate::draft_view::branch_menu(
            options,
            selected.as_deref(),
            loading,
            &self.draft_ui,
            cx,
        ))
    }

    /// The folder select's options: "Don't work in a folder", then every project.
    pub(crate) fn draft_folder_options(&self) -> Vec<crate::draft_view::FolderOption> {
        let current = self
            .draft
            .as_ref()
            .map(|d| d.directory.trim_end_matches('/'));
        let home = crate::draft::GLOBAL_SESSION_DIRECTORY;
        std::iter::once(crate::draft_view::FolderOption {
            directory: home.to_string(),
            project: None,
            worktree: false,
            selected: current == Some(home),
        })
        .chain(self.model.projects.iter().flat_map(|p| {
            // `buildDraftTargetProjects`: each project, then its linked worktrees.
            let worktrees = self
                .live
                .as_ref()
                .map(|l| l.worktrees.linked_worktrees(&p.directory))
                .unwrap_or_default();
            std::iter::once(crate::draft_view::FolderOption {
                directory: p.directory.clone(),
                project: Some((p.label.clone(), p.icon.clone())),
                worktree: false,
                selected: current == Some(p.directory.trim_end_matches('/')),
            })
            .chain(
                worktrees
                    .into_iter()
                    .map(|w| crate::draft_view::FolderOption {
                        selected: current == Some(w.path.trim_end_matches('/')),
                        project: Some((worktree_label(&w), None)),
                        directory: w.path,
                        worktree: true,
                    }),
            )
        }))
        .collect()
    }

    /// A starter chip: its text goes in front of the draft, the caret after it, and the
    /// editor takes focus.
    pub(crate) fn session_directory(&self) -> Option<String> {
        if self.draft_open() {
            return self.draft.as_ref().map(|d| d.directory.clone());
        }
        let live = self.live.as_ref()?;
        let id = live.store.selected()?;
        Some(live.store.catalog().get(id)?.directory.clone())
    }

    /// The palette's rows for the open session (`None` while loading or closed).
    fn palette_rows(&self) -> Option<Vec<crate::composer_data::CommandItem>> {
        let directory = self.session_directory()?;
        let live = self.live.as_ref()?;
        self.autocomplete.commands(
            live.commands.get(&directory).map(Vec::as_slice),
            live.store.selected().is_some(),
        )
    }

    /// A navigation key while the composer is focused; `true` when the picker took it.
    fn autocomplete_key(
        &mut self,
        key: crate::autocomplete::Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::autocomplete::Key;
        if self.autocomplete.open().is_none()
            || !gpui_kit::Focusable::focus_handle(self.composer.read(cx), cx).is_focused(window)
        {
            return false;
        }
        let mention = self
            .autocomplete
            .open()
            .is_some_and(|t| t.kind == crate::composer_data::TriggerKind::Mention);
        if mention {
            let total = self.autocomplete.mentions().map_or(0, |r| r.len());
            match key {
                Key::Escape => self.autocomplete.close(),
                Key::Up | Key::Down => self.autocomplete.step(key == Key::Down, total),
                Key::Accept if total > 0 => {
                    let index = self.autocomplete.selected % total;
                    self.accept_mention(index, window, cx);
                }
                Key::Accept => {}
            }
            cx.notify();
            return true;
        }
        let rows = self.palette_rows();
        let total = rows.as_ref().map_or(0, Vec::len);
        match key {
            Key::Escape => self.autocomplete.close(),
            Key::Up | Key::Down => self.autocomplete.step(key == Key::Down, total),
            Key::Accept => {
                let Some(item) = rows.and_then(|r| r.into_iter().nth(self.autocomplete.selected))
                else {
                    // Nothing to pick: the key is still the picker's, as in React.
                    return true;
                };
                self.accept_command(&item, window, cx);
            }
        }
        cx.notify();
        true
    }

    /// `handleCommandSelect`: the message becomes `/<invocation> ` with the caret at its end.
    pub fn accept_command(
        &mut self,
        item: &crate::composer_data::CommandItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = crate::composer_data::accept_command(&item.invocation);
        self.set_composer(&edit, window, cx);
    }

    /// Drain one frame's slice of the inbox before drawing.
    fn pump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pump_local();
        self.check_auth_rejected(cx);
        let directory = self.session_directory();
        let starters_scope = self.draft_open().then(|| {
            let draft = self
                .draft
                .as_ref()
                .map(|d| d.directory.clone())
                .unwrap_or_default();
            (draft, self.draft_project().map(|p| p.directory.clone()))
        });
        let Some(live) = self.live.as_mut() else {
            return;
        };
        live.ensure_composer_data();
        // The draft's folder's plugin switches.
        if let Some((folder, _)) = &starters_scope {
            live.ensure_plugins(folder);
        }
        // `useDraftStarters`' effects: the draft folder's prompts, and its project's starters
        // whenever the project changes.
        if let Some((folder, project)) = &starters_scope
            && self.starters_for.as_ref() != starters_scope.as_ref()
        {
            let new_project = self.starters_for.as_ref().map(|s| &s.1) != Some(project);
            live.load_starters(folder, project.as_deref(), new_project);
            self.starters_for = starters_scope.clone();
        }
        let drained = live.drain(true);
        crate::frame_log::drain(None, drained.remaining);
        // The sidebar's turn starts outlive a restart.
        if live.store.activity_persist_due() {
            let payload = live.store.export_persisted();
            self.persist.save_activity(live.http().base_url(), payload);
        }
        if !self.theme_locked
            && let Some(prefs) = &live.theme_prefs
        {
            let system_dark = matches!(
                window.appearance(),
                gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
            );
            let theme = prefs.resolve(&live.themes, system_dark);
            if theme.metadata.id != pc_ui::Ui::get(cx).palette.theme_id {
                log::info!("theme: {}", theme.metadata.id);
                pc_ui::Ui::set_theme(theme, cx);
                crate::composer::sync_editor_theme(cx);
            }
        }
        if directory != self.git_for {
            self.git_for = directory.clone();
            if let Some(directory) = &directory {
                live.activate_directory(directory);
            }
            if let Some(directory) = &directory {
                live.ensure_git_status(directory, false);
            }
        }
        if drained.transcript
            && let Some(id) = live.store.selected().map(str::to_string)
            && let Some(t) = live.store.transcript(&id)
            && self.tool_watch.observe(&id, t.messages())
            && let Some(directory) = &directory
        {
            live.ensure_git_status(directory, true);
        }
        if drained.transcript
            && let Some(id) = live.store.selected().map(str::to_string)
        {
            let t = live.store.transcript(&id);
            self.controls.choices.reconcile(
                &id,
                t.and_then(|t| t.model()),
                t.and_then(|t| t.thinking()),
            );
        }
        if drained.catalog || drained.transcript {
            self.model = live.shell_model(&self.model);
        }
        if drained.remaining > 0 {
            window.request_animation_frame();
        }
        let notices = std::mem::take(&mut live.notices);
        let created = std::mem::take(&mut live.created);
        let branch_replies = std::mem::take(&mut live.branch_replies);
        let git_ops = std::mem::take(&mut live.git_ops);
        let git_diffs = std::mem::take(&mut live.git_diffs);
        let worktree_done = std::mem::take(&mut live.worktree_done);
        let prepared = std::mem::take(&mut live.prepared);
        let uploads = std::mem::take(&mut live.uploads);
        for notice in notices {
            self.show_notice(notice, window, cx);
        }
        for c in created {
            self.on_created(c, window, cx);
        }
        for reply in branch_replies {
            self.on_branch_reply(reply, window, cx);
        }
        for reply in git_ops {
            self.on_git_op(reply, window, cx);
        }
        for reply in git_diffs {
            self.on_git_diff(reply, cx);
        }
        for done in worktree_done {
            self.on_worktree_done(done, cx);
        }
        for done in prepared {
            self.on_prepared(done, cx);
        }
        self.on_uploads(uploads, cx);
        if !self.attachments.list.items().is_empty() {
            self.expire_attachments(cx);
        }
        self.drive_draft(cx);
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let dialog_news = drained.transcript || !live.dialog_results.is_empty();
        let queue_news = !live.queued_results.is_empty()
            || !live.receipts.is_empty()
            || self.queue.waiting_on_hydration();
        for project in &mut self.model.projects {
            project.icon = self.icons.project(live.http(), &project.directory);
        }
        if drained.catalog || drained.transcript || queue_news {
            self.settle_queue(cx);
        }
        let selected = self.selected_session();
        if dialog_news || selected != self.dialogs_for {
            self.dialogs_for = selected;
            self.settle_dialogs(window, cx);
            self.sync_dialogs(window, cx);
        }
    }

    pub fn scroll_to(&mut self, y: f32) {
        self.pending_scroll = Some(y);
        self.timeline.measure_all = true;
    }

    /// The open transcript: the store's selected session, or the `--detail` one.
    fn transcript(&self) -> Option<&Transcript> {
        match &self.live {
            Some(live) => live
                .store
                .selected()
                .and_then(|id| live.store.transcript(id)),
            None => self.transcript.as_ref(),
        }
    }

    /// One list item, built only when it is in or near the viewport.
    fn render_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (rows, items) = self.timeline.snapshot();
        let Some(item) = items.get(ix) else {
            return div().into_any_element();
        };
        let dark = Ui::get(cx).palette.dark;
        let mut logos = timeline::Logos::new();
        if let Some(provider) = timeline::item_provider(item, &rows)
            && let Some(image) = self.icons.logo(&provider, dark)
        {
            logos.insert(provider, image);
        }
        let Some(t) = self.transcript() else {
            return div().into_any_element();
        };
        let c = timeline::ItemCx {
            rows: &rows,
            t,
            logos: &logos,
            now: now_ms(),
            viewport_height: f32::from(window.viewport_size().height),
            hovered: self.hovered_assistant.as_deref(),
            reveal: &self.timeline.reveal,
            bash_scroll: &self.timeline.bash_scroll,
            scale: window.scale_factor(),
            files_open: self.message_files.open_for(),
            ix: ix as u32,
            live: self.live_labels.current(),
            pad: pc_ui::tokens::chrome::chat_column_padding(
                f32::from(window.viewport_size().width),
                Ui::get(cx).spacing.padding_scale,
            ),
            notices: crate::notice_row::NoticeCx {
                open: &self.timeline.notices_open,
                local_links: self
                    .live
                    .as_ref()
                    .is_some_and(|l| pc_ext::open_request::is_loopback_url(l.runtime_key())),
            },
            arrivals: &self.timeline.arrivals,
        };
        // Each item is a layout root; this wrapper gives the column (`mx_auto`) a parent to centre in.
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(timeline::render_item(item, &c, cx))
            .into_any_element()
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar.toggle(std::time::Instant::now());
        cx.notify();
    }

    pub fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        self.draft = None;
        if let Some(live) = self.live.as_mut() {
            live.open_session(Some(&id));
        }
        self.model.selected_session = Some(id);
        cx.notify();
    }

    pub fn select_project(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.model.selected_project = id;
        cx.notify();
    }

    /// Open every turn's activity rail (parity captures).
    pub fn expand_all(&mut self) {
        self.timeline.expand_all = true;
    }

    /// Draw again when the reveal needs it: every frame while words fade, otherwise one timer
    /// for the next word boundary (no redraws for sub-word progress).
    fn schedule_reveal(
        &mut self,
        schedule: crate::reveal::Schedule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if schedule.animate {
            window.request_animation_frame();
            self.reveal_timer = None;
        } else if let Some(secs) = schedule.wake {
            let delay = std::time::Duration::from_secs_f64(secs.max(0.0));
            self.reveal_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        } else {
            self.reveal_timer = None;
        }
    }

    /// The composer has text and there is a session to send it to.
    /// The composer's mode for the open session; opening another session leaves shell
    /// mode (`onIdentityChange`).
    pub(crate) fn input_mode(&self) -> crate::input_mode::InputMode {
        if self.input_mode.0.is_some() && self.input_mode.0 == self.composer_key() {
            self.input_mode.1
        } else {
            Default::default()
        }
    }

    fn set_input_mode(&mut self, mode: crate::input_mode::InputMode, cx: &mut Context<Self>) {
        self.input_mode = (self.composer_key(), mode);
        cx.notify();
    }

    /// Escape leaves shell mode; Backspace in an empty editor undoes one `!`
    /// (`useComposerKeyNavigation`). Only while the composer has focus.
    fn input_mode_key(
        &mut self,
        keystroke: &gpui_kit::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mode = self.input_mode();
        if !mode.is_shell()
            || keystroke.modifiers.modified()
            || !gpui_kit::Focusable::focus_handle(self.composer.read(cx), cx).is_focused(window)
        {
            return false;
        }
        let next = match keystroke.key.as_str() {
            "escape" => crate::input_mode::InputMode::Normal,
            "backspace" if self.composer.read(cx).value().is_empty() => {
                match mode.backspace_empty() {
                    Some(next) => next,
                    None => return false,
                }
            }
            _ => return false,
        };
        self.set_input_mode(next, cx);
        true
    }

    /// A failure as a toast. A refused shell command goes back into the composer when the
    /// composer is still empty and on that session (ChatInput's draft restore).
    fn show_notice(
        &mut self,
        notice: crate::live::Notice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match notice {
            crate::live::Notice::ShellFailed {
                session,
                command,
                exclude_from_context,
                message,
            } => {
                let empty = self.composer.read(cx).value().trim().is_empty();
                if empty && self.selected_session().as_deref() == Some(session.as_str()) {
                    self.set_input_mode(
                        crate::input_mode::InputMode::Shell {
                            exclude_from_context,
                        },
                        cx,
                    );
                    self.composer
                        .update(cx, |state, cx| state.set_value(command, window, cx));
                }
                self.toast(crate::toast::ToastKind::Error, &message, None, cx);
            }
            crate::live::Notice::SendFailed {
                session,
                text,
                title,
                description,
            } => {
                // `setMessage(inputSnapshot.message)` while the composer is still empty.
                let empty = self.composer.read(cx).value().trim().is_empty();
                if empty && self.selected_session().as_deref() == Some(session.as_str()) {
                    let cursor = text.len();
                    self.set_composer(&crate::composer_data::Edit { text, cursor }, window, cx);
                }
                self.toast(
                    crate::toast::ToastKind::Error,
                    &title,
                    description.as_deref(),
                    cx,
                );
            }
        }
    }

    /// Run the composer's text as a shell command (`!cmd`): never a prompt, never queued,
    /// whatever the turn is doing.
    fn run_shell_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.selected_session() else {
            return;
        };
        let exclude = self.input_mode().excludes_from_context();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        live.run_bash(&session, text, exclude);
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.jump_to_latest(cx);
        cx.notify();
    }

    /// The open session's folder's uncommitted changes (`hasPendingChanges` when any).
    fn changed_files(&self) -> Vec<crate::git_changes::ChangedFile> {
        self.git_for
            .as_deref()
            .and_then(|directory| self.live.as_ref()?.git.status(directory))
            .map(crate::git_changes::changed_files)
            .unwrap_or_default()
    }

    /// The rail with the Git button's count of changed files (`gitStatus.files.length` in a
    /// repository).
    /// The Context rail item's usage, from the open session's transcript.
    fn rail_usage(&self) -> crate::context_usage::RailUsage {
        let live = self.live.as_ref();
        let session = self.selected_session();
        let t = live
            .zip(session.as_deref())
            .and_then(|(l, s)| l.store.transcript(s));
        let providers = live.and_then(|l| l.providers.as_deref()).unwrap_or(&[]);
        let fallback = session.as_deref().and_then(|s| {
            self.controls
                .choices
                .effective(
                    s,
                    t.and_then(|t| t.model()),
                    t.and_then(|t| t.thinking()),
                    providers,
                )
                .model
        });
        crate::context_usage::rail_usage(
            t.map(|t| t.messages()).unwrap_or(&[]),
            providers,
            fallback.as_ref(),
            false,
        )
    }

    /// The chat and panel row's width: the window less the sidebar and the rail.
    pub(crate) fn panel_area(&self, window: &Window) -> f32 {
        let sidebar = self
            .sidebar
            .layout(std::time::Instant::now())
            .map_or(0., |l| l.width);
        (f32::from(window.viewport_size().width) - sidebar - pc_ui::tokens::chrome::RAIL_WIDTH)
            .max(0.)
    }

    fn rail_items(&self) -> [rail::RailItem; 5] {
        let mut items = rail::DEFAULT_ITEMS;
        let count = self
            .git_for
            .as_deref()
            .and_then(|directory| self.live.as_ref()?.git.status(directory))
            .filter(|s| s.is_repository())
            .map(|s| s.files.len() as u32);
        if let Some(git) = items.iter_mut().find(|i| i.id == "git") {
            git.badge = count;
        }
        items
    }

    pub(crate) fn toggle_changes(
        &mut self,
        press: Option<gpui_kit::Point<gpui_kit::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if press.is_some() && self.changes_closed_at.take() == press {
            return;
        }
        self.changes_open = !self.changes_open;
        cx.notify();
    }

    pub(crate) fn close_changes(&mut self, cx: &mut Context<Self>) {
        self.close_changes_from(None, cx);
    }

    /// Close the popover; `press` is the outside press that did it.
    pub(crate) fn close_changes_from(
        &mut self,
        press: Option<gpui_kit::Point<gpui_kit::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if self.changes_open {
            self.changes_open = false;
            self.changes_closed_at = press;
            cx.notify();
        }
    }

    fn can_send(&self, cx: &gpui_kit::App) -> bool {
        let target = self.live.is_some()
            && (self.selected_session().is_some()
                || (self.draft_open() && self.draft.as_ref().is_some_and(|d| !d.creating)));
        let has_content = !self.composer.read(cx).value().trim().is_empty()
            || (!self.attachments.list.items().is_empty() && !self.input_mode().is_shell());
        target
            && has_content
            && !self.attachments_block_send()
            && (self.model_selected() || self.shell_runs_without_model())
    }

    /// The open session's lifecycle, if it is resident.
    pub(crate) fn lifecycle(&self) -> Option<pc_sync::Lifecycle> {
        let live = self.live.as_ref()?;
        let id = live.store.selected()?;
        Some(live.store.transcript(id)?.lifecycle().clone())
    }

    fn action(&self, cx: &gpui_kit::App) -> composer::Action {
        composer::Action {
            can_send: self.can_send(cx),
            can_abort: self.lifecycle().is_some_and(|l| pc_sync::can_abort(&l)),
            shell: self.input_mode().is_shell(),
        }
    }

    /// Stop the running turn. Nothing changes locally: `session.interrupted` settles it.
    pub fn abort(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.selected_session() else {
            return;
        };
        if let Some(live) = self.live.as_mut() {
            live.abort(&session);
        }
        self.note_abort(&session);
        cx.notify();
    }

    /// The follow-up button while a turn runs (`handleQueueMessage`): into the queue.
    pub fn queue_follow_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if self.input_mode().is_shell() {
            if !text.is_empty() {
                self.run_shell_command(&text, window, cx);
            }
            return;
        }
        if !text.is_empty() {
            self.enqueue_draft(&text, window, cx);
        }
    }

    /// Send the composer's text to the open session, clear it and follow the reply
    /// (`scrollToBottomOnSend`).
    /// The selected session failed to load with `SESSION_IN_USE`.
    pub(crate) fn session_in_use(&self) -> bool {
        self.live
            .as_ref()
            .and_then(Live::load_failure)
            .is_some_and(|f| f.code == Some(pc_protocol::enums::ErrorCode::SessionInUse))
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_as(None, window, cx);
    }

    /// `handlePrimaryAction` with `kind: None`; a forced kind otherwise. A message the
    /// route holds goes to the client-side queue (`messageQueueStore`).
    fn submit_as(
        &mut self,
        kind: Option<pc_protocol::enums::SendKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).value().trim().to_string();
        let shell_mode = self.input_mode().is_shell();
        let with_files = !shell_mode && !self.attachments.list.items().is_empty();
        if (text.is_empty() && !with_files) || self.session_in_use() {
            return;
        }
        // `areAttachmentsReadyToSend`: uploads finish (or are removed) first.
        if with_files && self.attachments_block_send() {
            return;
        }
        if !self.model_selected() && !self.shell_runs_without_model() {
            self.toast(
                crate::toast::ToastKind::Error,
                "Select a provider and model before sending a message.",
                None,
                cx,
            );
            return;
        }
        if self.draft_open() {
            let first = match self.input_mode() {
                crate::input_mode::InputMode::Shell {
                    exclude_from_context,
                } => crate::draft::FirstSend::Shell {
                    command: text.clone(),
                    exclude_from_context,
                },
                _ => crate::draft::FirstSend::Prompt(text.clone()),
            };
            // New worktree: the worktree builds in Background tasks and the session follows.
            if let Some(intent) = self.draft_worktree_intent() {
                self.queue_worktree(intent, first, window, cx);
                return;
            }
            // `useDraftBranchCheckout`: a picked branch is checked out (after the preflight and,
            // when it changes anything, the dialog) before the session is created.
            if let Some(intent) = self.draft_branch_intent()
                && let Some(draft) = self.draft.as_mut()
                && !crate::draft_branch::receipt_matches(Some(&intent), draft.receipt.as_ref())
            {
                if self.draft_ui.checkout.is_none()
                    && !draft.preflighting
                    && let Some(live) = self.live.as_mut()
                {
                    draft.preflighting = true;
                    live.branch_preflight(intent);
                }
                return;
            }
            if with_files {
                let refs = self
                    .attachments
                    .list
                    .to_refs(attachments_now())
                    .unwrap_or_default();
                self.first_attachments = Some(refs);
                self.attachments.list.take_all();
            }
            self.create_from_draft(first, window, cx);
            return;
        }
        if self.input_mode().is_shell() {
            self.run_shell_command(&text, window, cx);
            return;
        }
        let kind = match kind {
            Some(kind) => kind,
            None => {
                let lifecycle = self.lifecycle().unwrap_or_default();
                match pc_sync::route_submit(&lifecycle, self.queue.queue.follow_up_behavior()) {
                    pc_sync::SendRoute::Send(kind) => kind,
                    // The client queue keeps text only; attachments wait in the composer.
                    pc_sync::SendRoute::HoldInClientQueue if with_files => return,
                    pc_sync::SendRoute::HoldInClientQueue => {
                        self.enqueue_draft(&text, window, cx);
                        return;
                    }
                }
            }
        };
        let Some(session) = self.selected_session() else {
            return;
        };
        let (model, thinking) = self.committed(&session);
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let effective =
            self.controls
                .choices
                .effective(&session, model.as_ref(), thinking.as_ref(), providers);
        let commit = selection::commits(&effective, model.as_ref(), thinking.as_ref());
        let refs = with_files
            .then(|| self.attachments.list.to_refs(attachments_now()).ok())
            .flatten();
        match live.send_with(&session, &text, kind, commit, None, None, refs) {
            Ok(()) => {
                if with_files {
                    self.attachments.list.take_all();
                }
                self.composer
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.jump_to_latest(cx);
            }
            Err(refused) => log::warn!(
                "send refused: {refused:?} (hydration {:?})",
                live.store.hydration(&session)
            ),
        }
        cx.notify();
    }

    /// `useOlderHistoryDemand`: within 1.5 viewports of the top, or with the transcript not
    /// filling the viewport, ask for the page before the oldest resident message. The list keeps
    /// its anchor when the page is spliced in above it; a page that adds nothing visible is
    /// followed by the next one on the following frame.
    fn demand_older(&mut self, window: &mut Window) {
        const NEAR_TOP_VIEWPORTS: f32 = 1.5;
        let Some(id) = self.selected_session() else {
            return;
        };
        let Some(live) = self.live.as_mut() else {
            return;
        };
        if !live.has_older(&id) {
            return;
        }
        let list = &self.timeline.list;
        let height = f32::from(list.viewport_bounds().size.height);
        if height <= 0.0 {
            // Not laid out yet: look again once it is.
            window.request_animation_frame();
            return;
        }
        let top = -f32::from(list.scroll_px_offset_for_scrollbar().y);
        if (top - self.older_scroll_seen).abs() > 0.5 {
            self.older_scroll_seen = top;
            live.retry_older();
        }
        let max = f32::from(list.max_offset_for_scrollbar().y);
        if top < height * NEAR_TOP_VIEWPORTS || max <= 1.0 {
            live.load_older(&id);
        }
    }

    /// `ScrollShadow` on the chat (`size={24}`, top `16px`): content fades out over the top
    /// 16 px when there is more above, and over the bottom 24 px when there is more below. React
    /// masks the content; here the chat background is laid over it.
    fn scroll_shadows(&self, bg: gpui_kit::Hsla) -> Vec<AnyElement> {
        let list = &self.timeline.list;
        let top = -f32::from(list.scroll_px_offset_for_scrollbar().y);
        let max = f32::from(list.max_offset_for_scrollbar().y);
        let fade = |at_top: bool, height: f32| {
            let (from, to) = if at_top {
                (bg, bg.opacity(0.))
            } else {
                (bg.opacity(0.), bg)
            };
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(px(height))
                .map(|d| if at_top { d.top_0() } else { d.bottom_0() })
                .bg(gpui_kit::linear_gradient(
                    180.,
                    gpui_kit::linear_color_stop(from, 0.),
                    gpui_kit::linear_color_stop(to, 1.),
                ))
                .into_any_element()
        };
        let mut out = Vec::new();
        if top > 1. {
            out.push(fade(true, 16.));
        }
        if max - top > 1. {
            out.push(fade(false, 24.));
        }
        out
    }

    /// "Scroll to bottom": follow the tail again (`resumeToLatest`).
    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.timeline
            .list
            .set_follow_mode(gpui_kit::FollowMode::Tail);
        cx.notify();
    }

    /// `showScrollToBottom`: the user released auto-follow and is more than the bottom zone
    /// (`max(48, 10% of the viewport)`) away from the end.
    fn released_from_bottom(&self) -> bool {
        let list = &self.timeline.list;
        if list.is_following_tail() {
            return false;
        }
        let max = f32::from(list.max_offset_for_scrollbar().y);
        if max <= 1.0 {
            return false;
        }
        let top = -f32::from(list.scroll_px_offset_for_scrollbar().y);
        let height = f32::from(list.viewport_bounds().size.height);
        let zone = if height > 0.0 {
            (height * 0.1).max(48.0)
        } else {
            96.0
        };
        max - top > zone
    }

    /// The round "Scroll to bottom" button above the composer (`ScrollToBottomButton.tsx`):
    /// `absolute bottom-full mb-2`, centred; hidden it is transparent, 8 px lower and inert.
    /// (React also scales it to 95%; GPUI can't scale a div's contents.)
    fn jump_button(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = std::time::Instant::now();
        let show = self.transcript().is_some() && self.released_from_bottom();
        self.jump.set(show, now);
        if self.jump.animating(now) {
            window.request_animation_frame();
        }
        let v = self.jump.value(now);
        if v <= 0.0 {
            return None;
        }
        let p = &Ui::get(cx).palette;
        let hover_bg = p.c("interactive-hover");
        let button = div()
            .id("scroll-to-bottom")
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(p.c("border/60"))
            .bg(p.c("background/95"))
            .hover(move |s| s.bg(hover_bg))
            .child(
                pc_ui::Icon::new("arrow-down")
                    .size(16.)
                    .color(p.c("foreground")),
            )
            .when(show, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.jump_to_latest(cx)))
            });
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(8. * v))
                .flex()
                .justify_center()
                .opacity(v)
                .child(button)
                .into_any_element(),
        )
    }

    /// The pointer entered or left part of an assistant message.
    pub fn hover_assistant(&mut self, key: &str, hovered: bool, cx: &mut Context<Self>) {
        let next = if hovered {
            Some(key.to_string())
        } else if self.hovered_assistant.as_deref() == Some(key) {
            None
        } else {
            return;
        };
        if self.hovered_assistant != next {
            self.hovered_assistant = next;
            cx.notify();
        }
    }

    /// Open or close a turn's activity rail.
    /// The history gate's buttons.
    pub fn reveal_older_turns(&mut self, folded: usize, all: bool, cx: &mut Context<Self>) {
        self.timeline.reveal_older(folded, all);
        cx.notify();
    }

    /// A turn's "Load earlier activity".
    pub fn reveal_tools(&mut self, turn_id: &str, cx: &mut Context<Self>) {
        self.timeline.reveal_tools(turn_id);
        cx.notify();
    }

    /// A turn's "Load earlier response" / "Load full response".
    pub fn reveal_assistants(&mut self, turn_id: &str, all: bool, cx: &mut Context<Self>) {
        self.timeline.reveal_assistants(turn_id, all);
        cx.notify();
    }

    /// An extension notice's Show more / Show less.
    pub fn toggle_notice(&mut self, id: &str, cx: &mut Context<Self>) {
        let open = &mut self.timeline.notices_open;
        if !open.remove(id) {
            open.insert(id.to_string());
        }
        cx.notify();
    }

    pub fn toggle_turn(&mut self, turn_id: &str, cx: &mut Context<Self>) {
        self.timeline.toggle(turn_id);
        cx.notify();
    }

    /// "New session": open a draft in the focused folder (the open session's, else the
    /// selected project's).
    pub fn new_session(&mut self, cx: &mut Context<Self>) {
        let focused = self.session_directory().or_else(|| {
            let id = self.model.selected_project.as_deref()?;
            Some(self.model.project(id)?.directory.clone())
        });
        if !self.draft_open() {
            self.draft = Some(crate::draft::Draft::new(focused.as_deref()));
        }
        if let Some(live) = self.live.as_mut() {
            live.open_session(None);
        }
        self.model.selected_session = None;
        cx.notify();
    }

    /// `materializeOpenDraftSession`: create the session (titled from the prompt, with the
    /// composer's model and thinking), then send the first message to it.
    fn create_from_draft(
        &mut self,
        first: crate::draft::FirstSend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.draft.as_mut().filter(|d| !d.creating) else {
            return;
        };
        draft.creating = true;
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.send_from_draft(first, cx);
        cx.notify();
    }

    /// The create itself: it adopts the draft's ready draft session, if any
    /// (`consumeDraftRuntime`), with the draft session's own model when an extension chose
    /// one the composer does not list.
    pub(crate) fn create_draft_session(
        &mut self,
        first: crate::draft::FirstSend,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        let (draft_id, directory) = (draft.id.clone(), draft.directory.clone());
        let (consumed, effects) = self.draft_rt.rt.consume(&draft_id, Some(&directory));
        let Some(live) = self.live.as_mut() else {
            return;
        };
        for effect in effects {
            live.draft_call(effect);
        }
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let effective =
            self.controls
                .choices
                .effective(crate::draft::DRAFT_KEY, None, None, providers);
        let (model, thinking) = match consumed.as_ref().and_then(|c| c.runtime_selection.clone()) {
            Some((model, thinking)) => (Some(model), thinking),
            None => (effective.model, effective.thinking),
        };
        let title = match &first {
            crate::draft::FirstSend::Prompt(text) => {
                Some(crate::draft::derive_session_title(text, 50)).filter(|t| !t.is_empty())
            }
            crate::draft::FirstSend::Shell { .. } => None,
        };
        let adopted = consumed.map(|c| c.session_id);
        live.create_session(
            &directory,
            title,
            model,
            thinking,
            adopted.clone(),
            crate::draft::Then {
                first,
                task: None,
                draft: Some((draft_id, adopted)),
            },
        );
        cx.notify();
    }

    /// A draft create finished: open the session and send to it, or give the text back.
    fn on_created(
        &mut self,
        created: crate::live::CreatedSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A worktree send's session was made in the background: send to it, settle its task.
        let created = match created {
            Ok((id, then)) if then.task.is_some() => {
                return self.on_worktree_session(Ok(id), then, cx);
            }
            Err((message, then)) if then.task.is_some() => {
                return self.on_worktree_session(Err(message), then, cx);
            }
            Ok((id, then)) => Ok((id, then.first, then.draft)),
            Err((message, then)) => Err((message, then.first)),
        };
        let draft_mode = self.input_mode();
        if let Some(draft) = self.draft.as_mut() {
            draft.creating = false;
        }
        match created {
            Ok((id, first, from)) => {
                let was_open = self.draft_open();
                self.draft = None;
                if !was_open {
                    // The user moved on while it was created; it waits in the list.
                    return;
                }
                if draft_mode.is_shell() {
                    self.input_mode = (Some(id.clone()), draft_mode);
                }
                self.select_session(id.clone(), cx);
                // The draft's switches and control picks reach the session first.
                if let Some((draft_id, adopted)) = from {
                    let prepare = self.prepare_for(&id, &draft_id, adopted.as_deref());
                    if !prepare.switches.is_empty() || !prepare.picks.is_empty() {
                        if let Some(live) = self.live.as_ref() {
                            let directory =
                                live.store.catalog().get(&id).map(|e| e.directory.clone());
                            live.prepare_session(id, directory, prepare, first);
                        }
                        cx.notify();
                        return;
                    }
                }
                self.send_first(&id, first, cx);
            }
            Err((message, first)) => {
                if self.draft_open() && self.composer.read(cx).value().trim().is_empty() {
                    let text = first.text().to_string();
                    let cursor = text.len();
                    self.set_composer(&crate::composer_data::Edit { text, cursor }, window, cx);
                }
                let message =
                    message.unwrap_or_else(|| "Could not reach the server. Try again.".into());
                self.toast(crate::toast::ToastKind::Error, &message, None, cx);
            }
        }
        cx.notify();
    }

    /// What the new session `id` takes from draft `draft_id` (`applyDraftSwitches`, then
    /// `applyDraftControlPicks`, skipping values the session already shows).
    fn prepare_for(
        &mut self,
        id: &str,
        draft_id: &str,
        adopted: Option<&str>,
    ) -> crate::live::Prepare {
        let picks = self.draft_rt.rt.after_create(draft_id, id, adopted);
        let Some(live) = self.live.as_mut() else {
            return crate::live::Prepare::default();
        };
        let lists: Vec<_> = live.toggles.plugins.values().cloned().collect();
        let switches = live.draft_switches.take(draft_id, |plugin, key| {
            crate::draft_switches::switch_label(&lists, plugin, key)
        });
        let before = live
            .store
            .transcript(id)
            .map(|t| t.extensions().controls.clone())
            .unwrap_or_default();
        let picks = picks
            .into_iter()
            .filter(|(cid, value)| {
                crate::draft_runtime::needs_apply(before.iter().find(|c| &c.id == cid), value)
            })
            .collect();
        crate::live::Prepare { switches, picks }
    }

    /// A draft's session took its switches and picks: report what did not, then send.
    fn on_prepared(&mut self, done: crate::live::Prepared, cx: &mut Context<Self>) {
        if let Some((title, description)) =
            crate::draft_switches::failure_toast(&done.failed_switches)
        {
            self.toast(
                crate::toast::ToastKind::Error,
                &title,
                Some(description),
                cx,
            );
        }
        if let Some(title) = crate::draft_runtime::apply_failure_toast(done.failed_picks) {
            self.toast(crate::toast::ToastKind::Error, title, None, cx);
        }
        self.send_first(&done.session, done.first, cx);
    }

    /// The first message of a session made from the draft.
    fn send_first(&mut self, id: &str, first: crate::draft::FirstSend, cx: &mut Context<Self>) {
        let id = id.to_string();
        {
            let Some(live) = self.live.as_mut() else {
                return;
            };
            match first {
                crate::draft::FirstSend::Prompt(text) => {
                    if let Err(refused) = live.send_with(
                        &id,
                        &text,
                        pc_protocol::enums::SendKind::Prompt,
                        (None, None),
                        None,
                        None,
                        self.first_attachments.take(),
                    ) {
                        log::warn!("first send refused: {refused:?}");
                    }
                }
                crate::draft::FirstSend::Shell {
                    command,
                    exclude_from_context,
                } => live.run_bash(&id, &command, exclude_from_context),
            }
            self.jump_to_latest(cx);
        }
        cx.notify();
    }
}

impl Shell {
    /// ChatContainer's failed-load state: what went wrong and Try again, centred over the
    /// timeline; the composer stays docked below.
    /// ChatContainer's loading state: the animated logo, centred, shown after 400 ms and
    /// faded in. Frames are requested only while it is up; the rasterised frames are dropped
    /// when loading ends.
    fn loading_view(
        &mut self,
        no_error: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let loading = no_error && self.live.as_ref().is_some_and(Live::selected_loading);
        if !loading {
            if self.loading_since.take().is_some() {
                crate::loading_logo::release();
            }
            return None;
        }
        let since = self
            .loading_since
            .get_or_insert_with(std::time::Instant::now)
            .elapsed();
        window.request_animation_frame();
        let opacity = crate::loading_logo::opacity(since);
        let logo = (opacity > 0.).then(|| {
            let c = Ui::get(cx).palette.c("foreground").to_rgb();
            let hex = format!(
                "#{:02x}{:02x}{:02x}",
                (c.r * 255.).round() as u8,
                (c.g * 255.).round() as u8,
                (c.b * 255.).round() as u8
            );
            let size = crate::loading_logo::SIZE;
            let pixels = (size * window.scale_factor()).ceil() as u32;
            let index = crate::loading_logo::frame_index(since);
            crate::loading_logo::frame(index, &hex, pixels).map(|image| {
                gpui_kit::img(image)
                    .size(px(size))
                    .opacity(opacity)
                    .into_any_element()
            })
        });
        Some(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .children(logo.flatten())
                .into_any_element(),
        )
    }

    fn load_error_view(
        &self,
        failure: crate::live::LoadFailure,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        use pc_protocol::enums::ErrorCode;
        let code = failure.code;
        let sandbox_detail = format!(
            "This project is sandboxed, so its sessions do not run without the sandbox. {}",
            crate::sandbox_text::reason_text(failure.reason.as_deref())
        );
        let ui = Ui::get(cx);
        let p = &ui.palette;
        let (title, detail) = match code {
            Some(ErrorCode::SessionInUse) => (
                "Session is open elsewhere",
                "Another PiChamber instance is using this session. Close it there, then try again.",
            ),
            Some(ErrorCode::SandboxUnavailable) => ("Sandbox unavailable", sandbox_detail.as_str()),
            Some(ErrorCode::MalformedSessionJsonl | ErrorCode::SessionJsonlUnreadable) => (
                "Session file could not be read",
                "PiChamber could not read this session's file on the server. The file was not \
                 changed or deleted.",
            ),
            _ => (
                "Session could not be loaded",
                "Check the connection and try loading this session again.",
            ),
        };
        let error = p.c("status-error");
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .max_w(px(384.))
                    .text_center()
                    .child(
                        div()
                            .flex()
                            .size(px(36.))
                            .mb_3()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(error.opacity(0.1))
                            .child(Icon::new("error-warning").size(16.).color(error)),
                    )
                    .child(
                        div()
                            .typo(Typo::UiLabel)
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(p.c("foreground"))
                            .child(title),
                    )
                    .child(
                        div()
                            .mt_1()
                            .typo(Typo::Meta)
                            .text_color(p.c("muted-foreground"))
                            .child(gpui_kit::SharedString::from(detail.to_string())),
                    )
                    .child(
                        div().mt_4().child(
                            pc_ui::Button::new("load-retry", "Try again")
                                .variant(pc_ui::ButtonVariant::Outline)
                                .size(pc_ui::ButtonSize::Sm)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(live) = this.live.as_mut() {
                                        live.retry_load();
                                    }
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_log::begin();
        self.pump(window, cx);
        self.glide_frame(window);
        let now = now_ms();
        // Background tasks: the rows, and how many are still working (no tasks, no button).
        let tasks_view = self
            .live
            .as_ref()
            .map(|l| crate::background_tasks::rows(&l.tasks()))
            .filter(|(rows, _)| !rows.is_empty());
        if tasks_view.is_none() {
            // The button and menu are gone, and their leave events with them.
            self.close_tasks_menu();
        }
        let ui = Ui::get(cx);
        let (bg, fg, border) = (
            ui.palette.c("background"),
            ui.palette.c("foreground"),
            ui.palette.c("border"),
        );
        let sans = ui.fonts.sans.clone();
        let viewport_width = f32::from(window.viewport_size().width);
        // `focus-within:ring-1`: the editor has focus.
        let focused = gpui_kit::Focusable::focus_handle(self.composer.read(cx), cx)
            .contains_focused(window, cx);
        let input_mode = self.input_mode();
        // `isSessionInUse`: another instance holds the session; the composer is locked.
        let locked = self.session_in_use();
        let draft_open = self.draft_open();
        let placeholder = if locked {
            "Session is open elsewhere"
        } else if draft_open && !input_mode.is_shell() {
            // `isNewSessionStackedComposer`.
            "Plan, build, / for skills, @ for context"
        } else {
            input_mode.placeholder(crate::composer::narrow(self.composer_width.get()))
        };
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            self.composer.update(cx, |state, cx| {
                state.set_placeholder(placeholder, window, cx)
            });
        }
        let no_error = self
            .live
            .as_ref()
            .is_none_or(|l| l.load_failure().is_none());
        let loading = self.loading_view(no_error, window, cx);
        // Borrow the transcript next to (not through) `self.timeline`.
        let transcript = match &self.live {
            Some(live) => live
                .store
                .selected()
                .and_then(|id| live.store.transcript(id)),
            None => self.transcript.as_ref(),
        };
        let has_transcript = transcript.is_some();
        let load_error = self
            .live
            .as_ref()
            .and_then(Live::load_failure)
            .map(|f| self.load_error_view(f, cx));
        let show_list = has_transcript && load_error.is_none();
        // ChatContainer's transcript-less session: no messages and nothing running. The
        // composer (and the dialog dock above it) is centred instead of docked at the bottom.
        let resident = self.live.as_ref().is_none_or(Live::selected_resident);
        let empty_session = resident
            && transcript.is_some_and(|t| {
                t.messages().is_empty()
                    && !t.lifecycle().is_active()
                    && !matches!(t.lifecycle(), pc_sync::Lifecycle::Interrupted)
            });
        if let Some(t) = transcript {
            let instant = self.jump.is_on();
            let schedule = self.timeline.sync(t, instant);
            self.live_labels.update(
                self.timeline.live_header(),
                t,
                self.live.as_ref().and_then(|l| l.providers.as_deref()),
                &mut self.icons,
                window,
                cx,
            );
            self.schedule_reveal(schedule, window, cx);
        } else {
            self.live_labels.clear();
        }
        self.selection_frame(cx);
        self.refresh_server_icon(cx);
        if self.timeline.arrivals.animating() {
            window.request_animation_frame();
        }
        // `--scroll`: once every row is measured, scroll by pixels.
        if let Some(y) = self.pending_scroll {
            if self.timeline.list.is_scrolled_to_end().is_some() {
                self.timeline.list.scroll_by(px(y));
                self.pending_scroll = None;
            } else {
                cx.notify();
            }
        }

        if show_list {
            self.demand_older(window);
        }

        let jump = self.jump_button(window, cx);
        let view = self.controls_view(cx);
        let pills = match self.draft_pills() {
            Some((toggles, controls)) => {
                crate::composer_toggles::render(toggles, &controls, &self.controls, cx)
                    .map(|e| e.into_any_element())
            }
            None => self.selected_session().and_then(|session| {
                let live = self.live.as_mut()?;
                let directory = live.store.catalog().get(&session)?.directory.clone();
                let now = std::time::Instant::now();
                let controls: Vec<_> = live
                    .store
                    .transcript(&session)
                    .map(|t| t.extensions().controls.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| {
                        let shown = live.toggles.shown(&session, &c, now);
                        (c, shown)
                    })
                    .collect();
                let toggles = live.toggles.toggles(&session, &directory);
                crate::composer_toggles::render(toggles, &controls, &self.controls, cx)
                    .map(|e| e.into_any_element())
            }),
        };
        let triggers = view.as_ref().map(|v| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(crate::model_controls::triggers(v, &self.controls, cx))
                .children(pills)
                .into_any_element()
        });
        let control_list = if self.controls.open == crate::model_controls::Open::Control {
            self.control_list(cx)
        } else {
            None
        };
        // Land the latest mention answer before drawing.
        if let Some((token, rows)) = self.live.as_mut().and_then(|l| l.mentions.take()) {
            self.autocomplete.mentions_landed(token, rows);
        }
        let popup = self.autocomplete.open().map(|t| t.kind).map(|kind| {
            if kind == crate::composer_data::TriggerKind::Mention {
                crate::autocomplete::mention_picker(&self.autocomplete, cx)
            } else {
                let rows = self.palette_rows();
                crate::autocomplete::command_palette(&self.autocomplete, rows.as_deref(), cx)
            }
        });
        let overlay = match (&view, self.controls.open) {
            (_, crate::model_controls::Open::None) => None,
            (_, crate::model_controls::Open::Control) => crate::model_controls::overlay(
                &self.controls,
                None,
                &[],
                &|_| None,
                control_list,
                cx,
            ),
            (_, crate::model_controls::Open::RowMenu) => crate::model_controls::overlay(
                &self.controls,
                None,
                &[],
                &|_| None,
                self.row_menu
                    .as_ref()
                    .map(|m| crate::session_menu::render(m, cx)),
                cx,
            ),
            (Some(v), _) => {
                let dark = Ui::get(cx).palette.dark;
                let providers = self
                    .live
                    .as_ref()
                    .and_then(|l| l.providers.clone())
                    .unwrap_or_default();
                let logos: std::collections::HashMap<String, std::sync::Arc<gpui_kit::Image>> =
                    selection::configured(&providers)
                        .filter_map(|p| Some((p.id.clone(), self.icons.logo(&p.id, dark)?)))
                        .collect();
                crate::model_controls::overlay(
                    &self.controls,
                    Some(v),
                    &providers,
                    &|id| logos.get(id).cloned(),
                    None,
                    cx,
                )
            }
            _ => None,
        };
        let draft_target = draft_open.then(|| self.draft_target(window, cx));
        let starters = draft_open.then(|| self.starter_view()).flatten();
        let attachment_strip = self.attachment_strip(window, cx);
        let wallpaper = self.wallpaper_element(draft_open, window, cx);
        let composer = composer::render(
            viewport_width,
            focused && !locked,
            locked,
            input_mode,
            &self.composer,
            self.action(cx),
            triggers,
            popup,
            {
                // React draws the dock column (`mb-2`) a `gap-2` above the composer form.
                let selected = self.model.selected_session.as_deref();
                let others: Vec<_> = self
                    .model
                    .needing_input
                    .iter()
                    .filter(|n| Some(n.id.as_str()) != selected)
                    .cloned()
                    .collect();
                let dialog = crate::dialog_dock::render(&self.dialogs, &others, cx)
                    .map(|d| div().pb_2().child(d));
                let chips = self
                    .queue_view()
                    .map(|v| crate::queue_chips::render(&v, cx));
                let changes = match draft_target {
                    Some(target) => Some(crate::draft_view::target_row(target, &self.draft_ui, cx)),
                    None => crate::git_changes::bar(
                        &self.changed_files(),
                        self.changes_open,
                        window.scale_factor(),
                        cx,
                    ),
                };
                (dialog.is_some() || chips.is_some() || changes.is_some()).then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .children(dialog)
                        .children(chips)
                        .children(changes)
                        .into_any_element()
                })
            },
            starters
                .as_ref()
                .map(|v| crate::starter_chips::row(v, &self.draft_ui, window, cx)),
            attachment_strip,
            &self.attach_anchor,
            &self.composer_width,
            cx,
        );
        let chat = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .border_t_1()
            .border_color(border)
            .bg(bg)
            .children(wallpaper);
        let chat = if empty_session || draft_open {
            // `flex-1 items-center justify-center pb-[6vh]`.
            let viewport_height = f32::from(window.viewport_size().height);
            chat.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .pb(px(viewport_height * 0.06))
                    .child(div().w_full().min_w_0().child(composer)),
            )
        } else {
            let intent = self.timeline.scroll.clone();
            chat.child(
                div()
                    .id("chat-scroll")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.transcript_focus)
                    .on_scroll(move |_, _, _| intent.mark())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.transcript_clicked(window, cx);
                    }))
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(|this, e, window, cx| this.selection_press(e, window, cx)),
                    )
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| this.selection_clear(cx)))
                    .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, _, cx| {
                        if this.selection_key(&e.keystroke, cx)
                            || this.transcript_key(&e.keystroke, cx)
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .when(show_list, |d| {
                        let shell = cx.entity().downgrade();
                        d.child(pc_ui::smooth_scroll::layer(
                            pc_ui::smooth_scroll::WheelTarget::Callback(std::rc::Rc::new(
                                move |distance, _, cx| {
                                    let _ = shell
                                        .update(cx, |this, cx| this.transcript_wheel(distance, cx));
                                },
                            )),
                        ))
                        .child(
                            list(self.timeline.list.clone(), cx.processor(Self::render_item))
                                .flex_1()
                                .min_h_0(),
                        )
                        .children(self.scroll_shadows(bg))
                        .child(
                            div()
                                .absolute()
                                .top(px(pc_ui::scrollbar::TRACK_INSET))
                                .bottom(px(pc_ui::scrollbar::TRACK_INSET))
                                .left_0()
                                .right_0()
                                .child(
                                    gpui_kit::base::Scrollbar::vertical(&self.timeline.scroll)
                                        .id("chat-scrollbar")
                                        .viewport_from_layout(),
                                ),
                        )
                    })
                    .children(load_error)
                    .children(loading)
                    .children(jump),
            )
            .child(composer)
        };
        let panel_area = self.panel_area(window);
        let panel = self.context_panel(panel_area, window, cx);
        let open_surface = self
            .panel_folder()
            .and_then(|f| self.panels.open_surface(&f));
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(bg)
            .child(
                // The chat and the panel share this row; an expanded panel covers it.
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(chat)
                    .children(panel),
            )
            .child(
                div()
                    .h_full()
                    .border_t_1()
                    .border_color(border)
                    .child(rail::render(
                        &self.rail_items(),
                        open_surface.map(|s| s.id()),
                        &self.rail_usage(),
                        {
                            let shell = cx.entity().downgrade();
                            std::rc::Rc::new(move |id, window, cx| {
                                if let Some(surface) = crate::context_panel::Surface::from_id(id) {
                                    let _ = shell.update(cx, |this, cx| {
                                        this.rail_click(surface, window, cx)
                                    });
                                }
                            })
                        },
                        cx,
                    )),
            );
        // A protected server shows its unlock screen instead of the chat.
        let body = match self.render_sign_in(window, cx) {
            Some(sign_in) => div()
                .flex()
                .flex_1()
                .min_h_0()
                .bg(bg)
                .child(sign_in)
                .into_any_element(),
            None => body.into_any_element(),
        };
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .bg(bg)
            .child(header::render(
                &self.model,
                draft_open.then(|| self.draft_crumbs()).flatten(),
                tasks_view.as_ref().map(|(_, active)| {
                    crate::background_tasks::trigger(*active > 0, &self.tasks_ui, cx)
                }),
                crate::server_menu::button(&self.servers, cx).into_any_element(),
                self.sidebar.open,
                window,
                cx,
            ))
            .child(body);

        let root = div()
            .track_focus(&self.focus)
            .relative()
            // An open draft select takes the list keys before the composer sees them.
            .capture_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, _, cx| {
                if this.draft_menu_key(&e.keystroke, cx) {
                    cx.stop_propagation();
                }
            }))
            // A selection drag follows the pointer anywhere in the window.
            .on_mouse_move(cx.listener(|this, e, window, cx| this.selection_drag(e, window, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.selection_release(cx)))
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    if this.anything_open() {
                        this.abort_primer.reset();
                        // The topmost first: the Add server dialog, then the server menu.
                        if this.add_server.is_some() {
                            this.close_add_server(cx);
                        } else if this.history.is_some() {
                            this.close_history(cx);
                        } else if this.stashes.is_some() {
                            this.close_stashes(cx);
                        } else if this.files_dialog.is_some() {
                            this.files_close_dialog(cx);
                        } else if this.files_menu.is_some() {
                            this.files_menu = None;
                            cx.notify();
                        } else if this.files_panel.confirm_close.is_some() {
                            this.files_panel.confirm_close = None;
                            cx.notify();
                        } else if this.git_panel.menu.is_some() {
                            this.close_git_menu(cx);
                        } else if this.servers.open {
                            this.close_server_menu(cx);
                        } else if !this.rename_key("escape", window, cx) {
                            this.close_draft_menus(cx);
                            this.close_controls(window, cx);
                        }
                    } else {
                        this.escape_abort(cx);
                    }
                } else if this.shortcut_key(&e.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
            // A press outside the open picker closes it (the pickers stop their own presses).
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.autocomplete.open().is_some() {
                        this.autocomplete.close();
                        cx.notify();
                    }
                }),
            )
            .flex()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .font_family(sans);
        let sidebar = self.sidebar_framed(
            |this, width, window, cx| {
                sidebar::render(
                    width,
                    &this.model,
                    this.renaming.as_ref(),
                    this.sessions_limit,
                    now,
                    this.sidebar_scroll.clone(),
                    window,
                    cx,
                )
                .into_any_element()
            },
            window,
            cx,
        );
        let root = root
            .when(self.sidebar.resizing() || self.panels.resizing(), |d| {
                d.cursor(gpui_kit::CursorStyle::ResizeLeftRight)
            })
            .on_mouse_move(
                cx.listener(move |this, e: &gpui_kit::MouseMoveEvent, window, cx| {
                    this.sidebar_drag(f32::from(e.position.x), cx);
                    this.files_tree_drag(f32::from(e.position.x), cx);
                    let area = this.panel_area(window);
                    this.panel_drag(f32::from(e.position.x), area, cx);
                }),
            )
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.sidebar_drop(cx);
                    this.panel_drop(cx);
                    this.files_tree_drop();
                    this.reorder_drop(cx);
                }),
            )
            .children(sidebar);
        self.branch_menu_frame(window, cx);
        let folder_menu = (draft_open && self.draft_ui.folder_open).then(|| {
            crate::draft_view::folder_menu(self.draft_folder_options(), &self.draft_ui, cx)
        });
        let tasks_menu = tasks_view
            .filter(|_| self.tasks_ui.open)
            .map(|(rows, active)| {
                crate::background_tasks::menu(
                    rows,
                    active,
                    &self.tasks_ui,
                    f32::from(window.viewport_size().height),
                    cx,
                )
            });
        let checkout_dialog = self
            .draft_ui
            .checkout
            .as_ref()
            .map(|p| crate::draft_view::checkout_dialog(p, cx));
        let branch_menu = (draft_open && self.draft_ui.branch_open)
            .then(|| self.draft_branch_menu(cx))
            .flatten();
        let attach_menu = self.attachments.menu_open.then(|| {
            crate::attachments_ui::menu(self.attach_anchor.get(), window.viewport_size().height, cx)
        });
        let starter_picker = starters.as_ref().and_then(|v| {
            crate::starter_chips::picker(v, &self.draft_ui, &self.starter_search, window, cx)
        });
        let dialog = self
            .delete_confirm
            .as_ref()
            .map(|d| crate::session_menu::delete_dialog(d, self.ask_before_delete, cx));
        let toaster = self.toaster(window, cx);
        let root = root
            .child(main)
            .children(overlay)
            .children(self.git_menu_overlay(window, cx))
            .children(self.render_history(window, cx))
            .children(self.render_stashes(window, cx))
            .children(self.render_unsaved_dialog(cx))
            .children(self.files_menu_overlay(cx))
            .children(self.render_files_dialog(cx))
            .children(folder_menu)
            .children(branch_menu)
            .children(attach_menu)
            .children(checkout_dialog)
            .children(starter_picker)
            .children(tasks_menu)
            .children(crate::server_menu::popover(&self.servers, cx))
            .children(
                self.add_server
                    .as_ref()
                    .map(|d| crate::add_server::render(d, cx)),
            )
            .children(dialog)
            .children(toaster);
        chrome::frame(root.into_any_element(), window, cx)
    }
}

/// The clock attachment expiry is measured against (epoch ms).
fn attachments_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}
