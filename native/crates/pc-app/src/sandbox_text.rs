//! `lib/pi/sandboxText.ts`: user-facing text for project sandboxes. Reason codes come from the
//! server; an unknown code falls back to a generic sentence, so a newer server never shows an
//! empty or raw-code message.

/// `REASON_TEXT`, sorted by code.
const REASON_TEXT: &[(&str, &str)] = &[
    (
        "NOT_INSTALLED",
        "nono is not installed on the server machine.",
    ),
    (
        "NO_LANDLOCK",
        "The server machine's kernel does not support Landlock, which nono needs.",
    ),
    (
        "TOO_OLD",
        "The installed nono is too old. Update nono on the server machine.",
    ),
    (
        "VERSION_UNKNOWN",
        "PiChamber could not read the installed nono version.",
    ),
    (
        "SETUP_CHECK_FAILED",
        "nono's setup check failed on the server machine.",
    ),
    (
        "UNSUPPORTED_PLATFORM",
        "nono sandboxing needs a Linux, WSL2 or macOS server.",
    ),
    (
        "WSL_KERNEL_TOO_OLD",
        "This WSL kernel is too old for nono to filter network traffic. Run wsl --update in Windows, then check again.",
    ),
    (
        "SANDBOX_LIMITS_NOT_ACCEPTED",
        "Sandboxing on this server has a limit you have not accepted. Review it in Settings, Projects, Sandboxing.",
    ),
    ("SANDBOX_NOT_PROBED", "Sandboxing has not been checked yet."),
    (
        "PROVIDER_HOSTS_UNAVAILABLE",
        "PiChamber could not read which model providers the sandbox should reach.",
    ),
    (
        "INVALID_SANDBOX_SETTING",
        "This project's sandbox setting could not be read. Save it again.",
    ),
    (
        "SANDBOX_GRANT_REFUSED",
        "This project cannot be sandboxed: its folder or one of its extra folders overlaps PiChamber's own data or Pi's settings folder.",
    ),
    (
        "SANDBOX_PROFILE_UNREADABLE",
        "nono could not read PiChamber's sandbox profile.",
    ),
    (
        "SANDBOX_PROFILE_INVALID",
        "The custom sandbox profile on this server is not valid, so sandboxes do not start. Fix it or reset it in Settings, Projects, Sandboxing.",
    ),
    ("SANDBOX_LAUNCH_FAILED", "The sandbox failed to start."),
    (
        "SANDBOX_SETTING_CHANGED",
        "The sandbox setting changed while the sandbox was starting. Try again.",
    ),
    (
        "SANDBOX_WORKTREE_OUTSIDE_FOLDER",
        "This worktree was made before its project was sandboxed, in a folder shared with another copy of the repository, so it cannot run in the sandbox. Remove it and create it again.",
    ),
    (
        "SANDBOX_SESSION_FOLDER_SHARED",
        "Another project's path maps to the same Pi session folder as this one, so a sandbox cannot be kept to this project. Turn the sandbox off, or remove the other project.",
    ),
    (
        "SANDBOX_WORKTREE_IDS_UNREADABLE",
        "PiChamber could not read its record of this project's worktrees on the server machine.",
    ),
    (
        "SANDBOX_SETTINGS_UNREADABLE",
        "PiChamber could not read its sandbox settings on the server machine.",
    ),
    (
        "SANDBOX_PORT_REFUSED",
        "One of this project's local ports cannot be allowed in a sandbox.",
    ),
    (
        "SANDBOX_INVALID_NETWORK",
        "One of this project's allowed hosts or local ports is not valid.",
    ),
    (
        "SANDBOX_SHADOW_CONFLICT",
        "A file in PiChamber's sandbox folder for this project is in the way. Remove it on the server machine.",
    ),
    (
        "DAEMON_START_TIMEOUT",
        "The sandbox took too long to start. Try again.",
    ),
];

/// `sandboxReasonText`: one sentence explaining why a sandbox cannot run.
pub fn reason_text(reason: Option<&str>) -> &'static str {
    reason
        .and_then(|r| REASON_TEXT.iter().find(|(k, _)| *k == r))
        .map_or(
            "The sandbox is unavailable on the server machine.",
            |(_, t)| t,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_reasons_read_as_sentences_and_unknown_ones_fall_back() {
        assert_eq!(
            reason_text(Some("NOT_INSTALLED")),
            "nono is not installed on the server machine."
        );
        assert_eq!(
            reason_text(Some("NEW_REASON")),
            "The sandbox is unavailable on the server machine."
        );
        assert_eq!(reason_text(None), reason_text(Some("NEW_REASON")));
        assert_eq!(REASON_TEXT.len(), 24);
    }
}
