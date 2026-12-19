//! Block actions: the buttons of `actions` blocks and cards
//! (`parseActions` in `extension-ui.ts`) and what pressing one does
//! (`ExtensionActionButton.tsx`).
//!
//! Two kinds exist. A command action runs one of the extension's registered
//! slash commands (`POST /api/pi/extensions/command`, see [`crate::api`]),
//! optionally after a confirmation and/or a one-line argument prompt. An open
//! action opens one of the session's panels, at a row when `item` is set.
//!
//! The state machines here are pure: the view feeds clicks in, performs the
//! returned effect on a worker, and reports the result back.

use serde_json::Value;

use crate::blocks::{is_item_id, is_panel_id};
use crate::command::{normalize_command_args, parse_command_name};
use crate::js::{as_record, as_string, truncate};

/// Most actions one row keeps.
pub const MAX_ACTIONS: usize = 8;
/// Longest button label.
pub const MAX_ACTION_LABEL: usize = 128;
/// Longest icon name kept.
pub const MAX_ACTION_ICON: usize = 64;
/// Longest confirmation text.
pub const MAX_CONFIRM: usize = 500;
/// Longest prompt label or placeholder.
pub const MAX_PROMPT_TEXT: usize = 256;

/// `variant`: only `outline` and `ghost` are read; a button without one
/// draws as [`ActionVariant::Outline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActionVariant {
    #[default]
    Outline,
    Ghost,
}

/// `promptForArgs`: collect an argument string through a blocking input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptForArgs {
    pub label: Option<String>,
    pub placeholder: Option<String>,
}

/// A button that runs one of the extension's registered commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandAction {
    /// Registered command name without the leading `/`.
    pub command: String,
    /// Argument string appended after the command (already normalized).
    pub args: Option<String>,
    /// Ask for explicit confirmation before invoking.
    pub confirm: Option<String>,
    pub prompt_for_args: Option<PromptForArgs>,
}

/// A button that opens one of the session's panels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTarget {
    pub panel: String,
    pub item: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    Command(CommandAction),
    Open(OpenTarget),
}

/// `ExtensionUiAction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    /// `None` draws as outline.
    pub variant: Option<ActionVariant>,
    /// Icon name (may be unknown: see [`crate::known_icon`]).
    pub icon: Option<String>,
    /// Drawn disabled; clicks are ignored.
    pub disabled: bool,
    /// Show a spinner. Read for command actions only.
    pub loading: bool,
    pub kind: ActionKind,
}

impl Action {
    /// `extensionActionKey`: a stable key for an action in a row.
    pub fn key(&self) -> String {
        match &self.kind {
            ActionKind::Open(open) => format!(
                "open:{}:{}:{}",
                open.panel,
                open.item.as_deref().unwrap_or(""),
                self.label
            ),
            ActionKind::Command(command) => format!("{}:{}", command.command, self.label),
        }
    }

    /// The variant to draw.
    pub fn variant_or_default(&self) -> ActionVariant {
        self.variant.unwrap_or_default()
    }
}

/// `parseActions`: up to 8 well-formed actions, or `None` when none survive
/// (or `value` is not an array).
pub fn parse_actions(value: &Value) -> Option<Vec<Action>> {
    let list = value.as_array()?;
    let mut actions = Vec::new();
    for raw in list.iter().take(MAX_ACTIONS) {
        let Some(record) = as_record(raw) else {
            continue;
        };
        let Some(label) = as_string(record.get("label")).filter(|l| !l.is_empty()) else {
            continue;
        };
        let variant = match as_string(record.get("variant")) {
            Some("outline") => Some(ActionVariant::Outline),
            Some("ghost") => Some(ActionVariant::Ghost),
            _ => None,
        };
        let icon = as_string(record.get("icon")).map(|i| truncate(i, MAX_ACTION_ICON));
        let disabled = record.get("disabled") == Some(&Value::Bool(true));
        let label = truncate(label, MAX_ACTION_LABEL);

        if let Some(open) = record.get("open").and_then(as_record) {
            let panel = as_string(open.get("panel"));
            let item = as_string(open.get("item"));
            let Some(panel) = panel.filter(|p| is_panel_id(p)) else {
                continue;
            };
            if item.is_some_and(|i| !is_item_id(i)) {
                continue;
            }
            actions.push(Action {
                label,
                variant,
                icon,
                disabled,
                loading: false,
                kind: ActionKind::Open(OpenTarget {
                    panel: panel.to_owned(),
                    item: item.map(str::to_owned),
                }),
            });
            continue;
        }

        // The rule every extension surface shares: `review` or `/review`.
        let Some(command) = as_string(record.get("command")).and_then(parse_command_name) else {
            continue;
        };
        let prompt = record
            .get("promptForArgs")
            .and_then(as_record)
            .map(|p| PromptForArgs {
                label: as_string(p.get("label")).map(|l| truncate(l, MAX_PROMPT_TEXT)),
                placeholder: as_string(p.get("placeholder")).map(|l| truncate(l, MAX_PROMPT_TEXT)),
            });
        actions.push(Action {
            label,
            variant,
            icon,
            disabled,
            loading: record.get("loading") == Some(&Value::Bool(true)),
            kind: ActionKind::Command(CommandAction {
                command,
                args: as_string(record.get("args")).map(|a| normalize_command_args(Some(a))),
                confirm: as_string(record.get("confirm")).map(|c| truncate(c, MAX_CONFIRM)),
                prompt_for_args: prompt,
            }),
        });
    }
    (!actions.is_empty()).then_some(actions)
}

