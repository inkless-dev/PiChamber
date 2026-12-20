//! The client-side message queue in the app: a busy submit queues the draft
//! (`handleQueueMessage`), a scan after each drain sends the next entry once the session is
//! idle (`useQueuedMessageAutoSend`), and the chips act on single entries.
//!
//! The queue is saved after every change (`persist.rs`); a queued send waits on its worker
//! until its delivery marker is on disk.
//!
//! Not yet here: attachments, and toasts (notices are logged).

use std::collections::BTreeMap;

use gpui_kit::{Context, Window};
use pc_protocol::model::ModelRef;

use crate::message_queue::{
    AutoSend, AutoSendInput, Dispatch, HydrationOutcome, MessageQueue, NewQueuedMessage, Notice,
    QueueTarget, QueuedSendResult, ReceiptNotice, SendConfig, SendContext, SendNowRefused,
    SessionGate,
};
use crate::shell::Shell;
use crate::toast::ToastKind;

/// The queue and what is in flight for it.
#[derive(Default)]
pub struct QueueState {
    pub queue: MessageQueue,
    /// Sends the queue dispatched, by operation id.
    in_flight: BTreeMap<String, Dispatch>,
    /// Targets whose session the queue asked to hydrate.
    hydrating: BTreeMap<String, QueueTarget>,
    /// "Check status" in progress: entry id and its target.
    pub checking: BTreeMap<String, QueueTarget>,
    /// When the last Stop was pressed, per session (`abortAt`).
    abort_at: BTreeMap<String, f64>,
    /// The scan timer already armed for this time.
    wake_at: Option<f64>,
}

impl QueueState {
    /// Start from a restored queue.
    pub fn with_queue(queue: MessageQueue) -> Self {
        Self {
            queue,
            ..Self::default()
        }
    }

    /// A hydration the queue asked for may have settled.
    pub fn waiting_on_hydration(&self) -> bool {
        !self.hydrating.is_empty()
    }
}

/// `Date.now()`.
pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

impl Shell {
    /// The queue key for `session`: its runtime, directory and id.
    pub fn queue_target(&self, session: &str) -> Option<QueueTarget> {
        let live = self.live.as_ref()?;
        let entry = live.store.catalog().get(session)?;
        QueueTarget::new(session, &entry.directory, live.runtime_key())
    }

