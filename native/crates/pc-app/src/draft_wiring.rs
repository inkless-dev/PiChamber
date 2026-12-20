//! The shell side of the draft session (`useDraftRuntime.ts` and the parts of
//! `session-ui-draft-helpers.ts` that hand it to the first send): feeds
//! [`DraftRuntime`](crate::draft_runtime::DraftRuntime) the stream's draft events and its calls'
//! answers, performs its effects, fires its timers, starts and stops it with the open draft,
//! and keeps the remembered controls on disk.

use std::time::{Duration, Instant};

use gpui_kit::Context;
use pc_protocol::enums::ThinkingLevel;
use pc_protocol::extension::ComposerControl;
use pc_protocol::model::{ModelRef, Provider};
use serde_json::Value;

use crate::composer_toggles::{ControlValue, ToggleItem};
use crate::draft::DRAFT_KEY;
use crate::draft_runtime::{
    Composer, DraftRuntime, Effect, PICK_SETTLE, Remembered, Status, Target, target_of,
};
use crate::live::DraftAnswer;
use crate::selection::Choices;
use crate::shell::Shell;

/// The draft's pills: its plugin switches (with busy flags) and its controls with the values
/// they show.
pub type DraftPills = (
    Vec<(ToggleItem, bool)>,
    Vec<(ComposerControl, ControlValue)>,
);

/// React retries a failed start this long after its backoff ends.
const RETRY_SLACK: Duration = Duration::from_millis(50);

/// The draft runtime and what the shell keeps for it.
#[derive(Default)]
pub struct DraftWiring {
    pub rt: DraftRuntime,
    /// This server's remembered controls.
    pub remembered: Remembered,
    /// The whole remembered document: each server's under its address.
    doc: Value,
    server: String,
    /// The draft and folder `ensure` last ran for (`useEffect([directory, draftId, sending])`).
    ensured: Option<Target>,
    /// The composer selection last seen (`useConfigStore.subscribe`).
    seen: Option<(Option<ModelRef>, Option<ThinkingLevel>)>,
    /// When the armed wake-up fires.
    timer_at: Option<Instant>,
    /// A first send waiting (at most [`PICK_SETTLE`]) for clicks still running in the draft.
    pub waiting: Option<(crate::draft::FirstSend, Instant)>,
}

impl DraftWiring {
    /// Start from the persisted document (all servers).
    pub fn restore(doc: Value) -> Self {
        Self {
            doc: if doc.is_object() {
                doc
            } else {
                Value::Object(Default::default())
            },
            ..Self::default()
        }
    }

    /// A new connection: a fresh runtime, and that server's remembered controls.
    pub fn connect(&mut self, server: &str) {
        let doc = std::mem::take(&mut self.doc);
        *self = Self {
            remembered: Remembered::from_json(&doc[server]),
            doc,
            server: server.to_string(),
            ..Self::default()
        };
    }

    /// `rememberControls`; the document to save when something changed.
    fn remember(
        &mut self,
        directory: &str,
        controls: &[ComposerControl],
        authoritative: bool,
    ) -> Option<Value> {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        if !self
            .remembered
            .remember(directory, controls, authoritative, at)
            || self.server.is_empty()
        {
            return None;
        }
        if let Some(map) = self.doc.as_object_mut() {
            map.insert(self.server.clone(), self.remembered.to_json());
        }
        Some(self.doc.clone())
    }

    /// The draft's controls (its runtime's once reported, else the folder's remembered ones)
    /// with the value each shows, and whether its runtime is ready.
    pub fn controls(
        &self,
        draft_id: &str,
        directory: &str,
    ) -> (Vec<(ComposerControl, ControlValue)>, bool) {
        let controls = self
            .rt
            .controls_for(draft_id, directory)
            .unwrap_or_else(|| self.remembered.read(directory));
        let picks = self.rt.picks_for(draft_id);
        let shown = controls
            .iter()
            .map(|c| {
                let pick = picks.get(&c.id).map(|p| &p.value);
                (c.clone(), crate::composer_toggles::shown(c, pick))
            })
            .collect();
        (
            shown,
            self.rt.status_for(draft_id, directory) == Some(Status::Ready),
        )
    }
}

/// The composer as the runtime reads it: the draft's model and thinking choice.
struct DraftComposer<'a> {
    choices: &'a Choices,
    providers: &'a [Provider],
}

impl Composer for DraftComposer<'_> {
    fn selection(&self) -> (Option<ModelRef>, Option<ThinkingLevel>) {
        let e = self
            .choices
            .effective(DRAFT_KEY, None, None, self.providers);
        // `isPiThinkingLevel`.
        let thinking = e.thinking.filter(|t| !matches!(t, ThinkingLevel::Other(_)));
        (e.model, thinking)
    }

    fn listed(&self, model: &ModelRef) -> bool {
        crate::selection::find(self.providers, model).is_some()
    }

    fn supports(&self, model: &ModelRef, thinking: &ThinkingLevel) -> bool {
        crate::selection::levels(self.providers, model).contains(thinking)
    }
}

