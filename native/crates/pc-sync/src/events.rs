//! Per-event dispatch onto one transcript: the `switch` in
//! `packages/ui/src/lib/pi/event-reducer.ts` (`applyPiEvent`) plus the
//! extension reducers in `reducers/extensionReducers.ts` and
//! `reducers/bashReducers.ts`.
//!
//! Sequencing, tombstones, epochs and the session-level events that never
//! touch a transcript (`session.deleted`, `session.moved`, `session.openUrl`,
//! `session.archive`) live in `store.rs`.

use pc_protocol::model::{LiveExtras, SessionSnapshot};
use pc_protocol::payloads::{BashOutputPayload, BashRecordedPayload, NotifyPayload};
use pc_protocol::{BASH_CUSTOM_TYPE, BASH_OUTPUT_MAX_CHARS, Event, MessageRole, ModelSource};

use crate::model::{ExtensionInfo, Message, Ms, PartKind, Role};
use crate::reducer::{self, LiveActivity, ToolPhase};
use crate::transcript::{ExtensionError, MAX_EXTENSION_ERRORS, MAX_NOTICES, Notice, Transcript};

/// Apply one already-accepted event. `sequence` is the envelope sequence.
pub(crate) fn apply_event(t: &mut Transcript, event: &Event, sequence: u64, now: Ms) {
    match event {
        Event::SessionSnapshot(payload) => apply_snapshot(t, &payload.snapshot),
        Event::SessionLifecycle(p) => {
            let lifecycle = reducer::wire_lifecycle(&p.state, Some(&p.retry), p.command.as_deref());
            reducer::reduce_lifecycle(t, &lifecycle);
        }
        Event::AssistantMessageStart(p) => reducer::reduce_message_start(t, p),
        Event::AssistantMessageDelta(p) | Event::AssistantThinkingDelta(p) => {
            let kind = if matches!(event, Event::AssistantMessageDelta(_)) {
                PartKind::Text
            } else {
                PartKind::Thinking
            };
            if reducer::reduce_delta(
                t,
                kind,
                &p.message_id,
                p.part_id.as_deref(),
                p.content_index,
                &p.delta,
            ) {
                reducer::mark_output(t);
            }
        }
        Event::AssistantMessageEnd(p) => reducer::reduce_message_end(t, p, now),
        Event::ToolStart(p) | Event::ToolUpdate(p) | Event::ToolEnd(p) => {
            let phase = match event {
                Event::ToolStart(_) => ToolPhase::Start,
                Event::ToolUpdate(_) => ToolPhase::Update,
                _ => ToolPhase::End,
            };
            if reducer::reduce_tool(t, phase, p, now) {
                reducer::mark_output(t);
            }
        }
        Event::SessionQueue(depths) => {
            if t.queue != *depths {
                t.queue = *depths;
                t.mark_meta();
            }
        }
        Event::SessionModel(p) => {
            t.model = Some(p.model.clone());
            if p.source == Some(ModelSource::Extension) {
                t.extension_model_sequence = Some(sequence);
            }
            t.mark_meta();
        }
        Event::SessionThinking(p) => {
            t.thinking = Some(p.thinking.clone());
            t.mark_meta();
        }
        Event::SessionCompaction(info) => {
            t.compaction = Some((**info).clone());
            t.mark_meta();
        }
        Event::SessionError(p) => {
            reducer::reduce_error(t, p.code.as_str(), p.message.as_deref(), now)
        }
        Event::SessionInterrupted(p) => reducer::reduce_interrupted(t, p.streaming),
        Event::SessionTreeUpdated(_) => {
            t.ext.tree_revision += 1;
            t.mark_meta();
        }
        Event::SessionBash(p) => apply_bash(t, &p.bash),
        Event::SessionBashOutput(p) => apply_bash_output(t, p),
        Event::SessionBashRecorded(p) => apply_bash_recorded(t, p),
        Event::ExtensionEntry(p) => {
            let mut message = Message::new(p.id.clone(), Role::Extension, p.created_at);
            message.extension = Some(ExtensionInfo {
                custom_type: p.custom_type.clone(),
                data: p.data.clone(),
                ..ExtensionInfo::default()
            });
            insert_extension_message(t, message);
        }
        Event::ExtensionMessage(p) => {
            let mut message = Message::new(p.id.clone(), Role::Extension, p.created_at);
            message.text.clone_from(&p.text);
            message.extension = Some(ExtensionInfo {
                custom_type: p.custom_type.clone(),
                details: p.details.clone(),
                render: p.render.clone(),
                ..ExtensionInfo::default()
            });
            insert_extension_message(t, message);
        }
        Event::ExtensionNotify(p) => apply_notify(t, p, sequence, now),
        Event::ExtensionCatalog(_) => {
            t.ext.catalog_revision += 1;
            t.mark_meta();
        }
        Event::ExtensionTitle(p) => {
            t.ext.title.clone_from(&p.title);
            t.mark_meta();
        }
        Event::ExtensionStatus(p) => {
            match p.text.as_deref().filter(|text| !text.is_empty()) {
                Some(text) => t.ext.statuses.insert(p.key.clone(), text.to_owned()),
                None => t.ext.statuses.remove(&p.key),
            };
            t.mark_meta();
        }
        Event::ExtensionControl(p) => {
            let id = p
                .control
                .as_ref()
                .map(|c| c.id.clone())
                .or_else(|| p.id.clone());
            if let Some(id) = id {
                match &p.control {
                    Some(control) => match t.ext.controls.iter_mut().find(|c| c.id == id) {
                        Some(slot) => *slot = control.clone(),
                        None => t.ext.controls.push(control.clone()),
                    },
                    None => t.ext.controls.retain(|c| c.id != id),
                }
                t.mark_meta();
            }
        }
        Event::ExtensionWidget(p) => {
            match &p.lines {
                Some(lines) if !lines.is_empty() => {
                    let widget = pc_protocol::extension::ExtensionWidget {
                        key: p.key.clone(),
                        lines: lines.clone(),
                        placement: p.placement.clone(),
                    };
                    t.ext.widgets.insert(p.key.clone(), widget);
                }
                _ => {
                    t.ext.widgets.remove(&p.key);
                }
            }
            t.mark_meta();
        }
        Event::ExtensionDialog(dialog) => {
            if !t
                .ext
                .dialogs
                .iter()
                .any(|d| d.request_id == dialog.request_id)
            {
                t.ext.dialogs.push((**dialog).clone());
                t.mark_meta();
            }
        }
        Event::ExtensionDialogDismiss(p) => {
            t.dismiss_dialog(&p.request_id);
        }
        Event::ExtensionPanel(p) => {
            if crate::panels::reduce_panel_event(&mut t.ext.panels, p) {
                t.mark_meta();
            }
        }
        Event::ExtensionWorking(working) => {
            let message = working.message.clone().filter(|m| !m.is_empty());
            let visible = working.visible;
            t.ext.working = (message.is_some() || visible.is_some())
                .then_some(pc_protocol::extension::ExtensionWorking { message, visible });
            t.mark_meta();
        }
        Event::ExtensionEditorTrack(p) => {
            t.ext.draft_tracked = p.enabled;
            t.mark_meta();
        }
        Event::ExtensionCustom(meta) => {
            if t.ext.surfaces.insert(meta.surface_id.clone()) {
                t.mark_meta();
            }
        }
        Event::ExtensionCustomDismiss(p) => {
            if t.ext.surfaces.remove(&p.surface_id) {
                t.mark_meta();
            }
        }
        Event::ExtensionError(p) => {
            t.ext.errors.push_back(ExtensionError {
                source: p.source.clone(),
                event: p.event.clone(),
                message: p.message.clone(),
                created_at: now,
            });
            while t.ext.errors.len() > MAX_EXTENSION_ERRORS {
                t.ext.errors.pop_front();
            }
            t.mark_meta();
        }
        // Catalog-only, cursor-only, or owned by later tickets (custom frames
        // are pc-ui state; the editor op is composer state).
        Event::SessionUpdated(_)
        | Event::SessionInput(_)
        | Event::SessionDeleted(_)
        | Event::SessionMoved(_)
        | Event::SessionOpenUrl(_)
        | Event::SessionArchive(_)
        | Event::ExtensionEditor(_)
        | Event::ExtensionCustomFrame(_)
        | Event::Unknown { .. }
        | Event::Malformed { .. } => {}
    }
}

