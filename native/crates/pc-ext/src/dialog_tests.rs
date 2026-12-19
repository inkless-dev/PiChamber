//! Ported from `extensionDialogTitle.test.ts`, `extensionDialogRespond.test.ts`
//! and the logic parts of `ExtensionPromptDock.test.tsx`, plus the dock state
//! machine (answers, replacement, errors) that React keeps in component state.

use pc_protocol::extension::DialogPayload;
use serde_json::{Value, json};

use super::*;

fn dialog(value: Value) -> DialogPayload {
    serde_json::from_value(value).unwrap()
}

fn select(id: &str) -> DialogPayload {
    dialog(
        json!({ "requestId": id, "method": "select", "title": "Pick", "options": ["Fast", "Balanced", "Deep"] }),
    )
}

fn target<'a>(session: &'a str, dialogs: &'a [DialogPayload]) -> Option<DialogTarget<'a>> {
    Some(DialogTarget {
        session_id: session,
        dialogs,
    })
}

fn sent(dock: &mut DialogDock, answer: DialogAnswer) -> DialogSubmit {
    dock.prompt_mut().unwrap().submit(answer, None).unwrap()
}

fn server_error() -> ClientError {
    ClientError::Timeout
}

// ---- titles

#[test]
fn a_one_line_title_is_the_question_with_no_label() {
    assert_eq!(
        split_dialog_title("Choose a mode"),
        DialogTitleParts {
            label: None,
            text: "Choose a mode".into()
        }
    );
}

#[test]
fn a_multi_line_title_splits_into_its_first_line_and_the_rest() {
    let title = "Permission Required\nagent   : build\ncommand : git log --oneline";
    assert_eq!(
        split_dialog_title(title),
        DialogTitleParts {
            label: Some("Permission Required".into()),
            text: "agent   : build\ncommand : git log --oneline".into(),
        }
    );
}

#[test]
fn blank_edge_lines_are_dropped_and_inner_spacing_kept() {
    let title =
        "\n\u{1b}[1mPermission Required\u{1b}[0m\r\n\r\n  rm -rf build\n\n  and more\n\u{1b}[0m\n";
    assert_eq!(
        split_dialog_title(title),
        DialogTitleParts {
            label: Some("\u{1b}[1mPermission Required\u{1b}[0m".into()),
            text: "  rm -rf build\n\n  and more".into(),
        }
    );
}

#[test]
fn an_empty_title_gives_empty_text() {
    let empty = DialogTitleParts {
        label: None,
        text: String::new(),
    };
    assert_eq!(split_dialog_title(""), empty);
    assert_eq!(split_dialog_title("\n  \n"), empty);
}

#[test]
fn first_plain_line_returns_the_first_non_blank_line_without_ansi() {
    assert_eq!(
        first_plain_line("\n\u{1b}[33m  git log\u{1b}[0m\nsecond"),
        "git log"
    );
    assert_eq!(first_plain_line(""), "");
}

#[test]
fn the_dialog_name_is_the_stripped_label_or_text() {
    let name = |title: &str| dialog_name(&split_dialog_title(title));
    assert_eq!(
        name("\u{1b}[38;2;255;100;100mChoose Mode\u{1b}[0m"),
        "Choose Mode"
    );
    assert_eq!(
        name("Permission Required\nCurrent agent requested bash"),
        "Permission Required"
    );
    assert_eq!(name("Which header?"), "Which header?");
    assert_eq!(name(""), "Extension");
}

// ---- select keys

#[test]
fn navigation_keys_move_the_highlight_and_wrap() {
    use SelectKeyAction::Highlight;
    assert_eq!(
        resolve_select_key_action("ArrowDown", 0, 3),
        Some(Highlight(1))
    );
    assert_eq!(
        resolve_select_key_action("ArrowDown", 2, 3),
        Some(Highlight(0))
    );
    assert_eq!(
        resolve_select_key_action("ArrowUp", 0, 3),
        Some(Highlight(2))
    );
    assert_eq!(resolve_select_key_action("Home", 2, 3), Some(Highlight(0)));
    assert_eq!(resolve_select_key_action("End", 0, 3), Some(Highlight(2)));
}

#[test]
fn space_submits_the_highlighted_option_same_as_enter() {
    use SelectKeyAction::Submit;
    assert_eq!(resolve_select_key_action("Enter", 1, 3), Some(Submit(1)));
    assert_eq!(resolve_select_key_action(" ", 1, 3), Some(Submit(1)));
}

