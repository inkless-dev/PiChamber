//! Message-level text decisions: `chatMessageTextContent.ts`
//! (`getAssistantError`, `extractMessageTextContent`),
//! `lib/messages/providerAuthError.ts`, `partUtils.ts`, `messagePreview.ts`,
//! `turnDuration.ts`.

use pc_protocol::{CompactionPhase, CompactionReason};

use crate::entry::{Entry, EntryError, EntryPart, EntryPartKind};
use crate::tools::to_fixed_1;

/// `PROVIDER_AUTH_FAILURE_MESSAGE`.
pub const PROVIDER_AUTH_FAILURE_MESSAGE: &str =
    "Authentication failed for this provider. Please re-authenticate and retry.";

/// `isLikelyProviderAuthFailure`.
pub fn is_likely_provider_auth_failure(value: &str) -> bool {
    let detail = value.trim().to_lowercase();
    if detail.is_empty() {
        return false;
    }
    if [
        "token refresh failed",
        "unauthorized",
        "invalid token",
        "expired token",
    ]
    .iter()
    .any(|s| detail.contains(s))
    {
        return true;
    }
    if detail.contains("oauth")
        && ["failed", "invalid", "expired"]
            .iter()
            .any(|s| detail.contains(s))
    {
        return true;
    }
    let has_401 = detail.match_indices("401").any(|(at, _)| {
        let before = detail[..at].chars().next_back();
        let after = detail[at + 3..].chars().next();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !word(before) && !word(after)
    });
    has_401
        && ["auth", "token", "unauthorized"]
            .iter()
            .any(|s| detail.contains(s))
}

/// How the error banner reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerTone {
    Error,
    Info,
}

/// The notice under an assistant message.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorBanner {
    /// Markdown (backticks around the provider detail).
    pub text: String,
    pub tone: BannerTone,
}

/// `Number.prototype.toLocaleString('en-US')` for token counts.
pub fn format_count(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    let int = rounded.trunc() as i64;
    let digits = int.abs().to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let frac = rounded.fract().abs();
    let mut out = if int < 0 {
        format!("-{grouped}")
    } else {
        grouped
    };
    if frac > 0.0 {
        let tail = format!("{frac:.3}");
        out.push_str(tail.trim_start_matches('0').trim_end_matches('0'));
    }
    out
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

/// `getAssistantError`.
pub fn assistant_error(error: &EntryError<'_>) -> Option<ErrorBanner> {
    let info = |text: String| {
        Some(ErrorBanner {
            text,
            tone: BannerTone::Info,
        })
    };
    let detail = match error {
        EntryError::Retry { message } => {
            if message.is_empty() {
                // `data.message || message || name`.
                return info("Retrying after an error:\n`SessionRetry`".to_owned());
            }
            return info(format!("Retrying after an error:\n`{message}`"));
        }
        EntryError::Compaction(c) => {
            let reason_tail = trimmed(c.message.as_deref())
                .map(|m| format!("\n`{m}`"))
                .unwrap_or_default();
            return match c.phase {
                CompactionPhase::Running => info(
                    match c.reason {
                        Some(CompactionReason::Threshold) => {
                            "Context is nearly full. Compacting automatically..."
                        }
                        Some(CompactionReason::Overflow) => {
                            "Context limit reached. Compacting before retrying..."
                        }
                        _ => "Compacting session context...",
                    }
                    .to_owned(),
                ),
                CompactionPhase::Retrying => {
                    let count = match (c.attempt, c.max_attempts) {
                        (Some(a), Some(m)) if a > 0 && m > 0 => format!(" ({a}/{m})"),
                        _ => String::new(),
                    };
                    info(format!(
                        "Compaction failed temporarily. Retrying{count}...{reason_tail}"
                    ))
                }
                CompactionPhase::Completed => {
                    let reduction = match (c.tokens_before, c.estimated_tokens_after) {
                        (Some(b), Some(a)) => format!(
                            "\n{} → approximately {} tokens",
                            format_count(b),
                            format_count(a)
                        ),
                        _ => String::new(),
                    };
                    let retry = if c.will_retry == Some(true) {
                        "\nRetrying the interrupted turn."
                    } else {
                        ""
                    };
                    info(format!("Session compacted{reduction}{retry}"))
                }
                CompactionPhase::Aborted => info("Compaction stopped.".to_owned()),
                _ => Some(ErrorBanner {
                    text: format!("Compaction failed.{reason_tail}"),
                    tone: BannerTone::Error,
                }),
            };
        }
        // `message || name` (`data` is absent for server errors).
        EntryError::Assistant { code, message } => message
            .filter(|m| !m.is_empty())
            .or(Some(*code).filter(|c| !c.is_empty()))?,
    };
    if is_likely_provider_auth_failure(detail) {
        return Some(ErrorBanner {
            text: PROVIDER_AUTH_FAILURE_MESSAGE.to_owned(),
            tone: BannerTone::Error,
        });
    }
    if detail.trim().eq_ignore_ascii_case("aborted") {
        return info(
            "The running turn was stopped before the next message could be sent.".to_owned(),
        );
    }
    Some(ErrorBanner {
        text: format!("Failed to send message with error:\n`{detail}`"),
        tone: BannerTone::Error,
    })
}

/// `isSessionRetryMessage`.
pub fn is_retry_entry(entry: &Entry<'_>) -> bool {
    matches!(entry.error, Some(EntryError::Retry { .. }))
}

/// `isEmptyTextPart`.
pub fn is_empty_text(part: &EntryPart<'_>) -> bool {
    part.kind == EntryPartKind::Text && part.text.trim().is_empty()
}

/// `filterAssistantFinalParts`: drop tools, reasoning and rail text.
pub fn final_parts<'a>(
    parts: impl Iterator<Item = EntryPart<'a>>,
    is_rail_part: impl Fn(&EntryPart<'a>) -> bool,
) -> impl Iterator<Item = EntryPart<'a>> {
    parts.filter(move |p| match p.kind {
        EntryPartKind::Tool | EntryPartKind::Reasoning => false,
        EntryPartKind::Text => !is_rail_part(p),
        EntryPartKind::File => true,
    })
}

