//! Blocking extension dialogs (`ctx.ui.select / confirm / input / editor /
//! form` and `pichamber.choose`): the state machine behind
//! `ExtensionPromptDock.tsx`, `extensionDialogRespond.ts`,
//! `extensionPromptKeys.ts` and `extensionDialogTitle.ts`.
//!
//! The queue itself is `Transcript::extensions().dialogs` (pc-sync): the
//! daemon's pending dialogs in arrival order, deduped by request id, removed
//! by `extension.dialog.dismiss` and replaced wholesale by a snapshot. The
//! dock shows the first one ([`pick_target`]) with a `1 of N` badge.
//!
//! [`DialogDock`] holds the one prompt on screen. It is pure: the view feeds
//! it the queue ([`DialogDock::sync`]), keys and field edits, and runs the
//! request that [`DialogPrompt::submit`] returns on a worker
//! ([`crate::ExtensionApi::respond_to_dialog`]), then reports back with
//! [`DialogDock::finish`].
//!
//! Timeout: the daemon owns it. `timeout_ms` only drives the countdown shown
//! in the header; at zero nothing is sent, and the daemon's
//! `extension.dialog.dismiss` (reason `timeout`) takes the dialog off the queue.

use std::collections::BTreeSet;

use pc_client::ClientError;
use pc_protocol::enums::{DialogMethod, FormFieldType};
use pc_protocol::extension::{Choice, DialogPayload, DialogResponseInput, FormField};

use crate::api::{MAX_CHOICE_NOTE_CHARS, RespondOutcome};
use crate::js::{js_number, js_trim, slice_utf16, strip_ansi};

/// Shown under the dialog when the answer could not be sent.
pub const RESPONSE_ERROR_TEXT: &str =
    "Could not send the response. Check your connection and try again.";

// ------------------------------------------------------------- answers

/// What a client sends for a blocking dialog (`DialogAnswer`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DialogAnswer {
    pub cancelled: Option<bool>,
    pub confirmed: Option<bool>,
    pub value: Option<String>,
    /// With a `choose` answer, when the dialog allows a note.
    pub note: Option<String>,
    pub values: Option<std::collections::BTreeMap<String, String>>,
}

impl DialogAnswer {
    /// Escape, the Esc button, Cancel: every answer field omitted but `cancelled`.
    pub fn cancel() -> Self {
        Self {
            cancelled: Some(true),
            ..Self::default()
        }
    }

    /// Yes.
    pub fn yes() -> Self {
        Self {
            confirmed: Some(true),
            ..Self::default()
        }
    }

    /// No: `{ confirmed: false, cancelled: true }`.
    pub fn no() -> Self {
        Self {
            confirmed: Some(false),
            cancelled: Some(true),
            ..Self::default()
        }
    }

    /// `select` option, `input` text or `editor` text.
    pub fn value(value: impl Into<String>) -> Self {
        Self {
            value: Some(value.into()),
            ..Self::default()
        }
    }

    /// `choiceAnswer`: the choice id, and the note when it has text
    /// (trimmed, at most 2,000 characters).
    pub fn choice(choice_id: &str, note: &str) -> Self {
        let trimmed = slice_utf16(js_trim(note), MAX_CHOICE_NOTE_CHARS);
        Self {
            value: Some(choice_id.to_owned()),
            note: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
            ..Self::default()
        }
    }

    /// A form submission.
    pub fn form(values: std::collections::BTreeMap<String, String>) -> Self {
        Self {
            values: Some(values),
            ..Self::default()
        }
    }

    /// The `POST /api/pi/extensions/respond` body. The session id and its
    /// folder always go with the answer (see [`crate::ExtensionApi::respond_to_dialog`]).
    pub fn into_request(
        self,
        request_id: &str,
        session_id: &str,
        directory: Option<&str>,
    ) -> DialogResponseInput {
        DialogResponseInput {
            request_id: request_id.to_owned(),
            session_id: Some(session_id.to_owned()),
            directory: directory.filter(|d| !d.is_empty()).map(str::to_owned),
            cancelled: self.cancelled,
            confirmed: self.confirmed,
            value: self.value,
            note: self.note,
            values: self.values,
        }
    }
}