// ------------------------------------------------------ command buttons

/// A command to run now: what `runSessionCommand` is called with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRun {
    pub command: String,
    /// Raw arguments; [`crate::CommandInput::new`] normalizes them and omits
    /// the field when empty.
    pub args: Option<String>,
}

/// Where a command button is in its click flow.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CommandStep {
    #[default]
    Idle,
    /// Showing `confirm` with Continue and Cancel.
    Confirming,
    /// Showing the argument input with Run and Cancel. Escape cancels.
    Prompting { value: String },
}

/// What a click or key did to a [`CommandButton`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ButtonEvent {
    /// Ignored (pending, disabled, wrong step).
    Ignored,
    /// The view state changed; redraw.
    Changed,
    /// Run this command on a worker, then call [`CommandButton::finish`].
    Run(CommandRun),
}

/// `CommandActionButton`'s state. One per button, keyed by
/// [`Action::key`] and the session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandButton {
    pending: bool,
    step: CommandStep,
}

impl CommandButton {
    pub fn new() -> Self {
        Self::default()
    }

    /// A command is running (a second click while true is ignored, so two
    /// clicks in one frame run it once).
    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn step(&self) -> &CommandStep {
        &self.step
    }

    /// `busy`: pending, or the action asks for a spinner.
    pub fn busy(&self, action: &Action) -> bool {
        self.pending || action.loading
    }

    /// The plain button is disabled while busy or when the action says so.
    pub fn disabled(&self, action: &Action) -> bool {
        self.busy(action) || action.disabled
    }

    /// `handleClick`.
    pub fn click(&mut self, action: &Action, command: &CommandAction) -> ButtonEvent {
        if self.pending || action.disabled {
            return ButtonEvent::Ignored;
        }
        // An empty confirm string is falsy in React: no confirmation.
        if command.confirm.as_deref().is_some_and(|c| !c.is_empty()) {
            self.step = CommandStep::Confirming;
            return ButtonEvent::Changed;
        }
        self.run_action(command)
    }

    /// The Continue button of the confirmation.
    pub fn confirm(&mut self, command: &CommandAction) -> ButtonEvent {
        if self.step != CommandStep::Confirming {
            return ButtonEvent::Ignored;
        }
        self.step = CommandStep::Idle;
        self.run_action(command)
    }

    fn run_action(&mut self, command: &CommandAction) -> ButtonEvent {
        if command.prompt_for_args.is_some() {
            self.step = CommandStep::Prompting {
                value: String::new(),
            };
            return ButtonEvent::Changed;
        }
        self.run(command.args.clone(), command)
    }

    /// Typing in the prompt.
    pub fn set_prompt_value(&mut self, text: &str) {
        if let CommandStep::Prompting { value } = &mut self.step {
            *value = text.to_owned();
        }
    }

    /// Enter or Run in the prompt: runs with the typed arguments.
    pub fn submit_prompt(&mut self, command: &CommandAction) -> ButtonEvent {
        let CommandStep::Prompting { value } = &self.step else {
            return ButtonEvent::Ignored;
        };
        let value = value.clone();
        self.step = CommandStep::Idle;
        self.run(Some(value), command)
    }

    /// Cancel button, or Escape in the prompt.
    pub fn cancel(&mut self) -> ButtonEvent {
        if self.step == CommandStep::Idle {
            return ButtonEvent::Ignored;
        }
        self.step = CommandStep::Idle;
        ButtonEvent::Changed
    }

    fn run(&mut self, args: Option<String>, command: &CommandAction) -> ButtonEvent {
        if self.pending {
            return ButtonEvent::Ignored;
        }
        self.pending = true;
        ButtonEvent::Run(CommandRun {
            command: command.command.clone(),
            args,
        })
    }

