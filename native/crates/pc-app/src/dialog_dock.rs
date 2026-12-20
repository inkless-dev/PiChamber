//! `ExtensionPromptDock`: a blocking extension dialog (`ctx.ui.select / confirm / input /
//! editor / choose`) docked above the composer, on the composer card's surface. The state
//! and rules are pc-ext's (`DialogDock`); this module draws it and wires keys and answers.
//!
//! Not yet here: ANSI colour in the texts (stripped), links in the request text, the "Other sessions need input" strip, and
//! the plugin hook that folds a question a chat component already draws.

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, BoxShadow, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, point, px,
};
use pc_ext::{DialogAnswer, DialogBody, DialogPrompt, KeyFocus, KeyOutcome};
use pc_protocol::enums::FormFieldType;
use pc_ui::{Button, ButtonSize, ButtonVariant, Icon, Palette, Typo, TypoExt, Ui};

use crate::shell::Shell;

/// The text fields of the dialog on screen, made when it appears.
struct Fields {
    request_id: String,
    /// `input`.
    line: Option<Entity<InputState>>,
    /// `editor`.
    editor: Option<Entity<TextareaState>>,
    /// `choose` with `allowNote`.
    note: Option<Entity<InputState>>,
    /// `form`: the text, number and textarea fields by field id. Checkbox and select values
    /// live only in the prompt's `FormState`.
    form: Vec<(String, FormInput)>,
}

enum FormInput {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

impl FormInput {
    fn focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        match self {
            Self::Line(e) => e.read(cx).focus_handle(cx).is_focused(window),
            Self::Area(e) => e.read(cx).focus_handle(cx).is_focused(window),
        }
    }
}

#[derive(Default)]
pub struct DockState {
    pub dock: pc_ext::DialogDock,
    focus: Option<FocusHandle>,
    fields: Option<Fields>,
    /// The countdown's repaint timer is running.
    ticking: bool,
    /// The form `select` field whose option list is open.
    select_open: Option<String>,
    /// Where the press that closed that list from outside went down (its own field's click
    /// from that press must not reopen it).
    select_closed_at: Option<gpui_kit::Point<gpui_kit::Pixels>>,
}

fn now_ms() -> u64 {
    crate::queue_wiring::now_ms() as u64
}

/// GPUI key names to the DOM names pc-ext matches.
fn dom_key(key: &str) -> Option<&str> {
    Some(match key {
        "escape" => "Escape",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "home" => "Home",
        "end" => "End",
        "enter" => "Enter",
        "space" => " ",
        k if k.chars().count() == 1 => k,
        _ => return None,
    })
}

