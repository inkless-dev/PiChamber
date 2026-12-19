//! Single-instance rules (`main.mjs`: `app.requestSingleInstanceLock`,
//! `second-instance`, `open-url`, `extractInitialDeepLinks`,
//! `handleDeepLinks`, `pendingDeepLinks`, `shouldStartInBackground`).
//!
//! The shell owns the lock and the socket. A second launch sends its argv to
//! the first instance, which calls [`parse_launch_args`] on it and acts on
//! the result: dispatch the deep links, open the folders, then focus the
//! window (or open one if none exists).

use std::collections::VecDeque;

use crate::deeplink::{self, DeepLink, SCHEME};

/// `--background`: start hidden (login item, autostart entry).
pub const BACKGROUND_START_ARG: &str = "--background";

/// A second launch can be driven by a web page or script; cap what one argv
/// may make the first instance do.
pub const MAX_FORWARDED_LINKS: usize = 16;
pub const MAX_FORWARDED_FOLDERS: usize = 16;
const MAX_FOLDER_ARG_LEN: usize = 4096;

/// What a launch asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchRequest {
    /// Raw `pichamber://` arguments, in order, de-duplicated. Not yet
    /// validated: feed each to [`deeplink::parse`] (or [`DeepLinkQueue`]).
    pub deep_links: Vec<String>,
    /// Folder arguments to open as projects, in order, de-duplicated. These
    /// are only syntactically plausible paths; the shell must check that each
    /// is an existing directory before using it.
    pub folders: Vec<String>,
    /// `--background` was passed.
    pub background: bool,
}

impl LaunchRequest {
    /// Nothing to forward: a plain relaunch just focuses the window.
    pub fn is_empty(&self) -> bool {
        self.deep_links.is_empty() && self.folders.is_empty()
    }
}

/// `arg.startsWith('pichamber://')`: case-sensitive, like the Electron filter.
pub fn is_deep_link_arg(arg: &str) -> bool {
    arg.strip_prefix(SCHEME)
        .is_some_and(|rest| rest.starts_with("://"))
}

fn plausible_folder(arg: &str, positional_only: bool) -> bool {
    !arg.is_empty()
        && arg.len() <= MAX_FOLDER_ARG_LEN
        && (positional_only || !arg.starts_with('-'))
        && !arg.contains("://")
        && !arg.chars().any(char::is_control)
}

/// Parse a process argv (`argv[0]` is the program and is skipped).
///
/// - Deep links match Electron exactly: any argument starting with
///   `pichamber://`.
/// - Folders are a native-client addition (Electron ignores them): positional
///   arguments that are not switches or URLs. After a bare `--` everything is
///   positional.
/// - Chromium/Electron switches (`--flag`, `--flag=value`) and `-x` options
///   are never folders.
pub fn parse_launch_args<S: AsRef<str>>(argv: &[S]) -> LaunchRequest {
    let mut request = LaunchRequest::default();
    let mut positional_only = false;
    for arg in argv.iter().skip(1).map(AsRef::as_ref) {
        if !positional_only && arg == "--" {
            positional_only = true;
            continue;
        }
        if !positional_only && arg == BACKGROUND_START_ARG {
            request.background = true;
            continue;
        }
        if is_deep_link_arg(arg) {
            if request.deep_links.len() < MAX_FORWARDED_LINKS
                && !request.deep_links.iter().any(|l| l == arg)
            {
                request.deep_links.push(arg.to_owned());
            }
        } else if plausible_folder(arg, positional_only)
            && request.folders.len() < MAX_FORWARDED_FOLDERS
            && !request.folders.iter().any(|f| f == arg)
        {
            request.folders.push(arg.to_owned());
        }
    }
    request
}

/// Login-item state reported by the OS (`app.getLoginItemSettings`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoginItemState {
    pub opened_at_login: bool,
    pub opened_as_hidden: bool,
}

/// `shouldStartInBackground`: stay hidden for `--background`, or when the OS
/// says the app was opened at login or as hidden.
pub fn should_start_in_background<S: AsRef<str>>(
    argv: &[S],
    login: Option<LoginItemState>,
) -> bool {
    argv.iter().any(|a| a.as_ref() == BACKGROUND_START_ARG)
        || login.is_some_and(|l| l.opened_at_login || l.opened_as_hidden)
}

/// What the first instance does when a second launch arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    /// A window exists: bring it to the front.
    FocusExisting,
    /// No window: create the main window.
    OpenMain,
}

/// `second-instance`: always surface the app, whatever the argv carried.
pub fn second_instance_window_action(window_count: usize) -> WindowAction {
    if window_count > 0 {
        WindowAction::FocusExisting
    } else {
        WindowAction::OpenMain
    }
}