#[test]
fn quick_keys_submit_only_options_that_exist() {
    assert_eq!(
        resolve_select_key_action("2", 0, 3),
        Some(SelectKeyAction::Submit(1))
    );
    assert_eq!(resolve_select_key_action("4", 0, 3), None);
    assert_eq!(resolve_select_key_action("0", 0, 3), None);
    assert_eq!(resolve_select_key_action("12", 0, 20), None);
    assert_eq!(
        (quick_key(0), quick_key(8), quick_key(9)),
        (Some(1), Some(9), None)
    );
}

#[test]
fn unrelated_keys_and_empty_option_lists_are_ignored() {
    assert_eq!(resolve_select_key_action("a", 0, 3), None);
    assert_eq!(resolve_select_key_action("F1", 0, 3), None);
    assert_eq!(resolve_select_key_action("Enter", 0, 0), None);
}

// ---- answers and the request body

#[test]
fn choice_answers_carry_a_trimmed_capped_note_only_when_it_has_text() {
    assert_eq!(
        DialogAnswer::choice("b", " looks best "),
        DialogAnswer {
            value: Some("b".into()),
            note: Some("looks best".into()),
            ..DialogAnswer::default()
        }
    );
    assert_eq!(DialogAnswer::choice("b", "   "), DialogAnswer::value("b"));
    assert_eq!(
        DialogAnswer::choice("b", &"n".repeat(3_000))
            .note
            .unwrap()
            .len(),
        2_000
    );
}

#[test]
fn the_request_carries_the_session_and_its_folder_so_the_server_routes_it() {
    let request = DialogAnswer::choice("b", " looks best ").into_request(
        "r-1",
        "s-answer",
        Some("/repo/sandboxed"),
    );
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({ "requestId": "r-1", "sessionId": "s-answer", "directory": "/repo/sandboxed", "value": "b", "note": "looks best" })
    );
    // A session whose folder is unknown sends the session alone.
    let request = DialogAnswer::cancel().into_request("r-2", "s-unknown", None);
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({ "requestId": "r-2", "sessionId": "s-unknown", "cancelled": true })
    );
}

#[test]
fn confirm_answers_match_the_dock() {
    assert_eq!(
        serde_json::to_value(DialogAnswer::yes().into_request("r", "s", None)).unwrap()["confirmed"],
        json!(true)
    );
    let no = serde_json::to_value(DialogAnswer::no().into_request("r", "s", None)).unwrap();
    assert_eq!(
        (no["confirmed"].clone(), no["cancelled"].clone()),
        (json!(false), json!(true))
    );
}

#[test]
fn the_answer_folder_is_the_catalogs_then_the_sessions_and_never_global() {
    assert_eq!(
        answer_directory(Some("/a"), Some("/b")).as_deref(),
        Some("/a")
    );
    assert_eq!(answer_directory(None, Some("/b")).as_deref(), Some("/b"));
    assert_eq!(answer_directory(Some("global"), Some("/b")), None);
    assert_eq!(answer_directory(None, Some("global")), None);
    assert_eq!(answer_directory(Some(""), Some("/b")), None);
    assert_eq!(answer_directory(None, None), None);
}

// ---- target picking

#[test]
fn the_dock_shows_the_preferred_sessions_first_dialog() {
    let a = [select("a1"), select("a2")];
    let b = [select("b1")];
    let sessions = [("sess-a", &a[..]), ("sess-b", &b[..])];
    let picked = pick_target(&sessions, Some("sess-b"), false).unwrap();
    assert_eq!((picked.session_id, picked.dialogs.len()), ("sess-b", 1));
    // Nothing for the preferred session: an implicit dock falls back to any session.
    let empty: [DialogPayload; 0] = [];
    let sessions = [("sess-a", &a[..]), ("sess-c", &empty[..])];
    assert_eq!(
        pick_target(&sessions, Some("sess-c"), false)
            .unwrap()
            .session_id,
        "sess-a"
    );
    // An explicit session never shows another's dialog.
    assert!(pick_target(&sessions, Some("sess-c"), true).is_none());
    assert!(pick_target(&[], None, false).is_none());
}

// ---- the prompt