impl Shell {
    /// Match the dock to the open session's dialog queue. Call after every drain that
    /// touched the transcript, and when the selection changes.
    pub fn sync_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_session();
        let changed = {
            let dialogs = selected.as_deref().and_then(|id| {
                let t = self.live.as_ref()?.store.transcript(id)?;
                Some((id, t.extensions().dialogs.as_slice()))
            });
            let sessions: Vec<(&str, &[pc_protocol::extension::DialogPayload])> =
                dialogs.into_iter().collect();
            let target = pc_ext::pick_target(&sessions, selected.as_deref(), true);
            self.dialogs.dock.sync(target, now_ms())
        };
        if !changed {
            return;
        }
        let shown = self
            .dialogs
            .dock
            .prompt()
            .map(|p| p.request().request_id.clone());
        let fresh = shown.as_deref() != self.dialogs.fields.as_ref().map(|f| f.request_id.as_str());
        if fresh {
            self.dialogs.fields = None;
            if let Some(prompt) = self.dialogs.dock.prompt().cloned() {
                self.open_dialog_fields(&prompt, window, cx);
            }
        }
        self.arm_dialog_tick(cx);
        cx.notify();
    }

    /// Make the dialog's fields and take focus (`autoFocus`, or the dock itself unless the
    /// composer holds a draft).
    fn open_dialog_fields(
        &mut self,
        prompt: &DialogPrompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = prompt.request();
        let placeholder = request
            .placeholder
            .as_deref()
            .map(pc_ext::strip_ansi)
            .unwrap_or_default();
        let mut fields = Fields {
            request_id: request.request_id.clone(),
            line: None,
            editor: None,
            note: None,
            form: Vec::new(),
        };
        match prompt.body() {
            DialogBody::Input => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = e {
                        this.submit_dialog_text(window, cx);
                    }
                })
                .detach();
                fields.line = Some(input);
            }
            DialogBody::Editor => {
                let prefill = request.prefill.clone().unwrap_or_default();
                let editor = cx.new(|cx| {
                    let mut state = TextareaState::new(window, cx)
                        .rows(4)
                        .placeholder(placeholder);
                    state.set_value(prefill, window, cx);
                    state
                });
                fields.editor = Some(editor);
            }
            DialogBody::Choose if request.allow_note == Some(true) => {
                fields.note =
                    Some(cx.new(|cx| {
                        InputState::new(window, cx).placeholder("Add a note (optional)")
                    }));
            }
            DialogBody::Form => {
                for field in prompt.fields() {
                    let id = field.id.clone();
                    let initial = pc_ext::dialog::form_initial_value(field);
                    let placeholder = field
                        .placeholder
                        .as_deref()
                        .map(pc_ext::strip_ansi)
                        .unwrap_or_default();
                    let input = match field.field_type {
                        FormFieldType::Checkbox | FormFieldType::Select => continue,
                        FormFieldType::Textarea => {
                            let area = cx.new(|cx| {
                                let mut state = TextareaState::new(window, cx)
                                    .rows(2)
                                    .placeholder(placeholder);
                                state.set_value(initial, window, cx);
                                state
                            });
                            let field_id = id.clone();
                            cx.subscribe_in(&area, window, move |this, area, e, _, cx| {
                                if let InputEvent::Change = e {
                                    let value = area.read(cx).value().to_string();
                                    this.set_form_value(&field_id, value, cx);
                                }
                            })
                            .detach();
                            FormInput::Area(area)
                        }
                        _ => {
                            let line = cx.new(|cx| {
                                let mut state =
                                    InputState::new(window, cx).placeholder(placeholder);
                                state.set_value(initial, window, cx);
                                state
                            });
                            let field_id = id.clone();
                            cx.subscribe_in(&line, window, move |this, line, e, _, cx| match e {
                                InputEvent::Change => {
                                    let value = line.read(cx).value().to_string();
                                    this.set_form_value(&field_id, value, cx);
                                }
                                // A text field's Enter submits the form, as in an HTML form.
                                InputEvent::PressEnter { .. } => this.submit_dialog_form(cx),
                                _ => {}
                            })
                            .detach();
                            FormInput::Line(line)
                        }
                    };
                    fields.form.push((id, input));
                }
            }
            _ => {}
        }
        let draft = !self.composer.read(cx).value().trim().is_empty();
        if let Some(line) = &fields.line {
            line.update(cx, |s, cx| s.focus(window, cx));
        } else if let Some(editor) = &fields.editor {
            editor.update(cx, |s, cx| s.focus(window, cx));
        } else if !draft {
            let handle = self
                .dialogs
                .focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            window.focus(&handle, cx);
        }
        self.dialogs.fields = Some(fields);
    }

    /// Repaint once a second while a countdown shows (display only; nothing is sent at 0).
    fn arm_dialog_tick(&mut self, cx: &mut Context<Self>) {
        let counting = self
            .dialogs
            .dock
            .prompt()
            .and_then(|p| p.remaining_seconds(now_ms()))
            .is_some_and(|s| s > 0);
        if !counting || self.dialogs.ticking {
            return;
        }
        self.dialogs.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.dialogs.ticking = false;
                this.arm_dialog_tick(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Send `answer` for the dialog on screen (once; a second press while it is in flight
    /// does nothing).
    pub fn answer_dialog(&mut self, answer: DialogAnswer, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let Some(prompt) = self.dialogs.dock.prompt_mut() else {
            return;
        };
        let catalog_dir = live
            .store
            .catalog()
            .get(prompt.session_id())
            .map(|e| e.directory.clone());
        let directory = pc_ext::answer_directory(catalog_dir.as_deref(), None);
        if let Some(submit) = prompt.submit(answer, directory.as_deref()) {
            live.respond_dialog(submit);
        }
        cx.notify();
    }

    /// Submit for `input` and `editor`: the text as typed.
    fn submit_dialog_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.dialogs.fields.as_ref().and_then(|f| {
            f.line
                .as_ref()
                .map(|e| e.read(cx).value().to_string())
                .or_else(|| f.editor.as_ref().map(|e| e.read(cx).value().to_string()))
        });
        let Some(text) = text else {
            return;
        };
        let _ = window;
        if let Some(prompt) = self.dialogs.dock.prompt_mut() {
            prompt.set_text(&text);
        }
        self.answer_dialog(DialogAnswer::value(text), cx);
    }

    fn set_form_value(&mut self, field_id: &str, value: String, cx: &mut Context<Self>) {
        if let Some(prompt) = self.dialogs.dock.prompt_mut() {
            prompt.form_mut().set(field_id, value);
            cx.notify();
        }
    }

    /// A checkbox press: flip `true` / `false`.
    fn toggle_form_checkbox(&mut self, field_id: &str, cx: &mut Context<Self>) {
        if let Some(prompt) = self.dialogs.dock.prompt_mut() {
            let next = if prompt.form().value(field_id) == "true" {
                "false"
            } else {
                "true"
            };
            prompt.form_mut().set(field_id, next);
            cx.notify();
        }
    }

    fn toggle_form_select(
        &mut self,
        field_id: &str,
        press: Option<gpui_kit::Point<gpui_kit::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if press.is_some() && self.dialogs.select_closed_at.take() == press {
            return;
        }
        self.dialogs.select_open = match self.dialogs.select_open.take() {
            Some(open) if open == field_id => None,
            _ => Some(field_id.to_string()),
        };
        cx.notify();
    }

    fn close_form_select(
        &mut self,
        press: Option<gpui_kit::Point<gpui_kit::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if self.dialogs.select_open.take().is_some() {
            self.dialogs.select_closed_at = press;
            cx.notify();
        }
    }

    fn pick_form_option(&mut self, field_id: &str, option: String, cx: &mut Context<Self>) {
        self.dialogs.select_open = None;
        self.set_form_value(field_id, option, cx);
    }

    /// The form's Submit (or Enter in a text field): validate, then send the values; a
    /// blocked submit shows the alert.
    fn submit_dialog_form(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let Some(prompt) = self.dialogs.dock.prompt_mut() else {
            return;
        };
        let catalog_dir = live
            .store
            .catalog()
            .get(prompt.session_id())
            .map(|e| e.directory.clone());
        let directory = pc_ext::answer_directory(catalog_dir.as_deref(), None);
        if let pc_ext::dialog::FormSubmit::Send(submit) = prompt.submit_form(directory.as_deref()) {
            live.respond_dialog(*submit);
        }
        cx.notify();
    }

    fn choose_dialog(&mut self, index: usize, cx: &mut Context<Self>) {
        let note = self
            .dialogs
            .fields
            .as_ref()
            .and_then(|f| f.note.as_ref())
            .map(|n| n.read(cx).value().to_string())
            .unwrap_or_default();
        let Some(prompt) = self.dialogs.dock.prompt_mut() else {
            return;
        };
        prompt.set_note(&note);
        let Some(choice) = prompt.choices().get(index) else {
            return;
        };
        let note = if prompt.request().allow_note == Some(true) {
            prompt.note().to_string()
        } else {
            String::new()
        };
        let answer = DialogAnswer::choice(&choice.id, &note);
        self.answer_dialog(answer, cx);
    }

    /// Answers that came back: hide the dialog and return focus, or show the error.
    pub fn settle_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        if live.dialog_results.is_empty() {
            return;
        }
        let results = std::mem::take(&mut live.dialog_results);
        let mut focus_composer = false;
        for (ticket, result) in results {
            let outcome = self.dialogs.dock.finish(&ticket, &result);
            if let Some(d) = outcome.dismissed {
                live.store.dismiss_dialog(&d.session_id, &d.request_id);
            }
            focus_composer |= outcome.focus_composer;
        }
        if focus_composer {
            self.composer.update(cx, |s, cx| s.focus(window, cx));
        }
        self.sync_dialogs(window, cx);
        cx.notify();
    }

    /// The dock's `handleKeyDown`.
    fn dialog_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = dom_key(&e.keystroke.key) else {
            return;
        };
        if e.keystroke.modifiers.control || e.keystroke.modifiers.alt {
            // Ctrl/Cmd+Enter submits an editor; nothing else is a shortcut.
            if key == "Enter"
                && self.dialogs.dock.prompt().map(DialogPrompt::body) == Some(DialogBody::Editor)
            {
                cx.stop_propagation();
                self.submit_dialog_text(window, cx);
            }
            return;
        }
        let in_note = self
            .dialogs
            .fields
            .as_ref()
            .and_then(|f| f.note.as_ref())
            .is_some_and(|n| n.read(cx).focus_handle(cx).is_focused(window));
        let in_text = self.dialogs.fields.as_ref().is_some_and(|f| {
            f.line
                .as_ref()
                .is_some_and(|n| n.read(cx).focus_handle(cx).is_focused(window))
                || f.editor
                    .as_ref()
                    .is_some_and(|n| n.read(cx).focus_handle(cx).is_focused(window))
                || f.form.iter().any(|(_, input)| input.focused(window, cx))
        });
        // In a text field only Escape is a shortcut; Enter is the field's own.
        if in_text && key != "Escape" {
            return;
        }
        let note = self
            .dialogs
            .fields
            .as_ref()
            .and_then(|f| f.note.as_ref())
            .map(|n| n.read(cx).value().to_string());
        let Some(prompt) = self.dialogs.dock.prompt_mut() else {
            return;
        };
        // `choose` answers carry the note typed so far.
        if let Some(note) = note {
            prompt.set_note(&note);
        }
        let focus = KeyFocus {
            in_note_input: in_note,
            on_option: false,
            on_other_control: false,
        };
        match prompt.on_key(key, focus) {
            KeyOutcome::Ignored => {}
            KeyOutcome::Highlighted(_) => {
                cx.stop_propagation();
                cx.notify();
            }
            KeyOutcome::Answer(answer) => {
                cx.stop_propagation();
                self.answer_dialog(answer, cx);
            }
        }
    }
}