/// Run one runtime call with the composer as it is now, apply its composer changes at once
/// (later calls read them), and queue its other effects.
fn step(
    rt: &mut DraftRuntime,
    choices: &mut Choices,
    providers: &[Provider],
    out: &mut Vec<Effect>,
    call: impl FnOnce(&mut DraftRuntime, &dyn Composer) -> Vec<Effect>,
) {
    let effects = call(rt, &DraftComposer { choices, providers });
    for effect in effects {
        match effect {
            Effect::SetComposerModel(model) => choices.choose_model(DRAFT_KEY, model),
            Effect::SetComposerThinking(thinking) => {
                choices.choose_thinking(DRAFT_KEY, Some(thinking))
            }
            other => out.push(other),
        }
    }
}

impl Shell {
    /// The open draft's runtime target: none while a session is open, the draft is closed, or
    /// its session needs a worktree or branch first (`draftRuntimeTargetOf`).
    fn draft_runtime_target(&self) -> Option<Target> {
        let draft = self.draft.as_ref()?;
        target_of(
            self.draft_open(),
            &draft.id,
            Some(&draft.directory),
            draft.branch.is_some() || draft.worktree_from.is_some(),
            None,
        )
    }

    /// Feed the runtime what arrived, keep it started for the open draft, fire its timers and
    /// perform its effects. Runs after each drain.
    pub(crate) fn drive_draft(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let target = self.draft_runtime_target();
        let sending = self.draft.as_ref().is_some_and(|d| d.creating);
        let open_draft = self
            .draft_open()
            .then(|| self.draft.as_ref().map(|d| d.id.clone()))
            .flatten();
        // The open session's controls, remembered for the next draft in its folder.
        let open_controls = self.selected_session().and_then(|id| {
            let live = self.live.as_ref()?;
            let directory = live.store.catalog().get(&id)?.directory.clone();
            let controls = &live.store.transcript(&id)?.extensions().controls;
            (!controls.is_empty()).then(|| (directory, controls.clone()))
        });
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let inbox = live.draft_inbox.take();
        live.draft_switches.forget_unless(open_draft.as_deref());
        let live = &*live;
        let providers = live.providers.as_deref().unwrap_or(&[]);
        let w = &mut self.draft_rt;
        let choices = &mut self.controls.choices;
        let mut out = Vec::new();

        if inbox.reset {
            w.rt.on_reset(now);
            w.ensured = None;
        }
        for event in &inbox.events {
            step(&mut w.rt, choices, providers, &mut out, |rt, c| {
                rt.on_event(event, now, c)
            });
        }
        for answer in inbox.answers {
            match answer {
                DraftAnswer::Health { generation, result } => {
                    step(&mut w.rt, choices, providers, &mut out, |rt, c| {
                        rt.on_health(generation, result, now, c)
                    });
                }
                DraftAnswer::Created { generation, result } => {
                    step(&mut w.rt, choices, providers, &mut out, |rt, c| {
                        rt.on_created(generation, *result, now, c)
                    });
                }
                DraftAnswer::Control { token, result } => {
                    out.extend(w.rt.on_control_result(token, result, now));
                }
                DraftAnswer::PushFailed {
                    kind,
                    echo_token,
                    session,
                    gone,
                } => out.extend(w.rt.on_push_failed(kind, echo_token, &session, gone, now)),
            }
        }

        // The release watcher, then `useDraftRuntime`'s start and its retry after a failure.
        w.rt.forget_picks_unless(open_draft.as_deref());
        if w.rt.should_release(target.as_ref()) {
            out.extend(w.rt.release());
        }
        let wanted = target.clone().filter(|_| !sending);
        let retry_due = w.rt.status() == Some(Status::Failed)
            && w.rt.retry_at().is_some_and(|at| at + RETRY_SLACK <= now);
        if let Some(t) = &wanted
            && (w.ensured.as_ref() != Some(t) || retry_due)
        {
            out.extend(w.rt.ensure(t.clone(), now));
        }
        w.ensured = wanted;

        if w.rt.next_deadline().is_some_and(|at| at <= now) {
            step(&mut w.rt, choices, providers, &mut out, |rt, c| {
                rt.tick(now, c)
            });
        }

        // `useConfigStore.subscribe`: the composer's model or thinking changed.
        let selection = DraftComposer { choices, providers }.selection();
        if let Some(seen) = &w.seen
            && *seen != selection
        {
            w.rt.composer_changed(seen.0 != selection.0, now);
        }
        w.seen = Some(selection);

        let mut save = None;
        if let Some((directory, controls)) = open_controls {
            save = w.remember(&directory, &controls, false).or(save);
        }
        for effect in out {
            match effect {
                Effect::Toast(message) => {
                    self.toast(crate::toast::ToastKind::Error, &message, None, cx)
                }
                Effect::Remember {
                    directory,
                    controls,
                } => save = self.draft_rt.remember(&directory, &controls, true).or(save),
                effect => {
                    if let Some(live) = self.live.as_ref() {
                        live.draft_call(effect);
                    }
                }
            }
        }
        if let Some(doc) = save {
            self.persist.save_remembered(doc);
        }

        // A send waiting for the draft's clicks goes once they settle, or after 1.5 s.
        if let Some((_, until)) = &self.draft_rt.waiting {
            let id = self
                .draft
                .as_ref()
                .map(|d| d.id.clone())
                .unwrap_or_default();
            if (now >= *until || !self.draft_rt.rt.settling(&id))
                && let Some((first, _)) = self.draft_rt.waiting.take()
            {
                self.create_draft_session(first, cx);
            }
        }
        self.arm_draft_timer(now, cx);
    }