/// `sessionDirectory`: the folder the session lives in, when this client
/// knows it: the catalog's, else the live session's; `global` is no folder.
pub fn answer_directory(catalog: Option<&str>, session: Option<&str>) -> Option<String> {
    catalog
        .or(session)
        .filter(|d| !d.is_empty() && *d != "global")
        .map(str::to_owned)
}

// --------------------------------------------------------------- title

/// `splitDialogTitle`: a multi-line title splits into a short label and the
/// text below it; a one-line title has no label and is the question itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogTitleParts {
    pub label: Option<String>,
    pub text: String,
}

fn is_blank(line: &str) -> bool {
    js_trim(&strip_ansi(line)).is_empty()
}

fn split_lines(text: &str) -> Vec<&str> {
    // /\r\n|\r|\n/
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

pub fn split_dialog_title(title: &str) -> DialogTitleParts {
    let lines = split_lines(title);
    let mut start = 0;
    let mut end = lines.len();
    while start < end && is_blank(lines[start]) {
        start += 1;
    }
    while end > start && is_blank(lines[end - 1]) {
        end -= 1;
    }
    if end - start <= 1 {
        return DialogTitleParts {
            label: None,
            text: js_trim(lines.get(start).copied().unwrap_or("")).to_owned(),
        };
    }
    let label = js_trim(lines[start]).to_owned();
    let mut text_start = start + 1;
    while text_start < end && is_blank(lines[text_start]) {
        text_start += 1;
    }
    DialogTitleParts {
        label: Some(label),
        text: lines[text_start..end].join("\n"),
    }
}

/// `firstPlainLine`: one line of plain text for a collapsed header.
pub fn first_plain_line(text: &str) -> String {
    let plain = strip_ansi(text);
    split_lines(&plain)
        .into_iter()
        .find(|line| !js_trim(line).is_empty())
        .map(|line| js_trim(line).to_owned())
        .unwrap_or_default()
}

/// The dialog's accessible name: `stripAnsi(label ?? text) || 'Extension'`.
pub fn dialog_name(parts: &DialogTitleParts) -> String {
    let name = strip_ansi(parts.label.as_deref().unwrap_or(&parts.text));
    if name.is_empty() {
        "Extension".to_owned()
    } else {
        name
    }
}

// ---------------------------------------------------------------- keys

/// What a key did for a select-style dialog (`resolveSelectKeyAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectKeyAction {
    Highlight(usize),
    Submit(usize),
}

/// `resolveSelectKeyAction`. `key` is the DOM key name (`ArrowDown`, `Enter`,
/// `" "`, `1`..`9`). Space submits the highlighted option like Enter.
pub fn resolve_select_key_action(
    key: &str,
    highlighted: usize,
    option_count: usize,
) -> Option<SelectKeyAction> {
    if option_count == 0 {
        return None;
    }
    match key {
        "ArrowDown" => Some(SelectKeyAction::Highlight((highlighted + 1) % option_count)),
        "ArrowUp" => Some(SelectKeyAction::Highlight(
            (highlighted + option_count - 1) % option_count,
        )),
        "Home" => Some(SelectKeyAction::Highlight(0)),
        "End" => Some(SelectKeyAction::Highlight(option_count - 1)),
        "Enter" | " " => Some(SelectKeyAction::Submit(highlighted)),
        _ => {
            let mut chars = key.chars();
            let digit = chars
                .next()
                .filter(|c| ('1'..='9').contains(c) && chars.next().is_none())?;
            let index = digit as usize - '1' as usize;
            (index < option_count).then_some(SelectKeyAction::Submit(index))
        }
    }
}

/// The quick-key badge of an option row: `1`..`9` for the first nine.
pub fn quick_key(index: usize) -> Option<u8> {
    (index < 9).then(|| index as u8 + 1)
}