/// The dock card (`relative mb-2`, the composer card's radius, fill and shadow).
/// `ExtensionPromptDock`'s column: the other-sessions strip over this session's dialog. The
/// strip keeps the column up while other sessions wait, even with no dialog here.
pub fn render(
    state: &DockState,
    others: &[crate::model::NeedingInput],
    cx: &Context<Shell>,
) -> Option<AnyElement> {
    let strip = (!others.is_empty()).then(|| others_strip(others, cx));
    let card = dialog_card(state, cx);
    if strip.is_none() && card.is_none() {
        return None;
    }
    Some(
        div()
            .w_full()
            .mb_2()
            .flex()
            .flex_col()
            .gap_2()
            .children(strip)
            .children(card)
            .into_any_element(),
    )
}

/// At most this many waiting sessions are listed; the rest are "+N more".
const MAX_OTHERS_SHOWN: usize = 3;

/// `OtherSessionsNeedInputStrip`: a row per waiting session (dot, title, request count, Open).
fn others_strip(others: &[crate::model::NeedingInput], cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let muted = p.c("muted-foreground");
    let rows = others.iter().take(MAX_OTHERS_SHOWN).map(|item| {
        let id = item.id.clone();
        div()
            .flex()
            .min_h(px(44.))
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .child(needs_input_dot(p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(p.c("foreground"))
                    .child(item.title.clone()),
            )
            .when(item.pending.count > 1, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(muted)
                        .child(format!("{} requests", item.pending.count)),
                )
            })
            .child(
                Button::new(SharedString::from(format!("open-waiting-{id}")), "Open")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_session(id.clone(), cx)),
                    ),
            )
    });
    let remaining = others.len().saturating_sub(MAX_OTHERS_SHOWN);
    div()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(p.c("border").opacity(0.8))
        .bg(p.c("card"))
        .p(px(6.))
        // shadow-md
        .shadow(vec![
            BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.1),
                offset: point(px(0.), px(4.)),
                blur_radius: px(6.),
                spread_radius: px(-1.),
                inset: false,
            },
            BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.1),
                offset: point(px(0.), px(2.)),
                blur_radius: px(4.),
                spread_radius: px(-2.),
                inset: false,
            },
        ])
        .child(div().flex().flex_col().children(rows))
        .when(remaining > 0, |d| {
            d.child(
                div()
                    .px_2()
                    .pb_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(muted)
                    .child(format!("+{remaining} more")),
            )
        })
        .into_any_element()
}