#[test]
fn a_select_dialog_answers_by_click_and_by_key() {
    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    assert!(dock.sync(target("s1", &queue), 0));
    let prompt = dock.prompt_mut().unwrap();
    assert_eq!(
        (prompt.body(), prompt.options().len()),
        (DialogBody::Select, 3)
    );
    assert_eq!(
        prompt.on_key("ArrowDown", KeyFocus::default()),
        KeyOutcome::Highlighted(1)
    );
    assert_eq!(prompt.highlighted(), 1);
    assert_eq!(
        prompt.on_key("Enter", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::value("Balanced"))
    );
    assert_eq!(
        prompt.on_key("3", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::value("Deep"))
    );
    assert_eq!(prompt.on_key("a", KeyFocus::default()), KeyOutcome::Ignored);
    let submit = prompt.submit_option(2, Some("/repo")).unwrap();
    assert_eq!(submit.request.value.as_deref(), Some("Deep"));
    assert_eq!(submit.request.directory.as_deref(), Some("/repo"));
}

#[test]
fn enter_on_another_control_keeps_its_native_action() {
    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    let on_esc_button = KeyFocus {
        on_other_control: true,
        ..KeyFocus::default()
    };
    assert_eq!(prompt.on_key("Enter", on_esc_button), KeyOutcome::Ignored);
    assert_eq!(prompt.on_key(" ", on_esc_button), KeyOutcome::Ignored);
    // A quick key still answers from there; so does Enter on an option row.
    assert!(matches!(
        prompt.on_key("1", on_esc_button),
        KeyOutcome::Answer(_)
    ));
    let on_option = KeyFocus {
        on_option: true,
        on_other_control: true,
        ..KeyFocus::default()
    };
    assert!(matches!(
        prompt.on_key("Enter", on_option),
        KeyOutcome::Answer(_)
    ));
}

#[test]
fn escape_always_cancels_but_a_collapsed_dialog_ignores_everything_else() {
    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    prompt.set_collapsed(true);
    assert_eq!(prompt.on_key("1", KeyFocus::default()), KeyOutcome::Ignored);
    assert_eq!(
        prompt.on_key("ArrowDown", KeyFocus::default()),
        KeyOutcome::Ignored
    );
    assert_eq!(
        prompt.on_key("Escape", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::cancel())
    );
    prompt.toggle_collapsed();
    assert!(!prompt.collapsed());
}

#[test]
fn a_confirm_dialog_answers_y_and_n() {
    let queue = [dialog(
        json!({ "requestId": "c1", "method": "confirm", "title": "Delete Resource?", "message": "Sure?" }),
    )];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    assert_eq!(
        prompt.on_key("y", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::yes())
    );
    assert_eq!(
        prompt.on_key("Y", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::yes())
    );
    assert_eq!(
        prompt.on_key("n", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::no())
    );
    assert_eq!(prompt.on_key("1", KeyFocus::default()), KeyOutcome::Ignored);
}

fn choose_dialog(allow_note: bool) -> DialogPayload {
    dialog(json!({
        "requestId": "ch1", "method": "choose", "title": "Which header?", "allowNote": allow_note,
        "choices": [{ "id": "a", "label": "A: Compact" }, { "id": "b", "label": "B: Tall", "description": "More room" }],
    }))
}

#[test]
fn a_choose_dialog_sends_the_choice_id_and_the_note_when_allowed() {
    let queue = [choose_dialog(true)];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    prompt.set_note("  go with tall ");
    assert_eq!(
        prompt.on_key("2", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::choice("b", "go with tall"))
    );
    // Keys typed into the note are text, not shortcuts.
    let typing = KeyFocus {
        in_note_input: true,
        ..KeyFocus::default()
    };
    assert_eq!(prompt.on_key("2", typing), KeyOutcome::Ignored);
    assert_eq!(
        prompt.on_key("Escape", typing),
        KeyOutcome::Answer(DialogAnswer::cancel())
    );
    let submit = prompt.submit_choice(0, None).unwrap();
    assert_eq!(
        (
            submit.request.value.as_deref(),
            submit.request.note.as_deref()
        ),
        (Some("a"), Some("go with tall"))
    );
}

#[test]
fn a_choose_dialog_without_allow_note_never_sends_a_note() {
    let queue = [choose_dialog(false)];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    prompt.set_note("ignored");
    let submit = prompt.submit_choice(1, None).unwrap();
    assert_eq!(
        (submit.request.value.as_deref(), submit.request.note),
        (Some("b"), None)
    );
}

#[test]
fn the_note_is_capped_at_2000_characters() {
    let queue = [choose_dialog(true)];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    prompt.set_note(&"n".repeat(3_000));
    assert_eq!(prompt.note().len(), 2_000);
}

// ---- input and editor