    /// Wake at the runtime's next deadline, a failed start's retry, or a waiting send's limit.
    fn arm_draft_timer(&mut self, now: Instant, cx: &mut Context<Self>) {
        let w = &self.draft_rt;
        let retry = (w.rt.status() == Some(Status::Failed) && w.ensured.is_some())
            .then(|| w.rt.retry_at().map(|at| at + RETRY_SLACK))
            .flatten();
        let Some(at) = [
            w.rt.next_deadline(),
            retry,
            w.waiting.as_ref().map(|(_, at)| *at),
        ]
        .into_iter()
        .flatten()
        .min() else {
            return;
        };
        if w.timer_at.is_some_and(|armed| armed <= at && armed > now) {
            return;
        }
        self.draft_rt.timer_at = Some(at);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(at.saturating_duration_since(Instant::now()))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.draft_rt.timer_at == Some(at) {
                    this.draft_rt.timer_at = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A switch flipped in the draft (`setDraft`): kept until the session exists.
    pub(crate) fn flip_draft_toggle(&mut self, item: &ToggleItem, cx: &mut Context<Self>) {
        let Some(id) = self.draft.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        if let Some(live) = self.live.as_mut() {
            live.draft_switches.flip(&id, item);
        }
        cx.notify();
    }

    /// A control clicked in the draft (`useDraftExtensionControls.run`): an action needs a
    /// ready runtime; a value waits for one.
    pub(crate) fn pick_draft_control(
        &mut self,
        control: &ComposerControl,
        choice: Option<ControlValue>,
        cx: &mut Context<Self>,
    ) {
        let Some((id, directory)) = self
            .draft
            .as_ref()
            .map(|d| (d.id.clone(), d.directory.clone()))
        else {
            return;
        };
        let (controls, ready) = self.draft_rt.controls(&id, &directory);
        if !crate::composer_toggles::has_value(control) && !ready {
            return;
        }
        let pick = self.draft_rt.rt.picks_for(&id).get(&control.id).cloned();
        if pick.as_ref().is_some_and(|p| p.sent_at.is_some()) {
            return;
        }
        let shown = controls
            .iter()
            .find(|(c, _)| c.id == control.id)
            .map_or_else(
                || crate::composer_toggles::control_value(control),
                |(_, v)| v.clone(),
            );
        let value = choice.unwrap_or_else(|| crate::composer_toggles::next_value(control, &shown));
        let effects = self.draft_rt.rt.pick(&id, control, value, Instant::now());
        for effect in effects {
            match effect {
                Effect::Toast(message) => {
                    self.toast(crate::toast::ToastKind::Error, &message, None, cx)
                }
                effect => {
                    if let Some(live) = self.live.as_ref() {
                        live.draft_call(effect);
                    }
                }
            }
        }
        cx.notify();
    }

    /// The draft's pills: its folder's plugin switches as flipped here, and its controls.
    pub(crate) fn draft_pills(&mut self) -> Option<DraftPills> {
        if !self.draft_open() {
            return None;
        }
        let draft = self.draft.as_ref()?;
        let live = self.live.as_ref()?;
        let toggles = live
            .toggles
            .plugins
            .get(&draft.directory)
            .map(|plugins| {
                live.draft_switches
                    .toggles(&draft.id, plugins)
                    .into_iter()
                    .map(|t| (t, false))
                    .collect()
            })
            .unwrap_or_default();
        let (controls, _) = self.draft_rt.controls(&draft.id, &draft.directory);
        Some((toggles, controls))
    }

    /// The draft's first send: wait (at most 1.5 s) for clicks still running in the draft
    /// session (`settleDraftPicks`), then create.
    pub(crate) fn send_from_draft(
        &mut self,
        first: crate::draft::FirstSend,
        cx: &mut Context<Self>,
    ) {
        let id = self
            .draft
            .as_ref()
            .map(|d| d.id.clone())
            .unwrap_or_default();
        if self.draft_rt.rt.settling(&id) {
            self.draft_rt.waiting = Some((first, Instant::now() + PICK_SETTLE));
            self.arm_draft_timer(Instant::now(), cx);
            return;
        }
        self.create_draft_session(first, cx);
    }
}