/// `SessionNeedsInputIndicator`: a 6 px `status-warning` dot.
pub fn needs_input_dot(p: &Palette) -> gpui_kit::Div {
    div()
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .bg(p.c("status-warning"))
}

/// The dialog card itself (`role="dialog"`).
fn dialog_card(state: &DockState, cx: &Context<Shell>) -> Option<AnyElement> {
    let prompt = state.dock.prompt()?;
    let p = &Ui::get(cx).palette;
    let parts = prompt.title_parts();
    let collapsed = prompt.collapsed();
    let raw_label = parts.label.clone();
    let raw_text = parts.text.clone();
    let text = Some(pc_ext::strip_ansi(&parts.text)).filter(|t| !t.is_empty());
    let subtle = p.c("subtle-foreground");
    let muted = p.c("muted-foreground");

    let mut title = div()
        .id("dialog-toggle")
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(p) = this.dialogs.dock.prompt_mut() {
                p.toggle_collapsed();
            }
            cx.notify();
        }))
        .child(
            div()
                .min_w_0()
                .truncate()
                .typo(Typo::Meta)
                .text_color(muted)
                .map(|d| {
                    if collapsed && text.is_some() {
                        d.flex_none().max_w(gpui_kit::relative(0.5))
                    } else {
                        d.flex_1()
                    }
                })
                .child(match &raw_label {
                    Some(l) => crate::ansi_text::ansi_text("dialog-label", l, false, p),
                    None => "Extension".into_any_element(),
                }),
        );
    if collapsed && let Some(text) = &text {
        title = title
            .child(div().typo(Typo::Meta).text_color(subtle).child("·"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .typo(Typo::Meta)
                    .text_color(p.c("foreground"))
                    .child(pc_ext::first_plain_line(text)),
            );
    }
    title = title.child(
        Icon::new(if collapsed {
            "arrow-down-s"
        } else {
            "arrow-up-s"
        })
        .size(16.)
        .color(subtle),
    );

    let queue = state.dock.queue_len();
    let remaining = prompt.remaining_seconds(now_ms());
    let side = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .when(queue > 1, |d| {
            d.child(
                div()
                    .rounded_full()
                    .bg(p.c("muted"))
                    .px_2()
                    .py(px(2.))
                    .typo(Typo::Micro)
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(format!("1 of {queue}")),
            )
        })
        .when_some(remaining, |d, s| {
            d.child(
                div()
                    .typo(Typo::Micro)
                    .font_family(Ui::get(cx).fonts.mono.clone())
                    .text_color(muted)
                    .child(format!("{s}s")),
            )
        })
        .child(
            Button::new("dialog-esc", "Esc")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Xs)
                .pad_x(6.)
                .muted()
                .on_click(
                    cx.listener(|this, _, _, cx| this.answer_dialog(DialogAnswer::cancel(), cx)),
                ),
        );
    let header = div()
        .flex()
        .items_center()
        .gap_2()
        .py(px(10.))
        .pl_4()
        .pr(px(10.))
        .child(title)
        .child(side);

    let body = (!collapsed).then(|| {
        let content = match prompt.body() {
            DialogBody::Select | DialogBody::Choose => options_body(prompt, state, p, cx),
            DialogBody::Confirm => confirm_body(prompt, p, cx),
            DialogBody::Input | DialogBody::Editor => text_body(prompt, state, p, cx),
            DialogBody::Form => form_body(prompt, state, p, cx),
            DialogBody::Unknown => form_fallback(prompt, p, cx),
        };
        div()
            .px_4()
            .pb_3()
            .when(text.is_some(), |d| {
                d.child(
                    div()
                        .id("dialog-question")
                        .mb(px(10.))
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .typo(Typo::UiLabel)
                        .text_color(p.c("foreground"))
                        .child(crate::ansi_text::ansi_text(
                            "dialog-question-text",
                            &raw_text,
                            true,
                            p,
                        )),
                )
            })
            .child(
                div()
                    .when(prompt.responding(), |d| d.opacity(0.6))
                    .child(content),
            )
    });
    let error = prompt.response_error().then(|| {
        div()
            .px_4()
            .pb_3()
            .typo(Typo::Xs)
            .text_color(p.c("status-error"))
            .child(pc_ext::dialog::RESPONSE_ERROR_TEXT)
    });

    let focus = state.focus.clone();
    let card = div()
        .id("dialog-dock")
        .relative()
        .overflow_hidden()
        .rounded(px(24.))
        .bg(p.c("surface-elevated"))
        .shadow(vec![
            BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.03),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(1.),
                inset: false,
            },
            BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.16),
                offset: point(px(0.), px(6.)),
                blur_radius: px(20.),
                spread_radius: px(-6.),
                inset: false,
            },
        ])
        .when_some(focus, |d, f| d.track_focus(&f))
        .on_key_down(cx.listener(Shell::dialog_key))
        .child(header)
        .children(body)
        .children(error);
    Some(card.into_any_element())
}

