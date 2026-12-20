//! Client state that survives a restart (React keeps these in `localStorage`): the
//! message queue (`message-queue-store`) and small UI preferences (`ui-preferences`).
//!
//! Saves go to `pc_store::Writer` (a background thread, latest wins) and are skipped when
//! the document did not change. A document we cannot read is never overwritten: malformed
//! data is moved aside first, and a queue written by a newer build is left alone.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

pub const QUEUE_DOC: &str = "message-queue-store";
pub const PREFS_DOC: &str = "ui-preferences";
/// `pichamber:remembered-composer-controls:v1`: what each folder's extensions last declared,
/// per server (`rememberedControls.ts`).
pub const REMEMBERED_DOC: &str = "remembered-composer-controls";
/// Sidebar turn timing (`session-activity-timing.ts`'s persisted starts), per server: React's
/// copy lives in each origin's `localStorage`, so one server's starts never reach another.
pub const ACTIVITY_DOC: &str = "session-activity-timing";
/// The context panel per folder (`ui-store`'s `contextPanelByDirectory`).
pub const CONTEXT_PANEL_DOC: &str = "context-panel";
/// Open files, selection and expanded folders per folder (`useFilesViewTabsStore`), and the
/// Files tree column's width and visibility.
pub const FILES_DOC: &str = "files-view";

/// How long a queued send waits for its delivery-attempt marker to reach disk.
pub const QUEUE_FLUSH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Persist {
    writer: Option<Arc<pc_store::Writer>>,
    revision: u64,
    /// Last value saved per document, to skip unchanged saves.
    last: std::collections::BTreeMap<&'static str, Value>,
    /// Documents we must not write (unreadable, or from a newer build).
    frozen: std::collections::BTreeSet<&'static str>,
    /// The turn-timing document: server base URL → `pc_sync`'s persisted payload.
    activity: serde_json::Map<String, Value>,
}

/// What was restored at start.
pub struct Restored {
    pub queue: crate::message_queue::MessageQueue,
    pub ask_before_delete: bool,
    /// `sidebarWidth`, once the user dragged it.
    pub sidebar_width: Option<f32>,
    /// The remembered composer controls document, by server.
    pub remembered: Value,
    /// The context panel document.
    pub context_panel: Value,
    /// The Files document.
    pub files: Value,
}

impl Persist {
    /// Open the default state directory. Without one (or if it fails) the app runs
    /// without persistence.
    pub fn open() -> (Self, Restored) {
        let store = pc_store::default_dir().and_then(|dir| match pc_store::Store::open(&dir) {
            Ok(store) => Some(store),
            Err(e) => {
                log::warn!(
                    "state directory {}: {e}; nothing will be saved",
                    dir.display()
                );
                None
            }
        });
        let mut persist = Self::default();
        let mut restored = Restored {
            queue: crate::message_queue::MessageQueue::new(),
            ask_before_delete: true,
            sidebar_width: None,
            remembered: Value::Null,
            context_panel: Value::Null,
            files: Value::Null,
        };
        let Some(store) = store else {
            return (persist, restored);
        };
        if let Some(value) = persist.load(&store, QUEUE_DOC) {
            match crate::message_queue::MessageQueue::from_persisted(&value) {
                Ok(loaded) => {
                    if loaded.dropped_entries > 0 {
                        log::warn!(
                            "message queue: {} unreadable entries left out",
                            loaded.dropped_entries
                        );
                    }
                    restored.queue = loaded.queue;
                    persist.last.insert(QUEUE_DOC, value);
                }
                Err(crate::message_queue::PersistError::NewerVersion(v)) => {
                    log::warn!("message queue is from a newer build (v{v}); not touching it");
                    persist.frozen.insert(QUEUE_DOC);
                }
                Err(e) => {
                    log::warn!("message queue unreadable ({e:?}); moving it aside");
                    if store.quarantine(QUEUE_DOC).is_err() {
                        persist.frozen.insert(QUEUE_DOC);
                    }
                }
            }
        }
        if let Some(value) = persist.load(&store, PREFS_DOC) {
            if let Some(ask) = value["askBeforeDeletingSession"].as_bool() {
                restored.ask_before_delete = ask;
            }
            restored.sidebar_width = value["sidebarWidth"].as_f64().map(|w| w as f32);
            persist.last.insert(PREFS_DOC, value);
        }
        if let Some(value) = persist.load(&store, REMEMBERED_DOC) {
            restored.remembered = value.clone();
            persist.last.insert(REMEMBERED_DOC, value);
        }
        if let Some(value) = persist.load(&store, CONTEXT_PANEL_DOC) {
            restored.context_panel = value.clone();
            persist.last.insert(CONTEXT_PANEL_DOC, value);
        }
        if let Some(value) = persist.load(&store, FILES_DOC) {
            restored.files = value.clone();
            persist.last.insert(FILES_DOC, value);
        }
        if let Some(value) = persist.load(&store, ACTIVITY_DOC) {
            if let Value::Object(map) = &value {
                persist.activity = map.clone();
            }
            persist.last.insert(ACTIVITY_DOC, value);
        }
        persist.writer = Some(Arc::new(pc_store::Writer::new(store)));
        (persist, restored)
    }