/// Where keyboard focus is when a key arrives, for the choose/select rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyFocus {
    /// Typing in the `choose` note input: keys are text, not shortcuts.
    pub in_note_input: bool,
    /// Focus is on an option row.
    pub on_option: bool,
    /// Focus is on another control (the Esc button): Enter and Space keep
    /// their native action there.
    pub on_other_control: bool,
}

/// What [`DialogPrompt::on_key`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Not a shortcut here; let the key through.
    Ignored,
    /// The highlight moved to this index. With focus on an option, move
    /// focus to that row as well.
    Highlighted(usize),
    /// Answer with this (pass it to [`DialogPrompt::submit`]).
    Answer(DialogAnswer),
}

// ---------------------------------------------------------------- form

/// Initial value of one field: a checkbox `true`/`false`, else its `initial`,
/// else a select's first option, else empty.
pub fn form_initial_value(field: &FormField) -> String {
    if field.field_type == FormFieldType::Checkbox {
        return if field.initial.as_deref() == Some("true") {
            "true"
        } else {
            "false"
        }
        .to_owned();
    }
    if let Some(initial) = &field.initial {
        return initial.clone();
    }
    if field.field_type == FormFieldType::Select
        && let Some(first) = field.options.as_ref().and_then(|o| o.first())
    {
        return first.clone();
    }
    String::new()
}

/// A form field's problem, if any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormValidation {
    /// Required fields with an empty value.
    pub missing: Vec<String>,
    /// Number fields that are not numbers or fall outside `min`/`max`.
    pub invalid_numbers: Vec<String>,
}

impl FormValidation {
    pub fn is_valid(&self) -> bool {
        self.missing.is_empty() && self.invalid_numbers.is_empty()
    }

    /// The alert under the form once a submit was blocked.
    pub fn message(&self) -> Option<&'static str> {
        match (self.missing.is_empty(), self.invalid_numbers.is_empty()) {
            (true, true) => None,
            (false, false) => Some(
                "Fill in all required fields and enter valid numbers within the allowed range before submitting.",
            ),
            (true, false) => {
                Some("Enter valid numbers within the allowed range before submitting.")
            }
            (false, true) => Some("Fill in all required fields before submitting."),
        }
    }
}

fn number_is_invalid(field: &FormField, value: &str) -> bool {
    if field.field_type != FormFieldType::Number || value.is_empty() {
        return false;
    }
    let number = js_number(value);
    !number.is_finite()
        || field.min.is_some_and(|min| number < min)
        || field.max.is_some_and(|max| number > max)
}

/// The form's values and submit state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormState {
    values: std::collections::BTreeMap<String, String>,
    touched_submit: bool,
}

impl FormState {
    pub fn new(fields: &[FormField]) -> Self {
        Self {
            values: fields
                .iter()
                .map(|f| (f.id.clone(), form_initial_value(f)))
                .collect(),
            touched_submit: false,
        }
    }

    pub fn value(&self, field_id: &str) -> &str {
        self.values.get(field_id).map_or("", String::as_str)
    }

    pub fn set(&mut self, field_id: &str, value: impl Into<String>) {
        self.values.insert(field_id.to_owned(), value.into());
    }

    /// Whether a submit was tried: errors show only after that.
    pub fn touched_submit(&self) -> bool {
        self.touched_submit
    }

    pub fn validate(&self, fields: &[FormField]) -> FormValidation {
        FormValidation {
            missing: fields
                .iter()
                .filter(|f| f.required == Some(true) && self.value(&f.id).is_empty())
                .map(|f| f.id.clone())
                .collect(),
            invalid_numbers: fields
                .iter()
                .filter(|f| number_is_invalid(f, self.value(&f.id)))
                .map(|f| f.id.clone())
                .collect(),
        }
    }

