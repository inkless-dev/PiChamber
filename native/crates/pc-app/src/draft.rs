//! The new-session draft (`newSessionDraft`): a composer with no session behind it yet. The
//! first send creates the session in the draft's folder (`materializeOpenDraftSession`), then
//! sends to it.

/// `resolveDraftDefaultDirectory`'s "Don't work in a folder": the server's home, by name.
pub const GLOBAL_SESSION_DIRECTORY: &str = "~";

/// The key the composer's model and thinking choices live under while drafting; the first
/// send moves them to the new session.
pub const DRAFT_KEY: &str = "\u{0}draft";

/// An open draft.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// `newSessionDraft.id`: a new draft gets a new one, moving it keeps it.
    pub id: String,
    /// Where the session will run (`directoryOverride`, else the focused folder, else `~`).
    pub directory: String,
    /// A create is in flight; further sends wait for it.
    pub creating: bool,
    /// The branch picked in the branch select (`branchIntent.branch`); `None` keeps the
    /// folder's current branch. Moving to another folder clears it.
    pub branch: Option<String>,
    /// New worktree is on (`worktreeIntent`): the branch the worktree starts from
    /// (`startRef`). It replaces `branch` while set.
    pub worktree_from: Option<String>,
    /// The checkout that intent was confirmed by (`getReceipt`); a different intent does not
    /// match it.
    pub receipt: Option<crate::draft_branch::Receipt>,
    /// The preflight reads are in flight; another send waits.
    pub preflighting: bool,
}

impl Draft {
    /// `resolveDraftDefaultDirectory`: the focused folder, else the server's home.
    pub fn new(focused_directory: Option<&str>) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        Self {
            id: format!("draft-{ms}-{n}"),
            directory: focused_directory
                .filter(|d| !d.is_empty())
                .unwrap_or(GLOBAL_SESSION_DIRECTORY)
                .to_string(),
            creating: false,
            branch: None,
            worktree_from: None,
            receipt: None,
            preflighting: false,
        }
    }
}

/// `buildLocalDraftBranchOptions`: local branches, sorted, plus the picked one if the list
/// lacks it.
pub fn branch_options(all: &[String], selected: Option<&str>) -> Vec<String> {
    let mut options: Vec<String> = all
        .iter()
        .filter(|b| !b.is_empty() && !b.starts_with("remotes/"))
        .cloned()
        .collect();
    options.sort_by(|a, b| pc_git::collate::locale_cmp(a, b));
    if let Some(selected) = selected
        && !options.iter().any(|o| o == selected)
    {
        options.push(selected.to_string());
    }
    options
}

/// What a create sends first, and the worktree task that asked for it, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct Then {
    pub first: FirstSend,
    /// A New worktree send (`worktreeCreationReceipt`): the session is made in the background
    /// and not opened; its prompt settles the task.
    pub task: Option<TaskSend>,
    /// The draft it came from and the draft session it adopts, if any: the draft's switches
    /// and control picks go to the session before the first send.
    pub draft: Option<(String, Option<String>)>,
}

impl From<FirstSend> for Then {
    fn from(first: FirstSend) -> Self {
        Self {
            first,
            task: None,
            draft: None,
        }
    }
}

/// The worktree task a background create belongs to, and the snapshot its prompt settles.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSend {
    pub key: String,
    pub failed_send: crate::worktree_tasks::FailedSend,
}

/// What the first send does once the session exists.
#[derive(Debug, Clone, PartialEq)]
pub enum FirstSend {
    Prompt(String),
    Shell {
        command: String,
        exclude_from_context: bool,
    },
}

impl FirstSend {
    pub fn text(&self) -> &str {
        match self {
            Self::Prompt(text) => text,
            Self::Shell { command, .. } => command,
        }
    }
}

/// `insertStarterText`: the starter goes first, before whatever the composer holds. Returns the
/// new value and the caret offset (bytes).
pub fn insert_starter(current: &str, starter: &str) -> (String, usize) {
    let clean = starter.trim();
    if current.trim().is_empty() {
        return (clean.to_string(), clean.len());
    }
    (format!("{clean} {}", current.trim_start()), clean.len() + 1)
}

/// `insertStarterPrompt`: `/name ` goes first, so the draft becomes its arguments, and the
/// caret lands after the space. `None` for a blank name.
pub fn insert_prompt_starter(current: &str, name: &str) -> Option<(String, usize)> {
    let clean = name.trim();
    if clean.is_empty() {
        return None;
    }
    let prefix = format!("/{clean} ");
    let caret = prefix.len();
    if current.trim().is_empty() {
        return Some((prefix, caret));
    }
    Some((format!("{prefix}{}", current.trim_start()), caret))
}