#[test]
fn an_input_dialog_needs_text_for_its_button_but_enter_sends_what_is_typed() {
    let queue = [dialog(
        json!({ "requestId": "i1", "method": "input", "title": "Name the branch" }),
    )];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    assert!(!prompt.text_submit_enabled());
    prompt.set_text("   ");
    assert!(!prompt.text_submit_enabled());
    prompt.set_text("feature/x");
    assert!(prompt.text_submit_enabled());
    let submit = prompt.submit_text(None).unwrap();
    assert_eq!(submit.request.value.as_deref(), Some("feature/x"));
}

#[test]
fn an_editor_starts_from_its_prefill_and_may_submit_empty() {
    let queue = [dialog(
        json!({ "requestId": "e1", "method": "editor", "title": "Edit", "prefill": "draft" }),
    )];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    assert_eq!(prompt.text(), "draft");
    prompt.set_text("");
    assert!(prompt.text_submit_enabled());
    assert_eq!(
        prompt.submit_text(None).unwrap().request.value.as_deref(),
        Some("")
    );
}

// ---- forms

fn form_dialog() -> DialogPayload {
    dialog(json!({
        "requestId": "f1", "method": "form", "title": "Configure Parameters",
        "fields": [
            { "id": "name", "label": "Name", "type": "text", "required": true },
            { "id": "concurrency", "label": "Concurrency Limit", "type": "number", "required": true, "min": 1, "max": 10, "initial": "4" },
            { "id": "mode", "label": "Mode", "type": "select", "options": ["fast", "deep"] },
            { "id": "notes", "label": "Notes", "type": "textarea" },
            { "id": "dry", "label": "Dry run", "type": "checkbox" },
            { "id": "yes", "label": "Yes", "type": "checkbox", "initial": "true" },
            { "id": "pick", "label": "Pick", "type": "select", "options": ["a", "b"], "initial": "b" },
        ],
    }))
}

#[test]
fn form_fields_start_from_their_defaults() {
    let queue = [form_dialog()];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let form = dock.prompt().unwrap().form();
    assert_eq!(form.value("name"), "");
    assert_eq!(form.value("concurrency"), "4");
    assert_eq!(form.value("mode"), "fast");
    assert_eq!(form.value("notes"), "");
    assert_eq!(form.value("dry"), "false");
    assert_eq!(form.value("yes"), "true");
    assert_eq!(form.value("pick"), "b");
}

#[test]
fn a_blocked_submit_names_what_is_wrong_and_sends_nothing() {
    let queue = [form_dialog()];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    // No error shows before the first submit.
    assert_eq!(prompt.form().blocked(prompt.fields()), None);
    assert_eq!(prompt.submit_form(None), FormSubmit::Blocked);
    assert_eq!(
        prompt.form().blocked(prompt.fields()),
        Some("Fill in all required fields before submitting.")
    );
    assert!(prompt.form().field_invalid(prompt.fields(), "name"));
    assert!(!prompt.form().field_invalid(prompt.fields(), "concurrency"));
    assert!(!prompt.responding());

    prompt.form_mut().set("name", "x");
    prompt.form_mut().set("concurrency", "11");
    assert_eq!(prompt.submit_form(None), FormSubmit::Blocked);
    assert_eq!(
        prompt.form().blocked(prompt.fields()),
        Some("Enter valid numbers within the allowed range before submitting.")
    );
    assert!(prompt.form().field_invalid(prompt.fields(), "concurrency"));

    prompt.form_mut().set("name", "");
    assert_eq!(
        prompt.form().blocked(prompt.fields()),
        Some(
            "Fill in all required fields and enter valid numbers within the allowed range before submitting."
        )
    );
}

#[test]
fn number_fields_reject_non_numbers_and_out_of_range_but_accept_blank_optional() {
    let fields: Vec<FormField> = serde_json::from_value(json!([
        { "id": "n", "label": "N", "type": "number", "min": 1, "max": 10 },
    ]))
    .unwrap();
    let mut form = FormState::new(&fields);
    assert!(form.validate(&fields).is_valid());
    for (value, valid) in [
        ("5", true),
        ("1", true),
        ("10", true),
        ("0", false),
        ("10.5", false),
        ("abc", false),
        ("1e1", true),
        ("Infinity", false),
        (" 3 ", true),
    ] {
        form.set("n", value);
        assert_eq!(form.validate(&fields).is_valid(), valid, "{value:?}");
    }
}

