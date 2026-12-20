//! What the live turn is doing, in words (`useAssistantStatus`, `WorkingPlaceholder`):
//! "Claude Sonnet is reading files", or a stable filler phrase between phases.

use pc_protocol::model::ModelRef;
use pc_sync::{Message, PartBody, Role, Transcript};

const DEFAULT_WORKING_STATUS: &str = "thinking";

const WORKING_PHRASES: &[&str] = &[
    "working",
    "processing",
    "preparing",
    "warming up",
    "gears turning",
    "computing",
    "calculating",
    "analyzing",
    "wheels spinning",
    "calibrating",
    "synthesizing",
    "connecting dots",
    "inspecting logic",
    "weighing options",
];

fn tool_phrase_known(name: &str) -> Option<&'static str> {
    Some(match name {
        "read" | "view" | "file_read" | "cat" => "reading files",
        "write"
        | "create"
        | "file_write"
        | "edit"
        | "multiedit"
        | "apply_patch"
        | "str_replace"
        | "str_replace_based_edit_tool" => "editing files",
        "bash" | "shell" | "cmd" | "terminal" => "executing commands",
        "grep" | "search" | "ripgrep" | "codesearch" => "searching code",
        "find" | "glob" => "searching files",
        "list" | "ls" | "dir" | "list_files" => "listing files",
        "task" | "subagent" => "delegating work",
        "webfetch" | "fetch" => "fetching a URL",
        "websearch" | "web_search" | "search_web" => "searching the web",
        "todowrite" => "updating tasks",
        "todoread" => "reviewing tasks",
        "skill" => "loading a skill",
        "question" => "waiting for input",
        "lsp" => "inspecting code",
        "structuredoutput" | "structured_output" => "formatting the response",
        "pichamber" => "working in PiChamber",
        "plan_enter" => "switching to planning",
        "plan_exit" => "switching to building",
        _ => return None,
    })
}

/// `normalizeStatusToolName`: lower-cased, a `:N` suffix dropped, the last dotted segment.
fn normalize_tool_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let trimmed = match lower.rfind(':') {
        Some(i) if i + 1 < lower.len() && lower[i + 1..].bytes().all(|b| b.is_ascii_digit()) => {
            &lower[..i]
        }
        _ => lower.as_str(),
    };
    if !trimmed.contains('.') {
        return trimmed.to_owned();
    }
    trimmed
        .split('.')
        .rfind(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

/// `getToolStatusPhrase`.
fn tool_phrase(name: &str) -> String {
    let n = normalize_tool_name(name);
    tool_phrase_known(&n).map_or_else(|| format!("using {}", n.replace('_', " ")), str::to_owned)
}

/// `hashString`: JavaScript's `(h << 5) - h + charCode | 0` over UTF-16 units, made positive.
fn hash_js(value: &str) -> u32 {
    let mut hash: i32 = 0;
    for unit in value.encode_utf16() {
        hash = (hash << 5).wrapping_sub(hash).wrapping_add(i32::from(unit));
    }
    hash.unsigned_abs()
}

/// `getStableWorkingPhrase`.
fn stable_phrase(key: &str) -> &'static str {
    WORKING_PHRASES[hash_js(key) as usize % WORKING_PHRASES.len()]
}

/// The phase of a live turn (`ParsedStatusResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    pub text: String,
    /// Filler between phases (no running tool, thought or text).
    pub generic: bool,
}

/// `getPiAssistantActivityStatus` over one assistant message's parts.
fn phase_of(message: Option<&Message>, generic_key: &str) -> Phase {
    for part in message.map_or(&[][..], |m| m.parts.as_slice()).iter().rev() {
        match &part.body {
            PartBody::Tool(tool) if tool.is_running() => {
                return Phase {
                    text: tool_phrase(&tool.name),
                    generic: false,
                };
            }
            PartBody::Thinking(_) if part.streaming => {
                return Phase {
                    text: "thinking".into(),
                    generic: false,
                };
            }
            PartBody::Text(text) if part.streaming && !text.as_str().trim().is_empty() => {
                return Phase {
                    text: "writing response".into(),
                    generic: false,
                };
            }
            _ => {}
        }
    }
    Phase {
        text: stable_phrase(generic_key).into(),
        generic: true,
    }
}

/// The latest assistant message and the model its user turn asked for
/// (`getActiveAssistantContext`).
fn active_assistant(t: &Transcript) -> (Option<&Message>, Option<ModelRef>) {
    let messages = t.messages();
    let Some(assistant) = messages.iter().rev().find(|m| m.role == Role::Assistant) else {
        return (None, None);
    };
    let model = assistant.parent_id.as_deref().and_then(|parent| {
        messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User && m.id == parent)
            .and_then(|m| m.model.clone())
            .filter(|m| !m.provider_id.trim().is_empty() && !m.model_id.trim().is_empty())
    });
    (Some(assistant), model)
}

/// The live phase and the model of the open session's latest turn.
pub fn live_phase(t: &Transcript) -> (Phase, Option<ModelRef>) {
    let (last, model) = active_assistant(t);
    let generic_key = format!("{}:{}", t.session_id(), last.map_or("", |m| m.id.as_str()));
    // The streaming assistant is authoritative; the latest one otherwise.
    let source = t.streaming_assistant().or(last);
    (phase_of(source, &generic_key), model)
}