/// Deep links wait until the main window has finished loading
/// (`pendingDeepLinks` + `isMainWindowReadyForDeepLink`). Invalid links are
/// dropped before they are queued.
#[derive(Debug, Default)]
pub struct DeepLinkQueue {
    pending: VecDeque<DeepLink>,
}

impl DeepLinkQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// `handleDeepLinks`: parse each raw URL; return the links to dispatch now
    /// (when `window_ready`) and queue the rest. Rejected URLs are skipped.
    pub fn handle<S: AsRef<str>>(
        &mut self,
        raws: &[S],
        now_ms: f64,
        window_ready: bool,
    ) -> Vec<DeepLink> {
        let mut dispatch = Vec::new();
        for raw in raws {
            let Some(link) = deeplink::parse_opt(raw.as_ref(), now_ms) else {
                continue;
            };
            if window_ready {
                dispatch.push(link);
            } else {
                self.pending.push_back(link);
            }
        }
        dispatch
    }

    /// `flushPendingDeepLinks`: call once the window is ready.
    pub fn flush(&mut self) -> Vec<DeepLink> {
        self.pending.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_deep_links_like_electron() {
        let argv = [
            "/usr/bin/pichamber",
            "--no-sandbox",
            "pichamber://session/a",
            "PICHAMBER://session/upper",
            "https://example.com",
            "pichamber://host/local",
            "pichamber://session/a",
        ];
        let r = parse_launch_args(&argv);
        assert_eq!(
            r.deep_links,
            ["pichamber://session/a", "pichamber://host/local"]
        );
        assert!(r.folders.is_empty());
        assert!(!r.background);
    }

    #[test]
    fn argv_zero_is_never_a_link_or_folder() {
        let r = parse_launch_args(&["pichamber://session/a"]);
        assert!(r.is_empty());
    }

    #[test]
    fn folders_skip_switches_urls_and_junk() {
        let argv = [
            "pichamber",
            "--background",
            "--remote-debugging-port=9222",
            "-x",
            "/home/me/project",
            "relative/dir",
            "file:///etc",
            "",
            "bad\u{0}path",
            "/home/me/project",
        ];
        let r = parse_launch_args(&argv);
        assert_eq!(r.folders, ["/home/me/project", "relative/dir"]);
        assert!(r.background);
    }

    #[test]
    fn double_dash_makes_everything_positional() {
        let r = parse_launch_args(&["pichamber", "--", "--odd-folder", "--background"]);
        assert_eq!(r.folders, ["--odd-folder", "--background"]);
        assert!(!r.background);
    }

    #[test]
    fn caps_what_one_launch_can_forward() {
        let mut argv = vec!["pichamber".to_owned()];
        argv.extend((0..100).map(|i| format!("pichamber://session/s{i}")));
        argv.extend((0..100).map(|i| format!("/dir/{i}")));
        let r = parse_launch_args(&argv);
        assert_eq!(r.deep_links.len(), MAX_FORWARDED_LINKS);
        assert_eq!(r.folders.len(), MAX_FORWARDED_FOLDERS);
        let long = format!("/{}", "a".repeat(MAX_FOLDER_ARG_LEN));
        assert!(parse_launch_args(&["p", long.as_str()]).folders.is_empty());
    }

    #[test]
    fn background_start_rules() {
        assert!(should_start_in_background(&["p", "--background"], None));
        assert!(!should_start_in_background(&["p"], None));
        let at_login = LoginItemState {
            opened_at_login: true,
            opened_as_hidden: false,
        };
        assert!(should_start_in_background(&["p"], Some(at_login)));
        let hidden = LoginItemState {
            opened_at_login: false,
            opened_as_hidden: true,
        };
        assert!(should_start_in_background(&["p"], Some(hidden)));
        assert!(!should_start_in_background(
            &["p"],
            Some(LoginItemState::default())
        ));
    }

    #[test]
    fn second_instance_always_surfaces_a_window() {
        assert_eq!(
            second_instance_window_action(2),
            WindowAction::FocusExisting
        );
        assert_eq!(second_instance_window_action(0), WindowAction::OpenMain);
    }

    #[test]
    fn queue_holds_links_until_the_window_is_ready_and_drops_invalid_ones() {
        let mut q = DeepLinkQueue::new();
        let raws = [
            "pichamber://session/a",
            "pichamber://nope",
            "pichamber://session/../x/y",
            "pichamber://host/local",
        ];
        assert!(q.handle(&raws, 0.0, false).is_empty());
        assert_eq!(q.len(), 2);
        let flushed = q.flush();
        assert_eq!(
            flushed,
            [
                DeepLink::Session {
                    session_id: "a".into()
                },
                DeepLink::Host {
                    host_id: "local".into()
                }
            ]
        );
        assert!(q.is_empty());
        let now = q.handle(&["pichamber://session/b"], 0.0, true);
        assert_eq!(now.len(), 1);
        assert!(q.is_empty());
    }
}