/// `SelectBody` / `ChooseBody`: radio rows with quick keys 1–9; `choose` adds a
/// description per row and the note field.
fn options_body(
    prompt: &DialogPrompt,
    state: &DockState,
    p: &Palette,
    cx: &Context<Shell>,
) -> AnyElement {
    let choose = prompt.body() == DialogBody::Choose;
    let rows: Vec<(String, Option<String>)> = if choose {
        prompt
            .choices()
            .iter()
            .map(|c| (c.label.clone(), c.description.clone()))
            .collect()
    } else {
        prompt.options().iter().map(|o| (o.clone(), None)).collect()
    };
    let highlighted = prompt.highlighted();
    let hover = p.c("interactive-hover");
    let list = div()
        .id("dialog-options")
        .mx(px(-8.))
        .flex()
        .flex_col()
        .max_h(px(240.))
        .overflow_y_scroll()
        .children(
            rows.into_iter()
                .enumerate()
                .map(|(i, (label, description))| {
                    let on = i == highlighted;
                    let label_color = if on || choose {
                        p.c("foreground")
                    } else {
                        p.c("muted-foreground")
                    };
                    div()
                        .id(SharedString::from(format!("dialog-option-{i}")))
                        .flex()
                        .w_full()
                        .items_start()
                        .gap(px(10.))
                        .rounded(px(12.))
                        .px_2()
                        .py(px(6.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(hover))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.dialogs.dock.prompt_mut()
                                && p.highlighted() != i
                            {
                                p.set_highlighted(i);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if choose {
                                this.choose_dialog(i, cx);
                            } else if let Some(option) = this
                                .dialogs
                                .dock
                                .prompt()
                                .and_then(|p| p.options().get(i).cloned())
                            {
                                this.answer_dialog(DialogAnswer::value(option), cx);
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .h(px(20.))
                                .flex_none()
                                .items_center()
                                .child(radio(on, p)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().typo(Typo::UiLabel).text_color(label_color).child(
                                    crate::ansi_text::ansi_text(
                                        SharedString::from(format!("dialog-option-text-{i}")),
                                        &label,
                                        false,
                                        p,
                                    ),
                                ))
                                .when_some(description, |d, text| {
                                    d.child(
                                        div()
                                            .typo(Typo::Meta)
                                            .text_color(p.c("muted-foreground"))
                                            .child(crate::ansi_text::ansi_text(
                                                SharedString::from(format!(
                                                    "dialog-option-note-{i}"
                                                )),
                                                &text,
                                                false,
                                                p,
                                            )),
                                    )
                                }),
                        )
                        .when(i < 9, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .h(px(20.))
                                    .flex_none()
                                    .items_center()
                                    .child(kbd(&(i + 1).to_string(), p)),
                            )
                        })
                }),
        );
    div()
        .children(message(prompt, 8., p))
        .child(list)
        .when_some(
            state.fields.as_ref().and_then(|f| f.note.clone()),
            |d, note| {
                d.child(
                    field_frame(p)
                        .mt_2()
                        .child(Input::new(&note).appearance(false).bordered(false)),
                )
            },
        )
        .into_any_element()
}