fn insert_extension_message(t: &mut Transcript, message: Message) {
    t.insert_message(message);
}

fn apply_notify(t: &mut Transcript, p: &NotifyPayload, sequence: u64, now: Ms) {
    let server_id = p.id.as_deref().filter(|id| !id.is_empty());
    if let Some(id) = server_id
        && t.ext.notices.iter().any(|n| n.server_id && n.id == id)
    {
        return;
    }
    t.ext.notices.push_back(Notice {
        id: server_id.map_or_else(|| format!("notice-{sequence}"), str::to_owned),
        server_id: server_id.is_some(),
        message: p.message.clone(),
        level: p.level.clone(),
        created_at: p.created_at.unwrap_or(now),
    });
    while t.ext.notices.len() > MAX_NOTICES {
        t.ext.notices.pop_front();
    }
    t.mark_meta();
}

/// Keep the newest `BASH_OUTPUT_MAX_CHARS` characters.
fn tail(output: &str) -> String {
    let count = output.chars().count();
    if count <= BASH_OUTPUT_MAX_CHARS {
        return output.to_owned();
    }
    output.chars().skip(count - BASH_OUTPUT_MAX_CHARS).collect()
}

fn apply_bash(t: &mut Transcript, bash: &pc_protocol::model::BashExecution) {
    let mut next = bash.clone();
    let previous = t.ext.bash.iter().position(|b| b.id == bash.id);
    next.output = match &bash.output {
        Some(output) => Some(tail(output)),
        None => previous.and_then(|i| t.ext.bash[i].output.clone()),
    };
    match previous {
        Some(index) => t.ext.bash[index] = next,
        None => t.ext.bash.push(next),
    }
    t.mark_meta();
}

