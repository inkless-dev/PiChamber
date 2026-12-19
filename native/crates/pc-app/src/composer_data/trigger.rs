//! Which picker a caret asks for, and what accepting an item does to the text.
//!
//! Ports `language/triggers.ts` (`resolveAutocompleteTrigger`),
//! `fileMentionAutocompleteState.ts` (`getFileMentionAutocompleteQuery`) and
//! `buildFileMentionReplacement` / `buildPrefixTokenReplacement` /
//! `handleCommandSelect` from `state/useComposerAutocompleteHandlers.ts`.

use std::ops::Range;

/// `AutocompleteKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    Command,
    Snippet,
    Mention,
}

/// `TriggerContext.inputMode`. Shell mode (`!cmd`) disables every picker.
/// A leading `!` is consumed into the mode by the composer (ChatInput), so the
/// text passed here never starts with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    #[default]
    Normal,
    Shell,
}

/// `FileMentionAutocompleteInputSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputSource {
    #[default]
    Manual,
    Paste,
}

/// `getFileMentionInputSourceForInsertedText`.
pub fn input_source_for_inserted_text(inserted: &str) -> InputSource {
    if inserted.contains('@') {
        InputSource::Paste
    } else {
        InputSource::Manual
    }
}

/// `TriggerContext`.
#[derive(Debug, Clone, Copy, Default)]
pub struct TriggerContext<'a> {
    pub mode: InputMode,
    pub source: InputSource,
    /// The text the change that moved the caret inserted, when known.
    pub inserted_text: Option<&'a str>,
}

/// `AutocompleteTrigger` plus the span an accepted item replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub kind: TriggerKind,
    /// Text typed after the sigil; filters the picker.
    pub query: String,
    /// Byte range an accepted item replaces. A command replaces the whole
    /// message (`setMessage('/name ')`); a snippet or mention replaces from its
    /// sigil to the caret.
    pub range: Range<usize>,
}

/// The result of accepting an item: the new message and caret byte offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    pub cursor: usize,
}

/// Clamp `cursor` into `value` and back to a char boundary.
fn clamp_cursor(value: &str, cursor: usize) -> usize {
    let mut cursor = cursor.min(value.len());
    while !value.is_char_boundary(cursor) {
        cursor -= 1;
    }
    cursor
}

/// `isWordBoundaryBefore` / the mention boundary: start of text or whitespace
/// directly before `index`.
fn is_word_boundary_before(text: &str, index: usize) -> bool {
    index == 0
        || text[..index]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace)
}

/// `matchCommandPalette`: only a `/` as the very first character, no space in
/// the whole message, caret still inside the first line.
fn match_command(value: &str, cursor: usize) -> Option<Trigger> {
    if !value.starts_with('/') || value.contains(' ') {
        return None;
    }
    let command_end = value.find('\n').unwrap_or(value.len());
    if cursor > command_end {
        return None;
    }
    Some(Trigger {
        kind: TriggerKind::Command,
        query: value[1..command_end].to_owned(),
        range: 0..value.len(),
    })
}

/// `matchInlineToken('#')`: the nearest `#` before the caret, at a word
/// boundary, with no space or newline between it and the caret.
fn match_snippet(value: &str, cursor: usize) -> Option<Trigger> {
    let before = &value[..cursor];
    let sigil = before.rfind('#')?;
    if !is_word_boundary_before(before, sigil) {
        return None;
    }
    let query = &before[sigil + 1..];
    if query.contains(' ') || query.contains('\n') {
        return None;
    }
    Some(Trigger {
        kind: TriggerKind::Snippet,
        query: query.to_owned(),
        range: sigil..cursor,
    })
}

/// `getFileMentionAutocompleteQuery`.
fn match_mention(value: &str, cursor: usize, context: &TriggerContext<'_>) -> Option<Trigger> {
    if context.source == InputSource::Paste
        && context.inserted_text.is_some_and(|t| t.contains('@'))
    {
        return None;
    }
    let before = &value[..cursor];
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if !is_word_boundary_before(before, at) || query.contains(' ') || query.contains('\n') {
        return None;
    }
    Some(Trigger {
        kind: TriggerKind::Mention,
        query: query.to_owned(),
        range: at..cursor,
    })
}