/// `ConfirmBody`: the message, then No (N) and Yes (Y).
fn confirm_body(prompt: &DialogPrompt, p: &Palette, cx: &Context<Shell>) -> AnyElement {
    div()
        .children(message(prompt, 12., p))
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("dialog-no", "No (N)")
                        .variant(ButtonVariant::Outline)
                        .on_click(
                            cx.listener(|this, _, _, cx| {
                                this.answer_dialog(DialogAnswer::no(), cx)
                            }),
                        ),
                )
                .child(Button::new("dialog-yes", "Yes (Y)").on_click(
                    cx.listener(|this, _, _, cx| this.answer_dialog(DialogAnswer::yes(), cx)),
                )),
        )
        .into_any_element()
}

/// `InputEditorBody`: a line or a 4-row editor, then Cancel and Submit (an `input` needs
/// non-blank text for Submit; Enter sends whatever is typed).
fn text_body(
    prompt: &DialogPrompt,
    state: &DockState,
    p: &Palette,
    cx: &Context<Shell>,
) -> AnyElement {
    let fields = state.fields.as_ref();
    let (field, blank) = match (
        fields.and_then(|f| f.line.clone()),
        fields.and_then(|f| f.editor.clone()),
    ) {
        (Some(line), _) => {
            let blank = line.read(cx).value().trim().is_empty();
            (
                Some(
                    field_frame(p)
                        .child(Input::new(&line).appearance(false).bordered(false))
                        .into_any_element(),
                ),
                blank,
            )
        }
        (None, Some(editor)) => (
            Some(
                field_frame(p)
                    .p_2()
                    .child(Textarea::new(&editor).appearance(false).bordered(false))
                    .into_any_element(),
            ),
            false,
        ),
        _ => (None, true),
    };
    let editor = prompt.body() == DialogBody::Editor;
    div()
        .children(message(prompt, 8., p))
        .children(field)
        .child(
            div()
                .mt(px(10.))
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("dialog-cancel", "Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.answer_dialog(DialogAnswer::cancel(), cx)
                        })),
                )
                .child(
                    Button::new("dialog-submit", "Submit")
                        .disabled(!editor && blank)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.submit_dialog_text(window, cx)),
                        ),
                ),
        )
        .into_any_element()
}

