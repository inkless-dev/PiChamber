//! `extension-command.ts` and `normalizeCommandArgs`: the one rule for an
//! extension naming one of its own slash commands.
//!
//! The server enforces the same rule again before anything runs
//! (`extension-commands.js`).

use crate::js::{js_trim, slice_utf16, utf16_len};

/// Longest command name (UTF-16 units; the pattern is ASCII so also chars).
pub const MAX_COMMAND_NAME: usize = 128;
/// Longest argument line `normalizeCommandArgs` keeps.
pub const MAX_COMMAND_ARGS: usize = 2_000;

/// `parseExtensionCommandName`: `review` or `/review` gives `review`; `None`
/// when it is not a command name. A letter or digit, then letters, digits,
/// `_`, `.`, `:` or `-`, up to 128 characters. One leading `/` is dropped.
pub fn parse_command_name(value: &str) -> Option<String> {
    let name = value.strip_prefix('/').unwrap_or(value);
    let mut chars = name.chars();
    let first = chars.next()?;
    let valid = first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
        && utf16_len(name) <= MAX_COMMAND_NAME;
    valid.then(|| name.to_owned())
}

/// `normalizeCommandArgs`: control characters become spaces, then one
/// trimmed line of at most 2,000 characters (UTF-16 units).
pub fn normalize_command_args(args: Option<&str>) -> String {
    let spaced: String = args
        .unwrap_or("")
        .chars()
        .map(|c| {
            // `charCodeAt(0)` of an astral character is a surrogate, never a control code.
            if (c as u32) < 32 || c as u32 == 127 {
                ' '
            } else {
                c
            }
        })
        .collect();
    slice_utf16(js_trim(&spaced), MAX_COMMAND_ARGS).to_owned()
}

/// `buildCommandPromptText`: the prompt a command would send, `/name args`.
pub fn build_command_prompt_text(command: &str, args: Option<&str>) -> String {
    let args = normalize_command_args(args);
    if args.is_empty() {
        format!("/{command}")
    } else {
        format!("/{command} {args}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_pattern() {
        assert_eq!(parse_command_name("review").as_deref(), Some("review"));
        assert_eq!(parse_command_name("/review").as_deref(), Some("review"));
        assert_eq!(
            parse_command_name("explore:focus").as_deref(),
            Some("explore:focus")
        );
        assert_eq!(parse_command_name("a.b_c-d").as_deref(), Some("a.b_c-d"));
        assert_eq!(parse_command_name("//review"), None);
        assert_eq!(parse_command_name("-x"), None);
        assert_eq!(parse_command_name("has space"), None);
        assert_eq!(parse_command_name(""), None);
        assert_eq!(parse_command_name("/"), None);
        assert!(parse_command_name(&"a".repeat(128)).is_some());
        assert_eq!(parse_command_name(&"a".repeat(129)), None);
    }

    #[test]
    fn args_become_one_trimmed_line() {
        assert_eq!(
            normalize_command_args(Some("  a\nb\tc\u{7f}d  ")),
            "a b c d"
        );
        assert_eq!(normalize_command_args(None), "");
        assert_eq!(
            normalize_command_args(Some(&"x".repeat(2_500))).len(),
            2_000
        );
        assert_eq!(build_command_prompt_text("run", Some(" go\n")), "/run go");
        assert_eq!(build_command_prompt_text("run", Some("  ")), "/run");
    }
}