    /// `blocked`: a submit was tried and the form is not valid; the alert shows.
    pub fn blocked(&self, fields: &[FormField]) -> Option<&'static str> {
        if self.touched_submit {
            self.validate(fields).message()
        } else {
            None
        }
    }

    /// `aria-invalid` of one field (after a blocked submit).
    pub fn field_invalid(&self, fields: &[FormField], field_id: &str) -> bool {
        self.touched_submit && {
            let v = self.validate(fields);
            v.missing
                .iter()
                .chain(&v.invalid_numbers)
                .any(|id| id == field_id)
        }
    }
}

// -------------------------------------------------------------- prompt

/// Which body a dialog draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogBody {
    Select,
    Choose,
    Confirm,
    Input,
    Editor,
    Form,
    /// A method this build does not know: header and Esc only.
    Unknown,
}

impl DialogBody {
    pub fn of(method: &DialogMethod) -> Self {
        match method {
            DialogMethod::Select => Self::Select,
            DialogMethod::Choose => Self::Choose,
            DialogMethod::Confirm => Self::Confirm,
            DialogMethod::Input => Self::Input,
            DialogMethod::Editor => Self::Editor,
            DialogMethod::Form => Self::Form,
            DialogMethod::Other(_) => Self::Unknown,
        }
    }
}

/// Identifies one in-flight answer, so a reply for a dialog that is no
/// longer on screen cannot touch the one that is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseTicket {
    pub session_id: String,
    pub request_id: String,
    generation: u64,
}

/// An answer ready to send.
#[derive(Debug, Clone, PartialEq)]
pub struct DialogSubmit {
    pub ticket: ResponseTicket,
    pub request: DialogResponseInput,
}

/// Why [`DialogPrompt::submit_form`] did not send.
#[derive(Debug, Clone, PartialEq)]
pub enum FormSubmit {
    /// Already sending.
    Busy,
    /// Invalid: the alert is now showing ([`FormState::blocked`]).
    Blocked,
    Send(Box<DialogSubmit>),
}

/// The state of the dialog on screen. Reset whenever the shown request
/// changes (another request, another session).
#[derive(Debug, Clone, PartialEq)]
pub struct DialogPrompt {
    session_id: String,
    request: DialogPayload,
    generation: u64,
    opened_at_ms: u64,
    responding: bool,
    response_error: bool,
    highlighted: usize,
    collapsed: bool,
    note: String,
    text: String,
    form: FormState,
}

impl DialogPrompt {
    fn open(session_id: &str, request: &DialogPayload, now_ms: u64, generation: u64) -> Self {
        let text = if request.method == DialogMethod::Editor {
            request.prefill.clone().unwrap_or_default()
        } else {
            String::new()
        };
        Self {
            session_id: session_id.to_owned(),
            request: request.clone(),
            generation,
            opened_at_ms: now_ms,
            responding: false,
            response_error: false,
            highlighted: 0,
            collapsed: false,
            note: String::new(),
            text,
            form: FormState::new(request.fields.as_deref().unwrap_or(&[])),
        }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn request(&self) -> &DialogPayload {
        &self.request
    }

    pub fn body(&self) -> DialogBody {
        DialogBody::of(&self.request.method)
    }

    pub fn title_parts(&self) -> DialogTitleParts {
        split_dialog_title(&self.request.title)
    }

    /// A request is in flight: draw the body at 60% opacity, non-interactive,
    /// `aria-busy`.
    pub fn responding(&self) -> bool {
        self.responding
    }

    /// Show [`RESPONSE_ERROR_TEXT`].
    pub fn response_error(&self) -> bool {
        self.response_error
    }

    pub fn highlighted(&self) -> usize {
        self.highlighted
    }

    pub fn set_highlighted(&mut self, index: usize) {
        self.highlighted = index.min(self.option_count().saturating_sub(1));
    }

    /// The question is folded to one line (header only). Escape still
    /// answers; other keys do nothing.
    pub fn collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn set_collapsed(&mut self, collapsed: bool) {
        self.collapsed = collapsed;
    }

    pub fn toggle_collapsed(&mut self) {
        self.collapsed = !self.collapsed;
    }

    pub fn note(&self) -> &str {
        &self.note
    }

    /// The `choose` note input. Capped at 2,000 characters like `maxLength`.
    pub fn set_note(&mut self, note: &str) {
        self.note = slice_utf16(note, MAX_CHOICE_NOTE_CHARS).to_owned();
    }

    /// The `input` or `editor` text.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_owned();
    }