#[test]
fn a_valid_form_sends_every_value() {
    let queue = [form_dialog()];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    prompt.form_mut().set("name", "run-1");
    prompt.form_mut().set("dry", "true");
    let FormSubmit::Send(submit) = prompt.submit_form(Some("/repo")) else {
        panic!("expected a send")
    };
    let values = submit.request.values.unwrap();
    assert_eq!(values.len(), 7);
    assert_eq!(values["name"], "run-1");
    assert_eq!(values["concurrency"], "4");
    assert_eq!(values["dry"], "true");
    assert_eq!(values["mode"], "fast");
    // A second submit while it is in flight does nothing.
    assert_eq!(prompt.submit_form(None), FormSubmit::Busy);
}

// ---- countdown

#[test]
fn the_countdown_runs_down_from_the_timeout_and_never_sends_anything() {
    let queue = [dialog(
        json!({ "requestId": "t1", "method": "confirm", "title": "Go?", "timeoutMs": 30_000 }),
    )];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 1_000);
    let prompt = dock.prompt().unwrap();
    assert_eq!(prompt.remaining_seconds(1_000), Some(30));
    assert_eq!(prompt.remaining_seconds(1_001), Some(30));
    assert_eq!(prompt.remaining_seconds(2_000), Some(29));
    assert_eq!(prompt.remaining_seconds(30_999), Some(1));
    assert_eq!(prompt.remaining_seconds(31_000), Some(0));
    assert_eq!(prompt.remaining_seconds(99_000), Some(0));
    assert!(!prompt.responding());

    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    assert_eq!(dock.prompt().unwrap().remaining_seconds(5), None);
    let zero = [dialog(
        json!({ "requestId": "t2", "method": "confirm", "title": "Go?", "timeoutMs": 0 }),
    )];
    dock.sync(target("s1", &zero), 0);
    assert_eq!(dock.prompt().unwrap().remaining_seconds(5), None);
}

// ---- the dock

#[test]
fn the_same_request_keeps_its_state_when_the_queue_grows() {
    let mut queue = vec![select("r1")];
    let mut dock = DialogDock::new();
    assert!(dock.sync(target("s1", &queue), 0));
    dock.prompt_mut().unwrap().set_highlighted(2);
    dock.prompt_mut().unwrap().set_collapsed(true);
    queue.push(select("r2"));
    // The queue length changed: redraw the `1 of 2` badge, keep everything else.
    assert!(dock.sync(target("s1", &queue), 5));
    assert_eq!(dock.queue_len(), 2);
    assert_eq!(dock.prompt().unwrap().highlighted(), 2);
    assert!(dock.prompt().unwrap().collapsed());
    assert!(!dock.sync(target("s1", &queue), 6));
}

#[test]
fn a_new_request_or_session_resets_the_prompt() {
    let first = [select("r1")];
    let second = [select("r2")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &first), 0);
    dock.prompt_mut().unwrap().set_highlighted(2);
    dock.prompt_mut().unwrap().set_collapsed(true);
    dock.prompt_mut().unwrap().set_note("x");
    assert!(dock.sync(target("s1", &second), 0));
    let prompt = dock.prompt().unwrap();
    assert_eq!(
        (
            prompt.highlighted(),
            prompt.collapsed(),
            prompt.note(),
            prompt.responding()
        ),
        (0, false, "", false)
    );
    // The same request id in another session is another dialog.
    dock.prompt_mut().unwrap().set_highlighted(1);
    assert!(dock.sync(target("s2", &second), 0));
    assert_eq!(dock.prompt().unwrap().highlighted(), 0);
    assert_eq!(dock.prompt().unwrap().session_id(), "s2");
}

#[test]
fn the_dock_empties_when_the_queue_does() {
    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    assert!(dock.sync(None, 0));
    assert!(dock.prompt().is_none());
    assert_eq!(dock.queue_len(), 0);
    assert!(!dock.sync(None, 0));
}

#[test]
fn a_dismissed_dialog_gives_way_to_the_next_in_the_queue() {
    let both = [select("r1"), select("r2")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &both), 0);
    // The daemon dismissed r1 (timeout, aborted, answered elsewhere): r2 shows, fresh.
    dock.prompt_mut().unwrap().set_highlighted(1);
    let rest = [select("r2")];
    assert!(dock.sync(target("s1", &rest), 0));
    assert_eq!(dock.prompt().unwrap().request().request_id, "r2");
    assert_eq!(dock.prompt().unwrap().highlighted(), 0);
}