/// `resolveAutocompleteTrigger`: the one picker the caret asks for, with
/// precedence command, then snippet, then mention. `cursor` is a byte offset.
pub fn resolve_trigger(
    value: &str,
    cursor: usize,
    context: &TriggerContext<'_>,
) -> Option<Trigger> {
    if context.mode == InputMode::Shell {
        return None;
    }
    let cursor = clamp_cursor(value, cursor);
    match_command(value, cursor)
        .or_else(|| match_snippet(value, cursor))
        .or_else(|| match_mention(value, cursor, context))
}

/// `handleCommandSelect`: the whole message becomes `/<invocation> ` with the
/// caret at the end. `invocation` is the executable name (`skill:review`),
/// never reconstructed from flags.
pub fn accept_command(invocation: &str) -> Edit {
    let text = format!("/{invocation} ");
    Edit {
        cursor: text.len(),
        text,
    }
}

/// `buildFileMentionReplacement`: replace from the last `@` before the caret
/// through the caret with `@<path> `. With no `@` it inserts at the caret.
pub fn accept_mention(message: &str, cursor: usize, mention_path: &str) -> Edit {
    let cursor = clamp_cursor(message, cursor);
    let start = message[..cursor].rfind('@').unwrap_or(cursor);
    let mut text = String::with_capacity(message.len() + mention_path.len() + 2);
    text.push_str(&message[..start]);
    text.push('@');
    text.push_str(mention_path);
    text.push(' ');
    let end_cursor = text.len();
    text.push_str(&message[cursor..]);
    Edit {
        text,
        cursor: end_cursor,
    }
}