    pub fn form(&self) -> &FormState {
        &self.form
    }

    pub fn form_mut(&mut self) -> &mut FormState {
        &mut self.form
    }

    pub fn fields(&self) -> &[FormField] {
        self.request.fields.as_deref().unwrap_or(&[])
    }

    pub fn options(&self) -> &[String] {
        self.request.options.as_deref().unwrap_or(&[])
    }

    pub fn choices(&self) -> &[Choice] {
        self.request.choices.as_deref().unwrap_or(&[])
    }

    fn option_count(&self) -> usize {
        match self.body() {
            DialogBody::Choose => self.choices().len(),
            DialogBody::Select => self.options().len(),
            _ => 0,
        }
    }

    /// Seconds left on the countdown, or `None` without a timeout. Drive a
    /// one-second repaint timer while it is `Some(n)` with `n > 0`.
    pub fn remaining_seconds(&self, now_ms: u64) -> Option<u64> {
        let timeout = self.request.timeout_ms.filter(|t| *t > 0.0)?;
        let elapsed = now_ms.saturating_sub(self.opened_at_ms) as f64;
        Some(((timeout - elapsed) / 1000.0).ceil().max(0.0) as u64)
    }

    /// Whether the Submit button of an `input` is enabled: a non-blank
    /// value. An `editor` may submit empty text. (Enter in an `input` field
    /// submits without this check, as in React.)
    pub fn text_submit_enabled(&self) -> bool {
        self.body() == DialogBody::Editor || !js_trim(&self.text).is_empty()
    }

    /// Start answering. `None` while an answer is already in flight (a
    /// double click sends once). Clears the previous error.
    pub fn submit(
        &mut self,
        answer: DialogAnswer,
        directory: Option<&str>,
    ) -> Option<DialogSubmit> {
        if self.responding {
            return None;
        }
        self.responding = true;
        self.response_error = false;
        Some(DialogSubmit {
            ticket: ResponseTicket {
                session_id: self.session_id.clone(),
                request_id: self.request.request_id.clone(),
                generation: self.generation,
            },
            request: answer.into_request(&self.request.request_id, &self.session_id, directory),
        })
    }

    /// Submit button or Enter (input), Ctrl/Cmd+Enter (editor): the text as typed.
    pub fn submit_text(&mut self, directory: Option<&str>) -> Option<DialogSubmit> {
        let answer = DialogAnswer::value(self.text.clone());
        self.submit(answer, directory)
    }

    /// The form's Submit: validates, and shows the alert when blocked.
    pub fn submit_form(&mut self, directory: Option<&str>) -> FormSubmit {
        if self.responding {
            return FormSubmit::Busy;
        }
        self.form.touched_submit = true;
        if !self.form.validate(self.fields()).is_valid() {
            return FormSubmit::Blocked;
        }
        let answer = DialogAnswer::form(self.form.values.clone());
        self.submit(answer, directory)
            .map_or(FormSubmit::Busy, |submit| {
                FormSubmit::Send(Box::new(submit))
            })
    }

    /// Pick a `select` option by click.
    pub fn submit_option(&mut self, index: usize, directory: Option<&str>) -> Option<DialogSubmit> {
        let option = self.options().get(index)?.clone();
        self.submit(DialogAnswer::value(option), directory)
    }

    /// Pick a `choose` choice by click: the id, and the note when allowed.
    pub fn submit_choice(&mut self, index: usize, directory: Option<&str>) -> Option<DialogSubmit> {
        let id = self.choices().get(index)?.id.clone();
        let note = if self.request.allow_note == Some(true) {
            self.note.clone()
        } else {
            String::new()
        };
        self.submit(DialogAnswer::choice(&id, &note), directory)
    }