    /// The run ended. Returns the error toast text on failure
    /// (`Could not run <label>`); the `ran` flag of a success is ignored, as
    /// in React (a command the daemon declined to run is not an error).
    pub fn finish<E>(&mut self, action: &Action, result: &Result<bool, E>) -> Option<String> {
        self.pending = false;
        result
            .is_err()
            .then(|| format!("Could not run {}", action.label))
    }
}

// -------------------------------------------------------- open buttons

/// How an open action draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenButtonView {
    /// No opener here (no session or folder): the button is absent.
    Hidden,
    Shown {
        /// Button text.
        text: String,
        /// Accessible name.
        aria_label: String,
        disabled: bool,
    },
}

/// `OpenActionButton`. Cards are saved and outlive panels, so a button whose
/// panel the loaded session does not have says so instead of opening an
/// empty tab.
///
/// - `can_open`: an opener exists (a session, and a folder or a phone sheet).
/// - `panel_live`: the session has a live panel by this id.
/// - `session_loaded`: this client has the session loaded at all; before then
///   panels are unknown, not absent.
pub fn open_button_view(
    action: &Action,
    can_open: bool,
    panel_live: bool,
    session_loaded: bool,
) -> OpenButtonView {
    if !can_open {
        return OpenButtonView::Hidden;
    }
    let not_running = session_loaded && !panel_live;
    OpenButtonView::Shown {
        text: if not_running {
            "Panel not running".to_owned()
        } else {
            action.label.clone()
        },
        aria_label: if not_running {
            format!("{}: panel not running", action.label)
        } else {
            action.label.clone()
        },
        disabled: action.disabled || not_running,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command_action(value: Value) -> (Action, CommandAction) {
        let action = parse_actions(&json!([value])).unwrap().remove(0);
        let ActionKind::Command(command) = action.kind.clone() else {
            panic!("expected a command action");
        };
        (action, command)
    }

    #[test]
    fn parses_command_and_open_actions() {
        let actions = parse_actions(&json!([
            { "label": "Open", "open": { "panel": "crew", "item": "run-1" } },
            { "label": "Rerun", "command": "/crew-rerun", "args": "7f2a" },
            { "label": "", "command": "x" },
            { "label": "Bad panel", "open": { "panel": "Bad Panel" } },
            { "label": "Bad item", "open": { "panel": "crew", "item": "Bad Item" } },
            { "label": "No command" },
            { "label": "Bad command", "command": "has space" },
            "nope",
        ]))
        .unwrap();
        assert_eq!(actions.len(), 2);
        assert_eq!(
            actions[0].kind,
            ActionKind::Open(OpenTarget {
                panel: "crew".into(),
                item: Some("run-1".into())
            })
        );
        assert_eq!(actions[0].key(), "open:crew:run-1:Open");
        assert_eq!(actions[1].key(), "crew-rerun:Rerun");
        let ActionKind::Command(c) = &actions[1].kind else {
            panic!()
        };
        assert_eq!(
            (c.command.as_str(), c.args.as_deref()),
            ("crew-rerun", Some("7f2a"))
        );
    }

    #[test]
    fn reads_options_and_clamps_text() {
        let long = "x".repeat(600);
        let (action, command) = command_action(json!({
            "label": "L".repeat(200), "command": "go", "variant": "ghost", "icon": "i".repeat(100),
            "disabled": true, "loading": true, "args": " a\nb ", "confirm": long,
            "promptForArgs": { "label": "Name", "placeholder": "p".repeat(300) },
        }));
        assert_eq!(action.label.len(), 128);
        assert_eq!(action.variant, Some(ActionVariant::Ghost));
        assert_eq!(action.icon.as_ref().unwrap().len(), 64);
        assert!(action.disabled && action.loading);
        assert_eq!(command.args.as_deref(), Some("a b"));
        assert_eq!(command.confirm.as_ref().unwrap().len(), 500);
        let prompt = command.prompt_for_args.unwrap();
        assert_eq!(prompt.label.as_deref(), Some("Name"));
        assert_eq!(prompt.placeholder.unwrap().len(), 256);
    }

    #[test]
    fn keeps_at_most_eight_and_none_when_empty() {
        let many: Vec<Value> = (0..12)
            .map(|i| json!({ "label": format!("a{i}"), "command": "go" }))
            .collect();
        assert_eq!(parse_actions(&Value::Array(many)).unwrap().len(), 8);
        assert_eq!(parse_actions(&json!([])), None);
        assert_eq!(parse_actions(&json!("x")), None);
        // Variants other than outline and ghost are not kept.
        let (action, _) =
            command_action(json!({ "label": "L", "command": "go", "variant": "default" }));
        assert_eq!(action.variant, None);
        assert_eq!(action.variant_or_default(), ActionVariant::Outline);
    }

    #[test]
    fn an_open_object_wins_over_a_command() {
        let actions = parse_actions(&json!([
            { "label": "A", "command": "go", "open": { "panel": "-bad" } },
            { "label": "B", "command": "go", "open": "not an object" },
        ]))
        .unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].label, "B");
        assert!(matches!(actions[0].kind, ActionKind::Command(_)));
    }

    #[test]
    fn a_plain_click_runs_once_even_when_clicked_twice() {
        let (action, command) =
            command_action(json!({ "label": "Go", "command": "go", "args": "x" }));
        let mut button = CommandButton::new();
        let event = button.click(&action, &command);
        assert_eq!(
            event,
            ButtonEvent::Run(CommandRun {
                command: "go".into(),
                args: Some("x".into())
            })
        );
        assert!(button.pending() && button.disabled(&action));
        assert_eq!(button.click(&action, &command), ButtonEvent::Ignored);
        assert_eq!(button.finish::<()>(&action, &Ok(false)), None);
        assert!(!button.pending());
        assert!(matches!(
            button.click(&action, &command),
            ButtonEvent::Run(_)
        ));
    }

    #[test]
    fn a_failed_run_names_the_button_in_its_toast() {
        let (action, command) = command_action(json!({ "label": "Rerun", "command": "go" }));
        let mut button = CommandButton::new();
        button.click(&action, &command);
        assert_eq!(
            button.finish(&action, &Err::<bool, _>("boom")).as_deref(),
            Some("Could not run Rerun")
        );
        assert!(!button.pending());
    }

    #[test]
    fn disabled_and_loading_buttons_ignore_clicks() {
        let (action, command) =
            command_action(json!({ "label": "Go", "command": "go", "disabled": true }));
        assert_eq!(
            CommandButton::new().click(&action, &command),
            ButtonEvent::Ignored
        );
        let (action, _) =
            command_action(json!({ "label": "Go", "command": "go", "loading": true }));
        assert!(CommandButton::new().busy(&action) && CommandButton::new().disabled(&action));
    }

    #[test]
    fn confirm_then_prompt_then_run() {
        let (action, command) = command_action(json!({
            "label": "Go", "command": "go", "args": "ignored", "confirm": "Sure?",
            "promptForArgs": { "label": "Where" },
        }));
        let mut button = CommandButton::new();
        assert_eq!(button.click(&action, &command), ButtonEvent::Changed);
        assert_eq!(button.step(), &CommandStep::Confirming);
        assert_eq!(button.confirm(&command), ButtonEvent::Changed);
        assert_eq!(
            button.step(),
            &CommandStep::Prompting {
                value: String::new()
            }
        );
        button.set_prompt_value("src");
        // The prompted text, not the action's own args, is sent.
        assert_eq!(
            button.submit_prompt(&command),
            ButtonEvent::Run(CommandRun {
                command: "go".into(),
                args: Some("src".into())
            })
        );
        assert_eq!(button.step(), &CommandStep::Idle);
        assert!(button.pending());
    }

    #[test]
    fn cancel_leaves_the_flow_without_running() {
        let (action, command) =
            command_action(json!({ "label": "Go", "command": "go", "confirm": "Sure?" }));
        let mut button = CommandButton::new();
        button.click(&action, &command);
        assert_eq!(button.cancel(), ButtonEvent::Changed);
        assert_eq!(button.cancel(), ButtonEvent::Ignored);
        assert!(!button.pending());
        assert_eq!(button.confirm(&command), ButtonEvent::Ignored);
        // An empty confirm text asks nothing.
        let (action, command) =
            command_action(json!({ "label": "Go", "command": "go", "confirm": "" }));
        assert!(matches!(
            button.click(&action, &command),
            ButtonEvent::Run(_)
        ));
    }

    #[test]
    fn open_buttons_say_when_their_panel_is_not_running() {
        let (action, _) = (
            parse_actions(
                &json!([{ "label": "Open run", "open": { "panel": "crew", "item": "run-1" } }]),
            )
            .unwrap()
            .remove(0),
            (),
        );
        assert_eq!(
            open_button_view(&action, false, true, true),
            OpenButtonView::Hidden
        );
        assert_eq!(
            open_button_view(&action, true, false, true),
            OpenButtonView::Shown {
                text: "Panel not running".into(),
                aria_label: "Open run: panel not running".into(),
                disabled: true,
            }
        );
        // Not loaded yet: panels are unknown, not absent.
        assert_eq!(
            open_button_view(&action, true, false, false),
            OpenButtonView::Shown {
                text: "Open run".into(),
                aria_label: "Open run".into(),
                disabled: false
            }
        );
        assert_eq!(
            open_button_view(&action, true, true, true),
            OpenButtonView::Shown {
                text: "Open run".into(),
                aria_label: "Open run".into(),
                disabled: false
            }
        );
    }
}
