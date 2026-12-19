//! Go-to-line and navigation targets.
//!
//! `GoToLineDialog.tsx` reads the typed text with
//! `Number.parseInt(value.trim(), 10)`, rejects anything below 1 and clamps
//! to the document's last line; the column stays where the cursor was.
//! [`parse_go_to_line`] is that rule. [`parse_target`] additionally reads
//! an optional `:column` (`12:5`, `:12:5`), a superset: the line part is
//! identical to React's.
//!
//! [`PendingNavigation`] and [`next_step`] port the decision part of
//! `useFileEditorNavigation.ts` (open the file, wait for it to load, give
//! up on non-text targets, switch to edit mode, then place the cursor);
//! the editor-sync retry loop is the view's concern.

/// `Number.parseInt(text, 10)`: optional sign and the leading digits.
fn parse_int(text: &str) -> Option<i64> {
    let text = text.trim();
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    // Saturate like a huge JS number would clamp later anyway.
    let value = digits.parse::<i64>().unwrap_or(i64::MAX);
    Some(if negative { -value } else { value })
}

/// `resolveLineNumber`: the 1-based line to jump to, clamped to
/// `line_count`; `None` for text that is not a positive number or when
/// there is no document.
pub fn parse_go_to_line(input: &str, line_count: usize) -> Option<usize> {
    if line_count == 0 {
        return None;
    }
    let value = parse_int(input)?;
    if value < 1 {
        return None;
    }
    Some((value as u64).min(line_count as u64) as usize)
}

/// A line and optional column typed into the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineTarget {
    pub line: usize,
    /// 1-based; `None` keeps the current column.
    pub column: Option<usize>,
}

/// `line`, `line:col`, `:line`, `:line:col`. The line follows
/// [`parse_go_to_line`]; a column below 1 or unparsable is ignored.
pub fn parse_target(input: &str, line_count: usize) -> Option<LineTarget> {
    let trimmed = input.trim();
    let trimmed = trimmed.strip_prefix(':').unwrap_or(trimmed);
    let mut parts = trimmed.splitn(2, ':');
    let line = parse_go_to_line(parts.next()?, line_count)?;
    let column = parts
        .next()
        .and_then(parse_int)
        .filter(|c| *c >= 1)
        .map(|c| c as usize);
    Some(LineTarget { line, column })
}

/// Cursor position for a 1-based line/column: the line is clamped into the
/// document and the column into the line (`line.from + min(len, col - 1)`).
/// `line_lengths[i]` is the length of line `i + 1` in characters. Returns
/// the 0-based line index and the 0-based offset within it.
pub fn resolve_cursor(
    line_lengths: &[usize],
    line: usize,
    column: Option<usize>,
) -> Option<(usize, usize)> {
    if line_lengths.is_empty() {
        return None;
    }
    let index = line.clamp(1, line_lengths.len()) - 1;
    let column = column.unwrap_or(1).max(1);
    Some((index, (column - 1).min(line_lengths[index])))
}

/// `pendingFileNavigation`: a request to open a file at a position
/// (from a file link in chat, a search hit, a diff).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingNavigation {
    pub path: String,
    pub line: usize,
    pub column: Option<usize>,
}

impl PendingNavigation {
    /// The key React uses to detect a new navigation.
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            crate::path::normalize_path(&self.path),
            self.line,
            self.column.unwrap_or(1)
        )
    }
}

/// What the editor surface currently shows, for [`next_step`].
#[derive(Debug, Clone, Copy)]
pub struct NavContext<'a> {
    pub selected_path: Option<&'a str>,
    pub loaded_path: Option<&'a str>,
    pub loading: bool,
    pub load_failed: bool,
    /// Image, PDF or binary placeholder.
    pub not_text: bool,
    pub can_edit: bool,
    pub in_edit_mode: bool,
    /// The unsaved-changes prompt is open.
    pub discard_prompt_open: bool,
}

/// The next move toward a pending navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavStep {
    /// Open this file (through the unsaved-changes guard).
    Select(String),
    /// Wait for a state change (loading, prompt, read-only).
    Wait,
    /// The target cannot take a cursor (empty path, load error, image, PDF,
    /// binary): drop the navigation.
    Cancel,
    /// Switch the viewer to edit mode first.
    SwitchToEdit,
    /// Everything is ready: place the cursor with [`resolve_cursor`].
    PlaceCursor,
}