    /// `handleKeyDown` of the dock.
    pub fn on_key(&mut self, key: &str, focus: KeyFocus) -> KeyOutcome {
        if key == "Escape" {
            return KeyOutcome::Answer(DialogAnswer::cancel());
        }
        // A collapsed dialog hides its question, so only Escape answers it.
        if self.collapsed {
            return KeyOutcome::Ignored;
        }
        match self.body() {
            DialogBody::Confirm => match key {
                "y" | "Y" => KeyOutcome::Answer(DialogAnswer::yes()),
                "n" | "N" => KeyOutcome::Answer(DialogAnswer::no()),
                _ => KeyOutcome::Ignored,
            },
            body @ (DialogBody::Select | DialogBody::Choose) => {
                let choose = body == DialogBody::Choose;
                // Keys typed into the note are text, not shortcuts.
                if choose && focus.in_note_input {
                    return KeyOutcome::Ignored;
                }
                let Some(action) =
                    resolve_select_key_action(key, self.highlighted, self.option_count())
                else {
                    return KeyOutcome::Ignored;
                };
                match action {
                    SelectKeyAction::Highlight(index) => {
                        self.highlighted = index;
                        KeyOutcome::Highlighted(index)
                    }
                    SelectKeyAction::Submit(index) => {
                        let activation = key == "Enter" || key == " ";
                        // Enter/Space on another control keep their native action.
                        if activation && !focus.on_option && focus.on_other_control {
                            return KeyOutcome::Ignored;
                        }
                        if choose {
                            let Some(choice) = self.choices().get(index) else {
                                return KeyOutcome::Ignored;
                            };
                            let note = if self.request.allow_note == Some(true) {
                                self.note.as_str()
                            } else {
                                ""
                            };
                            KeyOutcome::Answer(DialogAnswer::choice(&choice.id, note))
                        } else {
                            match self.options().get(index) {
                                Some(option) => {
                                    KeyOutcome::Answer(DialogAnswer::value(option.clone()))
                                }
                                None => KeyOutcome::Ignored,
                            }
                        }
                    }
                }
            }
            _ => KeyOutcome::Ignored,
        }
    }
}

// ---------------------------------------------------------------- dock

/// A request to take off the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dismissal {
    pub session_id: String,
    pub request_id: String,
}

/// What [`DialogDock::finish`] asks the view to do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FinishOutcome {
    /// The answer is done (sent, or already answered elsewhere): the dialog
    /// is hidden from [`DialogDock::sync`] from now on.
    pub dismissed: Option<Dismissal>,
    /// Return keyboard focus to the composer.
    pub focus_composer: bool,
    /// The answer failed and its dialog is still showing: draw
    /// [`RESPONSE_ERROR_TEXT`] ([`DialogPrompt::response_error`]).
    pub failed: bool,
}

/// One session's pending dialogs, picked by [`pick_target`].
#[derive(Debug, Clone, Copy)]
pub struct DialogTarget<'a> {
    pub session_id: &'a str,
    pub dialogs: &'a [DialogPayload],
}

/// The dock's target: the preferred session's first dialog; failing that,
/// when no session was named explicitly (`explicit == false`), the first
/// session in `sessions` order with any.
pub fn pick_target<'a>(
    sessions: &[(&'a str, &'a [DialogPayload])],
    preferred: Option<&str>,
    explicit: bool,
) -> Option<DialogTarget<'a>> {
    if let Some(preferred) = preferred
        && let Some((id, dialogs)) = sessions.iter().find(|(id, _)| *id == preferred)
        && !dialogs.is_empty()
    {
        return Some(DialogTarget {
            session_id: id,
            dialogs,
        });
    }
    if explicit {
        return None;
    }
    sessions
        .iter()
        .find(|(_, dialogs)| !dialogs.is_empty())
        .map(|(id, dialogs)| DialogTarget {
            session_id: id,
            dialogs,
        })
}