/// The phase on screen: a real phase shows at once, generic filler keeps the last useful
/// one, and the first frame of a turn starts on "thinking" (`displayedStatusRef`).
#[derive(Debug, Default, Clone)]
pub struct Displayed {
    shown: Option<(String, bool)>,
}

impl Displayed {
    /// The turn stopped working.
    pub fn reset(&mut self) {
        self.shown = None;
    }

    /// Take this frame's phase; returns the text to show and whether it is the
    /// permission wait.
    pub fn update(&mut self, incoming: Option<&str>, generic: bool, permission: bool) -> &str {
        let generic = generic && !permission;
        match &self.shown {
            None => {
                let text = if generic {
                    DEFAULT_WORKING_STATUS
                } else {
                    incoming.unwrap_or(DEFAULT_WORKING_STATUS)
                };
                self.shown = Some((text.to_owned(), permission));
            }
            Some(_) if incoming.is_some() && (!generic || permission) => {
                self.shown = Some((incoming.unwrap_or_default().to_owned(), permission));
            }
            Some((_, true)) if generic => {
                self.shown = Some((DEFAULT_WORKING_STATUS.to_owned(), false));
            }
            Some(_) => {}
        }
        self.shown
            .as_ref()
            .map_or(DEFAULT_WORKING_STATUS, |s| s.0.as_str())
    }
}

/// `${model} is ${status}`, or the status capitalised.
pub fn label(model_name: Option<&str>, status: &str) -> String {
    match model_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} is {status}"),
        None => {
            let mut chars = status.chars();
            chars.next().map_or_else(String::new, |c| {
                c.to_uppercase().collect::<String>() + chars.as_str()
            })
        }
    }
}

/// `useElapsed`: `12.3s`, or `2m 5.0s` from a minute.
pub fn elapsed(ms: i64) -> String {
    let total = (ms.max(0) as f64) / 1000.0;
    if total < 60.0 {
        format!("{total:.1}s")
    } else {
        format!("{}m {:.1}s", (total / 60.0).floor() as i64, total % 60.0)
    }
}

/// `formatRetryCountdown`.
pub fn retry_countdown(seconds: u64) -> String {
    let (m, h, d) = (60, 3600, 86400);
    if seconds < m {
        format!("{seconds}s")
    } else if seconds < h {
        let (a, b) = (seconds / m, seconds % m);
        if b > 0 {
            format!("{a}m {b}s")
        } else {
            format!("{a}m")
        }
    } else if seconds < d {
        let (a, b) = (seconds / h, (seconds % h) / m);
        if b > 0 {
            format!("{a}h {b}m")
        } else {
            format!("{a}h")
        }
    } else {
        let (a, b) = (seconds / d, (seconds % d) / h);
        if b > 0 {
            format!("{a}d {b}h")
        } else {
            format!("{a}d")
        }
    }
}

/// `Retrying in 12s (attempt 2)`.
pub fn retry_text(attempt: Option<u32>, countdown_s: Option<u64>) -> String {
    let countdown = countdown_s
        .filter(|s| *s > 0)
        .map_or(String::new(), |s| format!(" in {}", retry_countdown(s)));
    let attempt = attempt
        .filter(|a| *a > 1)
        .map_or(String::new(), |a| format!(" (attempt {a})"));
    format!("Retrying{countdown}{attempt}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_normalise_and_map() {
        assert_eq!(tool_phrase("Read"), "reading files");
        assert_eq!(tool_phrase("mcp.server.bash:2"), "executing commands");
        assert_eq!(tool_phrase("my_tool"), "using my tool");
        assert_eq!(normalize_tool_name("a.b."), "b");
    }

    #[test]
    fn the_hash_matches_javascript() {
        // Values from `hashString` in Node.
        assert_eq!(hash_js(""), 0);
        assert_eq!(hash_js("a"), 97);
        assert_eq!(hash_js("abc"), 96354);
        assert_eq!(hash_js("session-1:assistant-1"), 1_120_773_186);
        assert_eq!(hash_js("é😀"), 1_996_812);
    }

    #[test]
    fn displayed_phase_sticks_through_filler() {
        let mut d = Displayed::default();
        assert_eq!(d.update(Some("gears turning"), true, false), "thinking");
        assert_eq!(
            d.update(Some("reading files"), false, false),
            "reading files"
        );
        assert_eq!(d.update(Some("computing"), true, false), "reading files");
        assert_eq!(
            d.update(Some("waiting for permission"), false, true),
            "waiting for permission"
        );
        assert_eq!(d.update(Some("computing"), true, false), "thinking");
        d.reset();
        assert_eq!(
            d.update(Some("writing response"), false, false),
            "writing response"
        );
    }

    #[test]
    fn labels_and_times() {
        assert_eq!(label(Some("Claude"), "thinking"), "Claude is thinking");
        assert_eq!(label(None, "reading files"), "Reading files");
        assert_eq!(elapsed(12_345), "12.3s");
        assert_eq!(elapsed(125_000), "2m 5.0s");
        assert_eq!(
            retry_text(Some(2), Some(75)),
            "Retrying in 1m 15s (attempt 2)"
        );
        assert_eq!(retry_text(Some(1), None), "Retrying");
        assert_eq!(retry_countdown(90_000), "1d 1h");
    }
}