    fn load(&mut self, store: &pc_store::Store, name: &'static str) -> Option<Value> {
        match store.load(name) {
            Ok(value) => value,
            Err(pc_store::LoadError::Malformed { .. }) => {
                log::warn!("{name}: malformed; moving it aside");
                if store.quarantine(name).is_err() {
                    self.frozen.insert(name);
                }
                None
            }
            Err(e) => {
                log::warn!("{name}: {e}; not touching it");
                self.frozen.insert(name);
                None
            }
        }
    }

    fn save(&mut self, name: &'static str, value: Value) {
        if self.frozen.contains(name) || self.last.get(name) == Some(&value) {
            return;
        }
        let Some(writer) = &self.writer else {
            return;
        };
        self.revision += 1;
        if let Err(e) = writer.save(name, self.revision, value.clone()) {
            log::warn!("{name}: {e}");
            return;
        }
        self.last.insert(name, value);
    }

    pub fn save_queue(&mut self, queue: &crate::message_queue::MessageQueue) {
        self.save(QUEUE_DOC, queue.to_persisted());
    }

    pub fn save_prefs(&mut self, ask_before_delete: bool, sidebar_width: Option<f32>) {
        let mut doc = json!({ "askBeforeDeletingSession": ask_before_delete });
        if let Some(width) = sidebar_width {
            doc["sidebarWidth"] = json!(width);
        }
        self.save(PREFS_DOC, doc);
    }

    /// Save the remembered composer controls document (all servers).
    pub fn save_remembered(&mut self, value: Value) {
        self.save(REMEMBERED_DOC, value);
    }

    pub fn save_context_panel(&mut self, value: Value) {
        self.save(CONTEXT_PANEL_DOC, value);
    }

    pub fn save_files(&mut self, value: Value) {
        self.save(FILES_DOC, value);
    }

    /// The saved turn timing for one server, to restore when connecting to it.
    pub fn activity_for(&self, base: &str) -> Option<String> {
        self.activity.get(base).map(Value::to_string)
    }

    /// Save one server's turn timing (`None`: nothing to keep for it).
    pub fn save_activity(&mut self, base: &str, payload: Option<String>) {
        let value = payload.and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        match value {
            Some(v) => {
                self.activity.insert(base.to_owned(), v);
            }
            None => {
                self.activity.remove(base);
            }
        }
        self.save(ACTIVITY_DOC, Value::Object(self.activity.clone()));
    }

    /// Waits (on the calling thread) until the queue is on disk; for the send worker, so
    /// a delivery attempt is recorded before the send can resolve. Best effort, as in React.
    pub fn queue_flusher(&self) -> Option<impl FnOnce() + Send + 'static> {
        let writer = self.writer.clone()?;
        Some(move || {
            if let Err(e) = writer.flush(QUEUE_DOC, QUEUE_FLUSH) {
                log::warn!("message queue not saved before sending: {e}");
            }
        })
    }

    /// Write everything pending (on quit).
    pub fn flush_all(&self) {
        if let Some(writer) = &self.writer
            && let Err(e) = writer.flush_all(Duration::from_secs(2))
        {
            log::warn!("saving state on quit: {e}");
        }
    }
}