/// The dock: the one dialog on screen plus the answers this client already
/// gave. React removes a dialog from its store after a successful answer
/// without waiting for the daemon's dismiss event; the store here belongs to
/// pc-sync, so the dock hides it locally instead and forgets the entry once
/// the queue no longer carries it.
#[derive(Debug, Clone, Default)]
pub struct DialogDock {
    prompt: Option<DialogPrompt>,
    answered: BTreeSet<(String, String)>,
    generation: u64,
    queue_len: usize,
}

impl DialogDock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prompt(&self) -> Option<&DialogPrompt> {
        self.prompt.as_ref()
    }

    pub fn prompt_mut(&mut self) -> Option<&mut DialogPrompt> {
        self.prompt.as_mut()
    }

    /// Dialogs waiting, this one included (`1 of N` shows when above one).
    pub fn queue_len(&self) -> usize {
        self.queue_len
    }

    /// Feed the current queue (`None`: no session has a dialog). Call after
    /// every store change that can touch dialogs, or the selected session.
    ///
    /// The prompt state resets exactly when the shown request changes: a
    /// different request id or session. A queue-length change for the same
    /// request keeps what was typed and any in-flight answer. Returns whether
    /// anything the view draws changed.
    pub fn sync(&mut self, target: Option<DialogTarget<'_>>, now_ms: u64) -> bool {
        // Forget answers whose dialog the queue no longer carries.
        if let Some(target) = target {
            self.answered.retain(|(session, request)| {
                *session != target.session_id
                    || target.dialogs.iter().any(|d| d.request_id == *request)
            });
        } else {
            self.answered.clear();
        }
        let shown = target.and_then(|t| {
            let pending: Vec<&DialogPayload> = t
                .dialogs
                .iter()
                .filter(|d| {
                    !self
                        .answered
                        .contains(&(t.session_id.to_owned(), d.request_id.clone()))
                })
                .collect();
            pending
                .first()
                .map(|first| (t.session_id, (*first).clone(), pending.len()))
        });
        match shown {
            None => {
                let changed = self.prompt.take().is_some() || self.queue_len != 0;
                self.queue_len = 0;
                changed
            }
            Some((session_id, request, len)) => {
                let same = self.prompt.as_ref().is_some_and(|p| {
                    p.session_id == session_id && p.request.request_id == request.request_id
                });
                let len_changed = self.queue_len != len;
                self.queue_len = len;
                if same {
                    return len_changed;
                }
                self.generation += 1;
                self.prompt = Some(DialogPrompt::open(
                    session_id,
                    &request,
                    now_ms,
                    self.generation,
                ));
                true
            }
        }
    }

    /// An answer came back (`respondToExtensionDialog`).
    ///
    /// - Sent, or [`RespondOutcome::NotPending`]: done. The dialog is hidden
    ///   and focus returns to the composer, even when another dialog is
    ///   showing by now.
    /// - Failed: only the dialog the ticket belongs to shows the error and
    ///   becomes answerable again; the dialog stays in place.
    pub fn finish(
        &mut self,
        ticket: &ResponseTicket,
        result: &Result<RespondOutcome, ClientError>,
    ) -> FinishOutcome {
        let current = self.prompt.as_mut().filter(|p| {
            p.generation == ticket.generation && p.request.request_id == ticket.request_id
        });
        match result {
            Ok(_) => {
                if let Some(prompt) = current {
                    prompt.responding = false;
                }
                self.answered
                    .insert((ticket.session_id.clone(), ticket.request_id.clone()));
                FinishOutcome {
                    dismissed: Some(Dismissal {
                        session_id: ticket.session_id.clone(),
                        request_id: ticket.request_id.clone(),
                    }),
                    focus_composer: true,
                    failed: false,
                }
            }
            Err(_) => {
                let failed = current.is_some();
                if let Some(prompt) = current {
                    prompt.responding = false;
                    prompt.response_error = true;
                }
                FinishOutcome {
                    failed,
                    ..FinishOutcome::default()
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "dialog_tests.rs"]
mod tests;