/// `buildPrefixTokenReplacement` (`#snippet`, `@agent`): replace from the last
/// `prefix` before the caret through the caret with `<prefix><token> `.
pub fn accept_prefix_token(message: &str, cursor: usize, prefix: char, token: &str) -> Edit {
    let cursor = clamp_cursor(message, cursor);
    let start = message[..cursor].rfind(prefix).unwrap_or(cursor);
    let mut text = String::with_capacity(message.len() + token.len() + 2);
    text.push_str(&message[..start]);
    text.push(prefix);
    text.push_str(token);
    text.push(' ');
    let end_cursor = text.len();
    text.push_str(&message[cursor..]);
    Edit {
        text,
        cursor: end_cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(value: &str, cursor: usize) -> Option<Trigger> {
        resolve_trigger(value, cursor, &TriggerContext::default())
    }

    fn kind_query(value: &str, cursor: usize) -> Option<(TriggerKind, String)> {
        at(value, cursor).map(|t| (t.kind, t.query))
    }

    #[test]
    fn command_only_at_message_start() {
        assert_eq!(
            kind_query("/rev", 4),
            Some((TriggerKind::Command, "rev".into()))
        );
        assert_eq!(kind_query("/", 1), Some((TriggerKind::Command, "".into())));
        assert_eq!(kind_query("hi /rev", 7), None);
        assert_eq!(kind_query(" /rev", 5), None);
        assert_eq!(kind_query("a\n/rev", 6), None);
    }

    #[test]
    fn command_closes_after_a_space_anywhere() {
        assert_eq!(kind_query("/review ", 3), None);
        assert_eq!(kind_query("/review x", 9), None);
        // A space on a later line also closes it (`value.indexOf(' ')`).
        assert_eq!(kind_query("/rev\nfoo bar", 3), None);
    }

    #[test]
    fn command_caret_must_stay_in_first_line() {
        assert_eq!(
            kind_query("/rev\nmore", 4),
            Some((TriggerKind::Command, "rev".into()))
        );
        assert_eq!(kind_query("/rev\nmore", 6), None);
    }

    #[test]
    fn command_range_replaces_the_whole_message() {
        let t = at("/rev\nmore", 2).unwrap();
        assert_eq!(t.range, 0..9);
    }

    #[test]
    fn command_wins_over_mention() {
        assert_eq!(
            kind_query("/a@b", 4),
            Some((TriggerKind::Command, "a@b".into()))
        );
    }

    #[test]
    fn mention_needs_a_word_boundary() {
        assert_eq!(
            kind_query("see @src/ma", 11),
            Some((TriggerKind::Mention, "src/ma".into()))
        );
        assert_eq!(
            kind_query("@src", 4),
            Some((TriggerKind::Mention, "src".into()))
        );
        assert_eq!(
            kind_query("a\n@x", 4),
            Some((TriggerKind::Mention, "x".into()))
        );
        assert_eq!(kind_query("mail me@host", 12), None);
        assert_eq!(kind_query("@a b", 4), None);
        assert_eq!(
            kind_query("see @", 5),
            Some((TriggerKind::Mention, "".into()))
        );
    }

    #[test]
    fn mention_uses_text_before_the_caret_only() {
        let t = at("see @src/main.rs now", 8).unwrap();
        assert_eq!(t.query, "src");
        assert_eq!(t.range, 4..8);
    }

    #[test]
    fn mention_tab_stays_in_the_query() {
        // Only space and newline end a query, like React.
        assert_eq!(
            kind_query("@a\tb", 4),
            Some((TriggerKind::Mention, "a\tb".into()))
        );
    }

    #[test]
    fn pasted_text_with_an_at_suppresses_mentions() {
        let ctx = TriggerContext {
            source: InputSource::Paste,
            inserted_text: Some("x @y"),
            ..TriggerContext::default()
        };
        assert_eq!(resolve_trigger("see @y", 6, &ctx), None);
        let ctx = TriggerContext {
            source: InputSource::Paste,
            inserted_text: Some("no sigil"),
            ..TriggerContext::default()
        };
        assert!(resolve_trigger("see @y", 6, &ctx).is_some());
        assert_eq!(input_source_for_inserted_text("a@b"), InputSource::Paste);
        assert_eq!(input_source_for_inserted_text("ab"), InputSource::Manual);
    }

    #[test]
    fn snippet_trigger() {
        assert_eq!(
            kind_query("use #fo", 7),
            Some((TriggerKind::Snippet, "fo".into()))
        );
        assert_eq!(kind_query("issue#1", 7), None);
        assert_eq!(kind_query("#a b", 4), None);
        let t = at("x #sn", 5).unwrap();
        assert_eq!(t.range, 2..5);
    }

    #[test]
    fn snippet_outranks_mention() {
        assert_eq!(
            kind_query("#a@b", 4),
            Some((TriggerKind::Snippet, "a@b".into()))
        );
        // The `#` query contains a space, so the mention gets its turn.
        assert_eq!(
            kind_query("#x @y", 5),
            Some((TriggerKind::Mention, "y".into()))
        );
    }

    #[test]
    fn shell_mode_disables_everything() {
        let ctx = TriggerContext {
            mode: InputMode::Shell,
            ..TriggerContext::default()
        };
        assert_eq!(resolve_trigger("/ls", 3, &ctx), None);
        assert_eq!(resolve_trigger("cat @a", 6, &ctx), None);
    }

    #[test]
    fn cursor_is_clamped_to_a_char_boundary() {
        // 'é' is two bytes; byte 5 splits it in "see é".
        assert_eq!(kind_query("@é", 2), Some((TriggerKind::Mention, "".into())));
        assert_eq!(
            kind_query("@é", 99),
            Some((TriggerKind::Mention, "é".into()))
        );
    }

    #[test]
    fn accept_command_replaces_the_message() {
        let edit = accept_command("skill:code-review");
        assert_eq!(edit.text, "/skill:code-review ");
        assert_eq!(edit.cursor, edit.text.len());
    }

    #[test]
    fn accept_mention_replaces_token_and_keeps_the_tail() {
        let edit = accept_mention("see @sr and more", 7, "src/main.rs");
        assert_eq!(edit.text, "see @src/main.rs  and more");
        assert_eq!(&edit.text[..edit.cursor], "see @src/main.rs ");
        // React: lastAt + path.length + 2.
        assert_eq!(edit.cursor, 4 + "src/main.rs".len() + 2);
    }

    #[test]
    fn accept_mention_without_an_at_inserts_at_the_caret() {
        let edit = accept_mention("abc", 3, "f.rs");
        assert_eq!(edit.text, "abc@f.rs ");
        assert_eq!(edit.cursor, 3 + 4 + 2);
    }

    #[test]
    fn accept_prefix_token_for_snippets() {
        let edit = accept_prefix_token("use #fo", 7, '#', "foo");
        assert_eq!(edit.text, "use #foo ");
        assert_eq!(edit.cursor, 9);
    }
}
