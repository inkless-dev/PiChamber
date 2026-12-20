//! The composer's input mode (`ChatInput.tsx` `inputMode`): normal prompts, or shell mode,
//! where the text runs as a user shell command (`!cmd`, `POST …/bash`) and never as a prompt.
//! A leading `!` enters shell mode and is consumed; a second one (`!!`) keeps the command's
//! output from the model. Escape leaves shell mode; Backspace in an empty editor undoes one
//! `!` at a time.

/// `"normal" | "shell"` plus `shellExcludeFromContext`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    #[default]
    Normal,
    Shell {
        /// `!!`: the output is not sent to the model.
        exclude_from_context: bool,
    },
}

impl InputMode {
    pub fn is_shell(self) -> bool {
        matches!(self, Self::Shell { .. })
    }

    pub fn excludes_from_context(self) -> bool {
        matches!(
            self,
            Self::Shell {
                exclude_from_context: true
            }
        )
    }

    /// A leading `!` in the edited text: the mode it switches to and the text without it.
    /// `None` when the text stays as typed.
    pub fn consume_bang(self, value: &str) -> Option<(Self, String)> {
        let rest = value.strip_prefix('!')?;
        let next = match self {
            Self::Normal => Self::Shell {
                exclude_from_context: false,
            },
            Self::Shell {
                exclude_from_context: false,
            } => Self::Shell {
                exclude_from_context: true,
            },
            Self::Shell {
                exclude_from_context: true,
            } => return None,
        };
        Some((next, rest.to_string()))
    }

    /// Backspace in an empty editor: `!!` → `!` → normal. `None` in normal mode, where the
    /// key does what it always does.
    pub fn backspace_empty(self) -> Option<Self> {
        match self {
            Self::Normal => None,
            Self::Shell {
                exclude_from_context: true,
            } => Some(Self::Shell {
                exclude_from_context: false,
            }),
            Self::Shell {
                exclude_from_context: false,
            } => Some(Self::Normal),
        }
    }

    /// The editor's placeholder with a session open.
    pub fn placeholder(self, narrow: bool) -> &'static str {
        match self {
            Self::Normal if narrow => crate::composer::PLACEHOLDER_COMPACT,
            Self::Normal => crate::composer::PLACEHOLDER,
            Self::Shell {
                exclude_from_context: false,
            } => "Enter shell command... (!! keeps it from the model)",
            Self::Shell {
                exclude_from_context: true,
            } => "Enter shell command...",
        }
    }

    /// The shell banner's note.
    pub fn context_note(self) -> &'static str {
        if self.excludes_from_context() {
            "Output not sent to the model"
        } else {
            "Output sent to the model"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::InputMode;

    const SHELL: InputMode = InputMode::Shell {
        exclude_from_context: false,
    };
    const HIDDEN: InputMode = InputMode::Shell {
        exclude_from_context: true,
    };

    #[test]
    fn a_leading_bang_enters_shell_mode_and_is_consumed() {
        assert_eq!(
            InputMode::Normal.consume_bang("!git status"),
            Some((SHELL, "git status".into()))
        );
        assert_eq!(
            InputMode::Normal.consume_bang("!"),
            Some((SHELL, "".into()))
        );
        assert_eq!(InputMode::Normal.consume_bang("git !x"), None);
    }

    #[test]
    fn a_second_bang_keeps_output_from_the_model() {
        assert_eq!(SHELL.consume_bang("!ls"), Some((HIDDEN, "ls".into())));
        // A third `!` is just text (`!!!` runs `!`… in the shell).
        assert_eq!(HIDDEN.consume_bang("!ls"), None);
    }

    #[test]
    fn backspace_in_an_empty_editor_undoes_one_bang() {
        assert_eq!(HIDDEN.backspace_empty(), Some(SHELL));
        assert_eq!(SHELL.backspace_empty(), Some(InputMode::Normal));
        assert_eq!(InputMode::Normal.backspace_empty(), None);
    }
}