/// `FormBody`: the message, then each field (label with a red `*` when required, and its
/// input; a checkbox is one row), at most 240 px before scrolling; the alert after a blocked
/// submit; Cancel and Submit.
fn form_body(
    prompt: &DialogPrompt,
    state: &DockState,
    p: &Palette,
    cx: &Context<Shell>,
) -> AnyElement {
    let form = prompt.form();
    let fg = p.c("foreground");
    let inputs = state
        .fields
        .as_ref()
        .map(|f| f.form.as_slice())
        .unwrap_or(&[]);
    let rows = prompt.fields().iter().map(|field| {
        let id = field.id.clone();
        let label = crate::ansi_text::ansi_text(
            SharedString::from(format!("form-label-{id}")),
            &field.label,
            false,
            p,
        );
        if field.field_type == FormFieldType::Checkbox {
            let checked = form.value(&field.id) == "true";
            return div()
                .id(SharedString::from(format!("form-check-{id}")))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(14.))
                .line_height(px(20.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_form_checkbox(&id, cx)))
                .child(checkbox(checked, p))
                .child(label)
                .into_any_element();
        }
        let input = match field.field_type {
            FormFieldType::Select => select_field(field, form.value(&field.id), state, p, cx),
            _ => match inputs.iter().find(|(fid, _)| *fid == field.id) {
                Some((_, FormInput::Line(line))) => field_frame(p)
                    .child(Input::new(line).appearance(false).bordered(false))
                    .into_any_element(),
                // `rows={2}`: two 20 px lines inside `p-1.5` and the border, 54 px.
                Some((_, FormInput::Area(area))) => field_frame(p)
                    .py(px(6.))
                    .child(
                        Textarea::new(area)
                            .appearance(false)
                            .bordered(false)
                            .h(px(40.)),
                    )
                    .into_any_element(),
                None => div().into_any_element(),
            },
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(14.))
            .child(
                div()
                    .flex()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(label)
                    .when(field.required == Some(true), |d| {
                        d.child(div().text_color(p.c("status-error")).child("\u{a0}*"))
                    }),
            )
            .child(input)
            .into_any_element()
    });
    let alert = form.blocked(prompt.fields()).map(|text| {
        div()
            .mt_2()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(p.c("status-error"))
            .child(text)
    });
    div()
        .children(message(prompt, 8., p))
        .child(
            div()
                .id("form-fields")
                .flex()
                .flex_col()
                .gap(px(10.))
                .max_h(px(240.))
                .overflow_y_scroll()
                .children(rows),
        )
        .children(alert)
        .child(
            div()
                .mt(px(10.))
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("dialog-cancel", "Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.answer_dialog(DialogAnswer::cancel(), cx)
                        })),
                )
                .child(
                    Button::new("dialog-submit", "Submit")
                        .on_click(cx.listener(|this, _, _, cx| this.submit_dialog_form(cx))),
                ),
        )
        .into_any_element()
}