    /// Queue the draft as a follow-up for the open session. `true` when queued (the
    /// draft is cleared); on a full queue the draft stays.
    pub fn enqueue_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.selected_session() else {
            return;
        };
        let Some(target) = self.queue_target(&session) else {
            log::warn!("queue: no target for {session}");
            return;
        };
        let send_config = self.current_send_config(&session);
        let content = text.trim_matches('\n').to_string();
        match self.queue.queue.add(
            &target,
            NewQueuedMessage {
                content,
                attachments: Vec::new(),
                send_config,
            },
        ) {
            Ok(_) => {
                self.composer
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.persist.save_queue(&self.queue.queue);
                self.scan_queue(cx);
            }
            Err(full) => {
                log::warn!("queue full ({full:?})");
                self.toast(
                    ToastKind::Error,
                    "Follow-up limit reached. Remove a pending message before adding another.",
                    None,
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// The model and thinking the composer would send with now.
    fn current_send_config(&self, session: &str) -> Option<SendConfig> {
        let live = self.live.as_ref()?;
        let t = live.store.transcript(session);
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let effective = self.controls.choices.effective(
            session,
            t.and_then(|t| t.model()),
            t.and_then(|t| t.thinking()),
            providers,
        );
        let model = effective.model?;
        Some(SendConfig {
            provider_id: model.provider_id,
            model_id: model.model_id,
            agent: None,
            variant: effective.thinking.map(|t| t.as_str().to_string()),
        })
    }

    /// Remember a Stop: the queue holds its next send for a moment after one.
    pub fn note_abort(&mut self, session: &str) {
        self.queue.abort_at.insert(session.to_string(), now_ms());
    }

    /// Hand finished sends, receipts and hydrations to the queue, then scan. Runs after
    /// every drain; cheap when the queue is empty.
    pub fn settle_queue(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let results = std::mem::take(&mut live.queued_results);
        let receipts = std::mem::take(&mut live.receipts);
        let now = now_ms();
        let mut touched = !results.is_empty() || !receipts.is_empty();
        let mut notices = Vec::new();
        let mut receipt_notices = Vec::new();
        for (operation_id, result) in results {
            let Some(dispatch) = self.queue.in_flight.remove(&operation_id) else {
                continue;
            };
            let finished = self.queue.queue.send_finished(&dispatch, result, now);
            if let Some(notice) = finished.notice {
                log::warn!("queue: {}", notice.text());
                notices.push((
                    notice.text(),
                    notice.dedupe_id(&dispatch.target, &dispatch.operation_id),
                ));
            }
            if let Some(at) = finished.wake_at_ms {
                self.arm_queue_wake(at, cx);
            }
        }
        for (entry, status) in receipts {
            if let Some(target) = self.queue.checking.remove(&entry) {
                let notice = self.queue.queue.apply_receipt(&target, &entry, status);
                log::info!("queue receipt {entry}: {notice:?}");
                receipt_notices.push(notice);
            }
        }
        for (text, key) in notices {
            self.toast_keyed(ToastKind::Error, text, key, cx);
        }
        for notice in receipt_notices {
            match notice {
                ReceiptNotice::Completed => {}
                ReceiptNotice::Pending => self.toast(
                    ToastKind::Info,
                    "Delivery still pending. Follow-ups are on hold. Check again later.",
                    None,
                    cx,
                ),
                ReceiptNotice::Unknown => self.toast(
                    ToastKind::Warning,
                    "Delivery status unknown. The message stays on hold. No resend attempted.",
                    None,
                    cx,
                ),
            }
        }
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let settled: Vec<(String, HydrationOutcome)> = self
            .queue
            .hydrating
            .iter()
            .filter_map(|(key, target)| {
                let id = &target.session_id;
                let outcome = if live.store.is_deleted(id) || live.store.catalog().get(id).is_none()
                {
                    HydrationOutcome::RowGone
                } else {
                    match live.store.hydration(id) {
                        pc_sync::Hydration::Resident => HydrationOutcome::Hydrated,
                        pc_sync::Hydration::Loading => return None,
                        _ => HydrationOutcome::Failed,
                    }
                };
                Some((key.clone(), outcome))
            })
            .collect();
        for (key, outcome) in settled {
            touched = true;
            if let Some(target) = self.queue.hydrating.remove(&key)
                && let Some(at) = self.queue.queue.hydration_settled(&target, outcome, now)
            {
                self.arm_queue_wake(at, cx);
            }
        }
        if touched || self.queue.queue.targets().next().is_some() {
            self.scan_queue(cx);
        }
        self.persist.save_queue(&self.queue.queue);
    }

    /// `useQueuedMessageAutoSend`'s pass: for each queue in the focused directory, send
    /// the next entry if its session is idle, hydrate it if cold, or wait.
    pub fn scan_queue(&mut self, cx: &mut Context<Self>) {
        let Some(focused) = self.selected_session() else {
            return;
        };
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let Some(directory) = live
            .store
            .catalog()
            .get(&focused)
            .map(|e| e.directory.clone())
        else {
            return;
        };
        let runtime = live.runtime_key().to_string();
        let now = now_ms();
        let mut dispatches = Vec::new();
        let mut hydrate = Vec::new();
        let mut wakes = Vec::new();
        for target in self.queue.queue.scan_targets(&runtime, &directory) {
            let id = target.session_id.as_str();
            let entry = live
                .store
                .catalog()
                .get(id)
                .filter(|e| !e.archived && e.directory == target.directory);
            let transcript = live.store.transcript(id);
            let gate = match entry {
                None => SessionGate::Unavailable,
                Some(e) => SessionGate::Row {
                    lifecycle: transcript.map_or(&e.lifecycle, |t| t.lifecycle()),
                    hydrated: live.store.hydration(id) == pc_sync::Hydration::Resident,
                },
            };
            let input = AutoSendInput {
                ctx: SendContext {
                    runtime_key: &runtime,
                    stream_epoch: live.store.epoch().as_str(),
                },
                gate,
                now_ms: now,
                abort_hold_until_ms: self
                    .queue
                    .abort_at
                    .get(id)
                    .and_then(|at| crate::message_queue::abort_hold_until(*at, now)),
                fallback_config: None,
            };
            match self.queue.queue.next_auto_send(&target, &input) {
                AutoSend::Hold(_) => {}
                AutoSend::WakeAt(at) => wakes.push(at),
                AutoSend::DemandHydration => hydrate.push(target),
                AutoSend::Dispatch(d) => dispatches.push(*d),
            }
        }
        for at in wakes {
            self.arm_queue_wake(at, cx);
        }
        for target in hydrate {
            if let Some(live) = self.live.as_mut() {
                live.ensure_hydrated(&target.session_id);
            }
            self.queue.hydrating.insert(target.key(), target);
        }
        for d in dispatches {
            self.dispatch_queued(d, cx);
        }
    }

    /// Send a claimed entry with its captured model and thinking.
    fn dispatch_queued(&mut self, d: Dispatch, cx: &mut Context<Self>) {
        let session = d.target.session_id.clone();
        let (model, thinking) = self.committed(&session);
        let wanted = crate::selection::Effective {
            model: d.config.as_ref().map(|c| ModelRef {
                provider_id: c.provider_id.clone(),
                model_id: c.model_id.clone(),
            }),
            thinking: d
                .config
                .as_ref()
                .and_then(|c| c.variant.as_deref())
                .map(pc_protocol::enums::ThinkingLevel::from_wire),
        };
        let commit = crate::selection::commits(&wanted, model.as_ref(), thinking.as_ref());
        // The claim and delivery attempt are recorded; they reach disk before the send.
        self.persist.save_queue(&self.queue.queue);
        let flush = self
            .persist
            .queue_flusher()
            .map(|f| Box::new(f) as Box<dyn FnOnce() + Send>);
        let Some(live) = self.live.as_mut() else {
            return;
        };
        match live.send(
            &session,
            &d.content,
            d.kind.clone(),
            commit,
            Some(d.operation_id.clone()),
            flush,
        ) {
            Ok(()) => {
                self.queue.in_flight.insert(d.operation_id.clone(), d);
            }
            Err(refused) => {
                let finished =
                    self.queue
                        .queue
                        .send_finished(&d, QueuedSendResult::from(&refused), now_ms());
                if let Some(at) = finished.wake_at_ms {
                    self.arm_queue_wake(at, cx);
                }
            }
        }
        self.persist.save_queue(&self.queue.queue);
        cx.notify();
    }

    /// Re-scan at `at` (ms). One timer: an earlier time replaces a later one.
    fn arm_queue_wake(&mut self, at: f64, cx: &mut Context<Self>) {
        if self.queue.wake_at.is_some_and(|armed| armed <= at) {
            return;
        }
        self.queue.wake_at = Some(at);
        let delay = std::time::Duration::from_millis((at - now_ms()).max(0.0) as u64);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.queue.wake_at == Some(at) {
                    this.queue.wake_at = None;
                }
                this.scan_queue(cx);
            });
        })
        .detach();
    }

    /// Edit: the entry leaves the queue and its text replaces the draft.
    pub fn queue_edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.open_queue_target() else {
            return;
        };
        if let Some(message) = self.queue.queue.pop_to_input(&target, id) {
            self.composer.update(cx, |state, cx| {
                state.set_value(message.content, window, cx);
                state.focus(window, cx);
            });
        }
        self.persist.save_queue(&self.queue.queue);
        cx.notify();
    }

    /// Remove (the chip's close button).
    pub fn queue_remove(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(target) = self.open_queue_target() {
            self.queue.queue.remove(&target, id);
        }
        self.persist.save_queue(&self.queue.queue);
        cx.notify();
    }

    /// Steer: send this entry now, into the running turn.
    pub fn queue_steer(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(target) = self.open_queue_target() else {
            return;
        };
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let runtime = live.runtime_key().to_string();
        let epoch = live.store.epoch().as_str().map(str::to_string);
        let ctx = SendContext {
            runtime_key: &runtime,
            stream_epoch: epoch.as_deref(),
        };
        match self.queue.queue.begin_send_now(&target, id, ctx) {
            Ok(d) => self.dispatch_queued(d, cx),
            Err(refused) => {
                log::warn!("steer {id}: {refused:?}");
                // Held as uncertain for want of an epoch (ChatInput's steer path).
                if refused == SendNowRefused::NoEpoch {
                    self.toast(ToastKind::Error, Notice::Uncertain.text(), None, cx);
                }
            }
        }
        cx.notify();
    }

    /// Check status: ask the server whether the uncertain send ran.
    pub fn queue_check(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(target) = self.open_queue_target() else {
            return;
        };
        if self.queue.checking.contains_key(id) {
            return;
        }
        let Some(attempt) = self.queue.queue.attempt_for_check(&target, id).cloned() else {
            return;
        };
        if let Some(live) = self.live.as_mut() {
            live.check_receipt(id, &target.session_id, &attempt);
            self.queue.checking.insert(id.to_string(), target);
        }
        cx.notify();
    }

    fn open_queue_target(&self) -> Option<QueueTarget> {
        self.queue_target(&self.selected_session()?)
    }

    /// The chips for the open session, with React's header facts.
    pub fn queue_view(&self) -> Option<crate::queue_chips::View> {
        let session = self.selected_session()?;
        let target = self.queue_target(&session)?;
        let running_command = self
            .live
            .as_ref()
            .and_then(|l| l.store.transcript(&session))
            .and_then(|t| t.lifecycle().running_command().map(str::to_string));
        let checking: Vec<String> = self.queue.checking.keys().cloned().collect();
        let chips = self
            .queue
            .queue
            .chips(&target, &checking, running_command.is_none());
        (!chips.is_empty()).then_some(crate::queue_chips::View {
            chips,
            running_command,
        })
    }
}