/// `deriveSessionTitle`: the prompt's first meaningful line, without code, attachment
/// placeholders, mentions or tags, single-spaced and cut at `max` characters with an ellipsis.
pub fn derive_session_title(prompt: &str, max: usize) -> String {
    if prompt.trim().is_empty() {
        return String::new();
    }
    let cleaned = strip_tags(&strip_mentions(&strip_delimited(
        &strip_delimited(&strip_fences(prompt), "`", "`"),
        "[attachment:",
        "]",
    )))
    .replace("\r\n", "\n");
    let Some(first) = cleaned.split('\n').map(str::trim).find(|l| !l.is_empty()) else {
        return String::new();
    };
    let single = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max {
        return single;
    }
    let cut: String = single.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

/// ```` ```…``` ```` blocks (non-greedy) become a space.
fn strip_fences(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("```") {
        let Some(len) = rest[start + 3..].find("```") else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push(' ');
        rest = &rest[start + 3 + len + 3..];
    }
    out.push_str(rest);
    out
}

/// `open…close` spans with at least one character between (and no `close` inside) become a
/// space: inline code and `[attachment:…]`.
fn strip_delimited(s: &str, open: &str, close: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find(open) {
        let body = &rest[start + open.len()..];
        match body.find(close) {
            Some(len) if len > 0 => {
                out.push_str(&rest[..start]);
                out.push(' ');
                rest = &body[len + close.len()..];
            }
            _ => {
                out.push_str(&rest[..start + open.len()]);
                rest = body;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `(^|\s)@[\w.-]+`: a mention and the space before it become a space.
fn strip_mentions(s: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.' || c == '-';
    let mut out = String::new();
    let mut chars = s.char_indices().peekable();
    let mut prev_space = true;
    while let Some((_, c)) = chars.next() {
        let at_mention = c == '@' && prev_space && chars.peek().is_some_and(|(_, n)| word(*n));
        if at_mention {
            if out.ends_with(char::is_whitespace) {
                out.pop();
            }
            while chars.peek().is_some_and(|(_, n)| word(*n)) {
                chars.next();
            }
            out.push(' ');
            prev_space = true;
            continue;
        }
        prev_space = c.is_whitespace();
        out.push(c);
    }
    out
}

/// `<[^>]+>`: tags become a space.
fn strip_tags(s: &str) -> String {
    strip_delimited(s, "<", ">")
}

#[cfg(test)]
mod tests {
    use super::*;

    // `deriveSessionTitle.test.ts`.
    #[test]
    fn titles_follow_derive_session_title() {
        assert_eq!(derive_session_title("", 50), "");
        assert_eq!(derive_session_title("   \n\t  ", 50), "");
        assert_eq!(
            derive_session_title("\n\n  Fix   the bug in   parser\nDetails below", 50),
            "Fix the bug in parser"
        );
        assert_eq!(
            derive_session_title("```js\nconsole.log(1)\n```\nExplain this error", 50),
            "Explain this error"
        );
        assert_eq!(
            derive_session_title(
                "How do I fix `ReferenceError: x is not defined` in file",
                50
            ),
            "How do I fix in file"
        );
        assert_eq!(
            derive_session_title("[attachment:123] Review this log file @agent", 50),
            "Review this log file"
        );
        let long = derive_session_title(
            "This is a very long prompt line that exceeds fifty characters and needs to be truncated cleanly",
            50,
        );
        assert!(long.chars().count() <= 51 && long.ends_with('…'));
        assert_eq!(
            derive_session_title("mail a@b.com now", 50),
            "mail a@b.com now"
        );
        assert_eq!(derive_session_title("see <b>this</b>", 50), "see this");
    }

    #[test]
    fn a_draft_starts_in_the_focused_folder_or_home() {
        assert_eq!(Draft::new(Some("/repo")).directory, "/repo");
        assert_eq!(Draft::new(None).directory, "~");
        assert_eq!(Draft::new(Some("")).directory, "~");
    }

    #[test]
    fn branch_options_list_local_branches_and_keep_the_pick() {
        let all = ["main", "remotes/origin/main", "feature/a", ""].map(String::from);
        assert_eq!(branch_options(&all, None), ["feature/a", "main"]);
        assert_eq!(
            branch_options(&all, Some("gone")),
            ["feature/a", "main", "gone"]
        );
        assert_eq!(branch_options(&all, Some("main")), ["feature/a", "main"]);
    }

    #[test]
    fn starters_go_before_the_draft_text() {
        assert_eq!(
            insert_prompt_starter("", " review "),
            Some(("/review ".into(), 8))
        );
        assert_eq!(
            insert_prompt_starter("  the parser", "review"),
            Some(("/review the parser".into(), 8))
        );
        assert_eq!(insert_prompt_starter("x", "  "), None);
        assert_eq!(insert_starter("", " Plan it "), ("Plan it".into(), 7));
        assert_eq!(
            insert_starter("  the parser", "Plan it"),
            ("Plan it the parser".into(), 8)
        );
    }
}