/// A form `select`: the frame shows the value and a chevron; pressing it lists the options
/// below (the native `<select>` popup), and an option press picks it.
fn select_field(
    field: &pc_protocol::extension::FormField,
    value: &str,
    state: &DockState,
    p: &Palette,
    cx: &Context<Shell>,
) -> AnyElement {
    let open = state.select_open.as_deref() == Some(field.id.as_str());
    let id = field.id.clone();
    let frame = field_frame(p)
        .id(SharedString::from(format!("form-select-{id}")))
        .flex()
        .items_center()
        .justify_between()
        // A `<select>` is 32 px tall: 18 px of content inside `p-1.5` and the border.
        .px(px(10.))
        .py(px(6.))
        .h(px(32.))
        .line_height(px(18.))
        .cursor_pointer()
        .on_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, _, cx| {
            let press = match e {
                gpui_kit::ClickEvent::Mouse(m) => Some(m.down.position),
                _ => None,
            };
            this.toggle_form_select(&id, press, cx)
        }))
        .child(div().min_w_0().truncate().child(value.to_string()))
        .child(
            Icon::new("arrow-down-s")
                .size(14.)
                .color(p.c("muted-foreground")),
        );
    let list = open.then(|| {
        let hover = p.c("interactive-hover");
        let selected = p.c("interactive-selection");
        let options = field.options.clone().unwrap_or_default();
        let rows =
            options.into_iter().enumerate().map(|(ix, option)| {
                let id = field.id.clone();
                let chosen = option == value;
                div()
                    .id(("form-option", ix))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .cursor_pointer()
                    .when(chosen, |d| d.bg(selected))
                    .hover(move |s| s.bg(hover))
                    .child(option.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_form_option(&id, option.clone(), cx)
                    }))
            });
        gpui_kit::deferred(
            // Under the 32 px field, 2 px apart, like Chrome's `<select>` popup.
            gpui_kit::anchored()
                .position_mode(gpui_kit::AnchoredPositionMode::Local)
                .position(gpui_kit::point(px(0.), px(34.)))
                .snap_to_window_with_margin(px(8.))
                .child(
                    pc_ui::popover::surface(p, Some(p.c("surface-elevated")))
                        .id("form-select-list")
                        .min_w(px(200.))
                        .p_1()
                        .occlude()
                        .on_mouse_down_out(cx.listener(
                            |this, e: &gpui_kit::MouseDownEvent, _, cx| {
                                this.close_form_select(Some(e.position), cx)
                            },
                        ))
                        .children(rows),
                ),
        )
        .with_priority(3)
    });
    div()
        .flex()
        .flex_col()
        .child(frame)
        .children(list)
        .into_any_element()
}

/// `<input type="checkbox" className="size-4">`: a 16 px box, filled `primary-base` with a
/// check when on.
fn checkbox(checked: bool, p: &Palette) -> gpui_kit::Div {
    let d = div()
        .flex()
        .flex_none()
        .size(px(16.))
        .items_center()
        .justify_center()
        .rounded(px(3.));
    if checked {
        d.bg(p.c("primary-base")).child(
            Icon::new("check")
                .size(12.)
                .color(p.c("primary-foreground")),
        )
    } else {
        d.border_1().border_color(p.c("interactive-border-hover"))
    }
}

/// An unknown dialog method: the message and Cancel, so the agent is never stuck.
fn form_fallback(prompt: &DialogPrompt, p: &Palette, cx: &Context<Shell>) -> AnyElement {
    div()
        .children(message(prompt, 8., p))
        .child(
            div().mt(px(10.)).flex().justify_end().child(
                Button::new("dialog-cancel", "Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.answer_dialog(DialogAnswer::cancel(), cx)
                        }),
                    ),
            ),
        )
        .into_any_element()
}

/// `<p className="mb-N text-sm text-muted-foreground">` for `request.message`.
fn message(prompt: &DialogPrompt, gap: f32, p: &Palette) -> Option<gpui_kit::Div> {
    let text = prompt.request().message.as_deref()?;
    Some(
        div()
            .mb(px(gap))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(p.c("muted-foreground"))
            .child(crate::ansi_text::ansi_text(
                "dialog-message",
                text,
                false,
                p,
            )),
    )
}

/// `w-full rounded-md border bg-transparent px-2.5 py-1.5 text-sm`.
fn field_frame(p: &Palette) -> gpui_kit::Div {
    div()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(p.c("border"))
        .px(px(10. - 8.))
        .text_size(px(14.))
}

/// The decorative `Radio`: 14 px; checked fills `primary-base` at 80% with a 5 px white
/// dot, unchecked is `background` with a 1 px `interactive-border-hover` ring.
fn radio(checked: bool, p: &Palette) -> gpui_kit::Div {
    let d = div()
        .flex()
        .flex_none()
        .size(px(14.))
        .items_center()
        .justify_center()
        .rounded_full();
    if checked {
        d.bg(p.mix("primary-base", 80.0, None)).child(
            div()
                .size(px(5.))
                .rounded_full()
                .bg(gpui_kit::hsla(0., 0., 1., 1.)),
        )
    } else {
        d.bg(p.c("background"))
            .border_1()
            .border_color(p.c("interactive-border-hover"))
    }
}

/// `Kbd`: `h-4 min-w-4 rounded border bg-surface-muted px-1 typography-micro
/// text-muted-foreground`.
fn kbd(text: &str, p: &Palette) -> gpui_kit::Div {
    div()
        .flex()
        .h(px(16.))
        .min_w(px(16.))
        .px_1()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(p.c("border"))
        .bg(p.c("surface-muted"))
        .typo(Typo::Micro)
        .text_color(p.c("muted-foreground"))
        .child(text.to_string())
}