/// `filterRenderableAssistantParts`.
pub fn is_renderable(part: &EntryPart<'_>) -> bool {
    !is_empty_text(part)
}

/// `hasRenderableAssistantContent`.
pub fn has_renderable_content<'a>(
    mut parts: impl Iterator<Item = EntryPart<'a>>,
    error_text: Option<&str>,
) -> bool {
    error_text.is_some_and(|e| !e.trim().is_empty()) || parts.any(|p| is_renderable(&p))
}

/// `isUserBubbleContentPart`: text that shows inside the user bubble.
pub fn is_user_bubble_part(part: &EntryPart<'_>) -> bool {
    part.kind == EntryPartKind::Text && !is_empty_text(part)
}

/// `normalizeUserDisplayParts` text rewrite: a Pi user command echo reads
/// as `/shell`.
pub fn user_display_text(text: &str) -> &str {
    if text
        .trim()
        .starts_with("The following tool was executed by the user")
    {
        "/shell"
    } else {
        text
    }
}

/// `extractMessageTextContent` for a user message (copy text).
pub fn user_copy_text<'a>(parts: impl Iterator<Item = EntryPart<'a>>) -> String {
    let joined = parts
        .filter(|p| p.kind == EntryPartKind::Text)
        .map(|p| user_display_text(p.text).trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    // `/\n\s*\n+/g` → `\n`: a run from a newline to the last newline of
    // the following whitespace collapses to one newline.
    let chars: Vec<char> = joined.chars().collect();
    let mut out = String::with_capacity(joined.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\n' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        match (i + 1..j).rev().find(|&k| chars[k] == '\n') {
            Some(last) => {
                out.push('\n');
                out.extend(&chars[last + 1..j]);
            }
            None => out.extend(&chars[i..j]),
        }
        i = j;
    }
    out
}

/// `getFullText`.
pub fn full_text<'a>(parts: impl Iterator<Item = EntryPart<'a>>) -> String {
    parts
        .filter(|p| p.kind == EntryPartKind::Text)
        .map(|p| p.text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `getMessagePreview` (default `max_len` 80, in UTF-16-ish chars).
pub fn message_preview<'a>(parts: impl Iterator<Item = EntryPart<'a>>, max_len: usize) -> String {
    let single = full_text(parts).replace('\n', " ");
    if single.chars().count() > max_len {
        format!("{}…", single.chars().take(max_len).collect::<String>())
    } else {
        single
    }
}

/// `resolveTurnDurationMs`.
pub fn resolve_turn_duration(
    started_at: Option<f64>,
    completed_at: Option<f64>,
    duration_ms: Option<f64>,
) -> Option<f64> {
    if let Some(d) = duration_ms.filter(|d| d.is_finite() && *d >= 0.0) {
        return Some(d);
    }
    match (started_at, completed_at) {
        (Some(s), Some(c)) if s.is_finite() && c.is_finite() && c >= s => Some(c - s),
        _ => None,
    }
}

/// `formatTurnDuration`: `2.7s`, `1m 5s`.
pub fn format_turn_duration(duration_ms: f64) -> String {
    let total = (duration_ms / 1000.0).max(0.1);
    if total < 60.0 {
        return format!("{}s", to_fixed_1(total));
    }
    let minutes = (total / 60.0).floor();
    let seconds = (total % 60.0).round();
    format!("{minutes}m {seconds}s")
}