#[test]
fn a_sent_answer_hides_the_dialog_until_the_daemons_dismiss_arrives() {
    let both = [select("r1"), select("r2")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &both), 0);
    let submit = sent(&mut dock, DialogAnswer::value("Fast"));
    assert!(dock.prompt().unwrap().responding());
    // A second answer while sending does nothing.
    assert!(
        dock.prompt_mut()
            .unwrap()
            .submit(DialogAnswer::cancel(), None)
            .is_none()
    );

    let outcome = dock.finish(&submit.ticket, &Ok(RespondOutcome::Answered));
    assert_eq!(
        outcome,
        FinishOutcome {
            dismissed: Some(Dismissal {
                session_id: "s1".into(),
                request_id: "r1".into()
            }),
            focus_composer: true,
            failed: false,
        }
    );
    // The store still lists r1 (the dismiss event has not arrived): hidden, r2 shows.
    assert!(dock.sync(target("s1", &both), 1));
    assert_eq!(dock.prompt().unwrap().request().request_id, "r2");
    assert_eq!(dock.queue_len(), 1);
    // Once the queue drops r1, the memory of it goes too.
    let rest = [select("r2")];
    dock.sync(target("s1", &rest), 2);
    assert!(dock.answered.is_empty());
}

#[test]
fn an_answer_to_a_dialog_nobody_has_pending_counts_as_done() {
    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let submit = sent(&mut dock, DialogAnswer::cancel());
    let outcome = dock.finish(&submit.ticket, &Ok(RespondOutcome::NotPending));
    assert!(outcome.dismissed.is_some() && !outcome.failed);
    assert!(dock.sync(target("s1", &queue), 1));
    assert!(dock.prompt().is_none());
}

#[test]
fn a_failed_answer_leaves_the_dialog_with_an_error_and_lets_it_retry() {
    let queue = [select("r1")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let submit = sent(&mut dock, DialogAnswer::value("Fast"));
    let outcome = dock.finish(&submit.ticket, &Err(server_error()));
    assert_eq!(
        outcome,
        FinishOutcome {
            dismissed: None,
            focus_composer: false,
            failed: true
        }
    );
    let prompt = dock.prompt_mut().unwrap();
    assert!(prompt.response_error() && !prompt.responding());
    assert_eq!(
        RESPONSE_ERROR_TEXT,
        "Could not send the response. Check your connection and try again."
    );
    // Retrying clears the error while it is in flight.
    assert!(prompt.submit(DialogAnswer::value("Fast"), None).is_some());
    assert!(!prompt.response_error() && prompt.responding());
    // The dialog is still listed, not hidden.
    assert!(!dock.sync(target("s1", &queue), 1));
    assert_eq!(dock.prompt().unwrap().request().request_id, "r1");
}

#[test]
fn a_reply_for_a_dialog_that_was_replaced_does_not_touch_the_new_one() {
    let first = [select("r1")];
    let second = [select("r2")];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &first), 0);
    let stale = sent(&mut dock, DialogAnswer::value("Fast"));
    // The session changed (or the daemon dismissed r1) while the answer was in flight.
    dock.sync(target("s1", &second), 0);
    let fresh = sent(&mut dock, DialogAnswer::value("Deep"));
    // The stale answer fails: no error on the dialog now showing, and it keeps sending.
    let outcome = dock.finish(&stale.ticket, &Err(server_error()));
    assert!(!outcome.failed);
    let prompt = dock.prompt().unwrap();
    assert!(prompt.responding() && !prompt.response_error());
    // The stale answer succeeding only hides its own dialog.
    let outcome = dock.finish(&stale.ticket, &Ok(RespondOutcome::Answered));
    assert_eq!(outcome.dismissed.unwrap().request_id, "r1");
    assert!(dock.prompt().unwrap().responding());
    dock.finish(&fresh.ticket, &Ok(RespondOutcome::Answered));
    assert!(!dock.prompt().unwrap().responding());
}

#[test]
fn an_unknown_method_draws_a_header_and_esc_only() {
    let queue = [dialog(
        json!({ "requestId": "u1", "method": "telepathy", "title": "Hm" }),
    )];
    let mut dock = DialogDock::new();
    dock.sync(target("s1", &queue), 0);
    let prompt = dock.prompt_mut().unwrap();
    assert_eq!(prompt.body(), DialogBody::Unknown);
    assert_eq!(prompt.on_key("y", KeyFocus::default()), KeyOutcome::Ignored);
    assert_eq!(
        prompt.on_key("Escape", KeyFocus::default()),
        KeyOutcome::Answer(DialogAnswer::cancel())
    );
}