fn apply_bash_output(t: &mut Transcript, p: &BashOutputPayload) {
    let Some(execution) = t.ext.bash.iter_mut().find(|b| b.id == p.id) else {
        return;
    };
    let current = execution.output.clone().unwrap_or_default();
    let output = if p.reset == Some(true) {
        tail(p.output.as_deref().unwrap_or(""))
    } else {
        tail(&format!("{current}{}", p.delta.as_deref().unwrap_or("")))
    };
    if output != current {
        execution.output = Some(output);
        t.mark_meta();
    }
}

fn apply_bash_recorded(t: &mut Transcript, p: &BashRecordedPayload) {
    if let Some(id) = &p.id
        && t.ext.bash.iter().any(|b| b.id == *id)
    {
        t.ext.bash.retain(|b| b.id != *id);
        t.mark_meta();
    }
    let recorded = &p.message;
    if recorded.custom_type != BASH_CUSTOM_TYPE {
        return;
    }
    let mut message = Message::new(recorded.id.clone(), Role::Extension, recorded.created_at);
    message.extension = Some(ExtensionInfo {
        custom_type: recorded.custom_type.clone(),
        details: serde_json::to_value(&recorded.details).ok(),
        ..ExtensionInfo::default()
    });
    insert_extension_message(t, message);
}

/// Replace extension live state with a snapshot's or detail's lists. A
/// present list (even empty) is the whole set; an absent one keeps the
/// current value, except surfaces, which the daemon omits when none are open.
pub(crate) fn apply_live_extras(t: &mut Transcript, extras: &LiveExtras) {
    let ext = &mut t.ext;
    if let Some(statuses) = &extras.extension_statuses {
        ext.statuses = statuses
            .iter()
            .map(|s| (s.key.clone(), s.text.clone()))
            .collect();
    }
    if let Some(controls) = &extras.extension_controls {
        ext.controls.clone_from(controls);
    }
    if let Some(widgets) = &extras.extension_widgets {
        ext.widgets = widgets.iter().map(|w| (w.key.clone(), w.clone())).collect();
    }
    if let Some(panels) = &extras.extension_panels {
        ext.panels = crate::panels::panels_from_snapshot(panels);
    }
    if let Some(dialogs) = &extras.extension_dialogs {
        ext.dialogs.clone_from(dialogs);
    }
    ext.title.clone_from(&extras.extension_title);
    ext.working.clone_from(&extras.extension_working);
    ext.draft_tracked = extras.extension_draft_tracked == Some(true);
    ext.surfaces = extras
        .extension_surfaces
        .iter()
        .flatten()
        .map(|s| s.meta.surface_id.clone())
        .collect();
    if let Some(bash) = &extras.bash_executions {
        ext.bash.clone_from(bash);
    }
    t.mark_meta();
}

/// `session.snapshot`: authoritative live state, never transcript content.
pub(crate) fn apply_snapshot(t: &mut Transcript, s: &SessionSnapshot) {
    let lifecycle = reducer::wire_lifecycle(&s.lifecycle, s.retry.as_ref(), s.command.as_deref());
    t.lifecycle = match &lifecycle {
        // The command is applied by `mark_hydrated_live_activity` below.
        crate::model::Lifecycle::Busy { .. } => crate::model::Lifecycle::BUSY,
        other => other.clone(),
    };
    t.compaction.clone_from(&s.compaction);
    if let Some(model) = &s.model {
        t.model = Some(model.clone());
    }
    if let Some(thinking) = &s.thinking {
        t.thinking = Some(thinking.clone());
    }
    if s.extension_model_sequence.is_some() {
        t.extension_model_sequence = s.extension_model_sequence;
    }
    if let Some(queue) = s.queue {
        t.queue = queue;
    }
    apply_live_extras(t, &s.extras);
    reducer::mark_hydrated_live_activity(
        t,
        LiveActivity {
            is_streaming: Some(s.is_streaming),
            lifecycle: Some(&lifecycle),
            infer_from_running_tools: false,
            settle_when_idle: true,
        },
    );
}

/// True for an assistant or user message start.
pub(crate) fn is_user_start(event: &Event) -> bool {
    matches!(event, Event::AssistantMessageStart(p) if p.role == MessageRole::User)
}