/// One evaluation of the navigation (`useFileEditorNavigation`'s effect).
pub fn next_step(pending: &PendingNavigation, ctx: &NavContext<'_>) -> NavStep {
    let target = crate::path::normalize_path(&pending.path);
    if target.is_empty() {
        return NavStep::Cancel;
    }
    if ctx.selected_path != Some(target.as_str()) {
        return if ctx.discard_prompt_open {
            NavStep::Wait
        } else {
            NavStep::Select(target)
        };
    }
    if ctx.loading || ctx.loaded_path != Some(target.as_str()) {
        return NavStep::Wait;
    }
    if ctx.load_failed || ctx.not_text {
        return NavStep::Cancel;
    }
    if !ctx.can_edit {
        return NavStep::Wait;
    }
    if !ctx.in_edit_mode {
        return NavStep::SwitchToEdit;
    }
    NavStep::PlaceCursor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_parse_int_and_clamps() {
        assert_eq!(parse_go_to_line("12", 100), Some(12));
        assert_eq!(parse_go_to_line("  7  ", 100), Some(7));
        assert_eq!(parse_go_to_line("500", 100), Some(100));
        assert_eq!(parse_go_to_line("12abc", 100), Some(12));
        assert_eq!(parse_go_to_line("+3", 100), Some(3));
        assert_eq!(parse_go_to_line("1e3", 100), Some(1));
        assert_eq!(parse_go_to_line("0", 100), None);
        assert_eq!(parse_go_to_line("-4", 100), None);
        assert_eq!(parse_go_to_line("abc", 100), None);
        assert_eq!(parse_go_to_line("", 100), None);
        assert_eq!(parse_go_to_line("5", 0), None, "no document");
        assert_eq!(parse_go_to_line("99999999999999999999999", 40), Some(40));
    }

    #[test]
    fn parses_line_and_column() {
        let t = |s: &str| parse_target(s, 50);
        assert_eq!(
            t("12"),
            Some(LineTarget {
                line: 12,
                column: None
            })
        );
        assert_eq!(
            t("12:5"),
            Some(LineTarget {
                line: 12,
                column: Some(5)
            })
        );
        assert_eq!(
            t(":12:5"),
            Some(LineTarget {
                line: 12,
                column: Some(5)
            })
        );
        assert_eq!(
            t(":12"),
            Some(LineTarget {
                line: 12,
                column: None
            })
        );
        assert_eq!(
            t("12:0"),
            Some(LineTarget {
                line: 12,
                column: None
            })
        );
        assert_eq!(
            t("12:x"),
            Some(LineTarget {
                line: 12,
                column: None
            })
        );
        assert_eq!(
            t("99:3"),
            Some(LineTarget {
                line: 50,
                column: Some(3)
            })
        );
        assert_eq!(t("x:3"), None);
        assert_eq!(t(""), None);
    }

    #[test]
    fn cursor_resolution_clamps_line_and_column() {
        let lens = [5, 0, 10];
        assert_eq!(resolve_cursor(&lens, 1, None), Some((0, 0)));
        assert_eq!(resolve_cursor(&lens, 1, Some(3)), Some((0, 2)));
        assert_eq!(resolve_cursor(&lens, 1, Some(99)), Some((0, 5)));
        assert_eq!(resolve_cursor(&lens, 2, Some(4)), Some((1, 0)));
        assert_eq!(resolve_cursor(&lens, 99, Some(2)), Some((2, 1)));
        assert_eq!(resolve_cursor(&lens, 0, Some(0)), Some((0, 0)));
        assert_eq!(resolve_cursor(&[], 1, None), None);
    }

    fn ctx() -> NavContext<'static> {
        NavContext {
            selected_path: Some("/r/a.rs"),
            loaded_path: Some("/r/a.rs"),
            loading: false,
            load_failed: false,
            not_text: false,
            can_edit: true,
            in_edit_mode: true,
            discard_prompt_open: false,
        }
    }

    fn pending() -> PendingNavigation {
        PendingNavigation {
            path: "/r//a.rs".into(),
            line: 3,
            column: None,
        }
    }

    #[test]
    fn navigation_walks_through_open_load_edit_cursor() {
        let p = pending();
        assert_eq!(p.key(), "/r/a.rs:3:1");
        let mut c = ctx();
        c.selected_path = Some("/r/b.rs");
        assert_eq!(next_step(&p, &c), NavStep::Select("/r/a.rs".into()));
        c.discard_prompt_open = true;
        assert_eq!(next_step(&p, &c), NavStep::Wait);
        let mut c = ctx();
        c.loading = true;
        assert_eq!(next_step(&p, &c), NavStep::Wait);
        let mut c = ctx();
        c.loaded_path = Some("/r/old.rs");
        assert_eq!(next_step(&p, &c), NavStep::Wait);
        let mut c = ctx();
        c.in_edit_mode = false;
        assert_eq!(next_step(&p, &c), NavStep::SwitchToEdit);
        assert_eq!(next_step(&p, &ctx()), NavStep::PlaceCursor);
    }

    #[test]
    fn navigation_cancels_for_targets_without_a_cursor() {
        let p = pending();
        let mut c = ctx();
        c.not_text = true;
        assert_eq!(next_step(&p, &c), NavStep::Cancel);
        let mut c = ctx();
        c.load_failed = true;
        assert_eq!(next_step(&p, &c), NavStep::Cancel);
        let mut c = ctx();
        c.can_edit = false;
        assert_eq!(next_step(&p, &c), NavStep::Wait);
        let empty = PendingNavigation {
            path: String::new(),
            line: 1,
            column: None,
        };
        assert_eq!(next_step(&empty, &ctx()), NavStep::Cancel);
    }
}
