//! View model for the shell: what the sidebar and header show. Built from `pc-sync` state once the
//! client is connected; `demo()` mirrors the screenshot seed so parity captures line up.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub label: String,
    pub directory: String,
    /// The folder's icon (`/api/fs/project-icon`); `None` draws the letter mark.
    pub icon: Option<pc_ui::IconImage>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub project_id: String,
    pub updated_ms: f64,
    pub sandboxed: bool,
    pub branch: Option<String>,
    /// The daemon's open-request summary (`pendingInput`): the row's needs-input dot.
    pub needs_input: Option<pc_protocol::model::PendingInputSummary>,
    /// A turn runs (`busy` or `retry` in the catalog): the row's working indicator.
    pub working: bool,
    /// When the running turn began (client epoch ms), for the row's turn time.
    pub turn_started_ms: Option<f64>,
}

/// `getSessionDisplayTitle(session, 'Untitled session')`: the title, else "Awaiting first
/// prompt" for an authoritatively empty session, else the fallback. An unknown count never
/// reads as empty.
pub fn display_title(title: Option<&str>, message_count: Option<u64>) -> String {
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None if message_count == Some(0) => "Awaiting first prompt".into(),
        None => "Untitled session".into(),
    }
}

/// A session waiting on the user (`selectSessionsNeedingInput`), for the dock's strip.
#[derive(Clone, Debug, PartialEq)]
pub struct NeedingInput {
    pub id: String,
    pub title: String,
    pub pending: pc_protocol::model::PendingInputSummary,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellModel {
    pub projects: Vec<Project>,
    pub sessions: Vec<SessionRow>,
    pub selected_session: Option<String>,
    /// `None` is "All sessions".
    pub selected_project: Option<String>,
    pub server_label: String,
    /// Every catalog session with open requests, oldest waiter first.
    pub needing_input: Vec<NeedingInput>,
}

impl ShellModel {
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn session(&self, id: &str) -> Option<&SessionRow> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn selected(&self) -> Option<&SessionRow> {
        self.selected_session
            .as_deref()
            .and_then(|id| self.session(id))
    }

    /// Sessions shown under the current folder filter, newest first.
    pub fn visible_sessions(&self) -> Vec<&SessionRow> {
        let mut rows: Vec<&SessionRow> = self
            .sessions
            .iter()
            .filter(|s| {
                self.selected_project
                    .as_deref()
                    .is_none_or(|p| s.project_id == p)
            })
            .collect();
        rows.sort_by(|a, b| b.updated_ms.total_cmp(&a.updated_ms));
        rows
    }

    pub fn demo() -> Self {
        let now = now_ms();
        let min = 60_000.0;
        let hour = 60.0 * min;
        let day = 24.0 * hour;
        let project = |id: &str, label: &str| Project {
            id: id.into(),
            label: label.into(),
            directory: format!("/root/pcdemo/folders/{id}"),
            icon: None,
        };
        let session = |id: &str, title: &str, project: &str, age: f64| SessionRow {
            id: id.into(),
            title: title.into(),
            project_id: project.into(),
            updated_ms: now - age,
            sandboxed: false,
            branch: None,
            needs_input: None,
            working: false,
            turn_started_ms: None,
        };
        let mut sessions = vec![
            session(
                "s1",
                "Add retry with backoff to the billing client",
                "demo-repo",
                17.0 * min,
            ),
            session(
                "s2",
                "Why does the settings test fail?",
                "demo-repo",
                17.0 * min - 1.0,
            ),
            session(
                "s3",
                "Fix the dark logo on the dark theme",
                "night-shift",
                2.0 * hour,
            ),
            session(
                "s4",
                "Pick a header for the pricing page",
                "acme-web",
                3.0 * hour,
            ),
            session(
                "s5",
                "Plan the docs restructure",
                "chamber-mono",
                20.0 * hour,
            ),
            session(
                "s6",
                "Invoices with a zero total fail to charge. Find why and fix it.",
                "demo-repo",
                62.0 * day,
            ),
            session("s7", "Is the release ready?", "demo-repo", 63.0 * day),
        ];
        sessions[1].branch = Some("feature/session-sidebar-branch-labels".into());
        sessions[1].updated_ms = now - 17.0 * min + 1.0;
        sessions[0].updated_ms = now - 17.0 * min + 2.0;
        sessions[2].sandboxed = true;
        Self {
            projects: vec![
                project("demo-repo", "demo-repo"),
                project("acme-web", "Acme Web"),
                project("chamber-mono", "Chamber Mono"),
                project("dotfiles", "Dotfiles"),
                project("night-shift", "Night Shift"),
            ],
            sessions,
            selected_session: Some("s2".into()),
            selected_project: None,
            server_label: "This server".into(),
            needing_input: Vec::new(),
        }
    }
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64()
        * 1000.0
}

/// `formatSessionCompactDateLabel` (components/session/sidebar/utils.ts).
pub fn compact_age(updated_ms: f64, now_ms: f64) -> String {
    let diff = (now_ms - updated_ms).max(0.0);
    let minute = 60_000.0;
    let hour = 60.0 * minute;
    let day = 24.0 * hour;
    let week = 7.0 * day;
    let month = 30.0 * day;
    let year = 365.0 * day;
    let n = |unit: f64| (diff / unit).floor() as u64;
    if diff < hour {
        format!("{}m", n(minute).max(1))
    } else if diff < day {
        format!("{}h", n(hour))
    } else if diff < week {
        format!("{}d ago", n(day))
    } else if diff < 5.0 * week {
        format!("{}w ago", n(week))
    } else if diff < year {
        format!("{}mo", n(month))
    } else {
        format!("{}y ago", n(year))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_age_matches_ts() {
        let m = 60_000.0;
        assert_eq!(compact_age(1000.0, 1000.0), "1m");
        assert_eq!(compact_age(0.0, 17.0 * m), "17m");
        assert_eq!(compact_age(0.0, 125.0 * m), "2h");
        assert_eq!(compact_age(0.0, 3.0 * 1440.0 * m), "3d ago");
        assert_eq!(compact_age(0.0, 14.0 * 1440.0 * m), "2w ago");
        assert_eq!(compact_age(0.0, 62.0 * 1440.0 * m), "2mo");
        assert_eq!(compact_age(0.0, 400.0 * 1440.0 * m), "1y ago");
        assert_eq!(compact_age(5.0, 0.0), "1m");
    }

    #[test]
    fn folder_filter_and_order() {
        let mut m = ShellModel::demo();
        assert_eq!(m.visible_sessions()[0].id, "s1");
        m.selected_project = Some("acme-web".into());
        let ids: Vec<_> = m.visible_sessions().iter().map(|s| s.id.clone()).collect();
        assert_eq!(ids, ["s4"]);
    }
}

#[cfg(test)]
mod title_tests {
    use super::display_title;

    #[test]
    fn display_title_follows_get_session_display_title() {
        assert_eq!(display_title(Some("  Fix it "), Some(0)), "Fix it");
        assert_eq!(display_title(Some("   "), Some(0)), "Awaiting first prompt");
        assert_eq!(display_title(None, Some(3)), "Untitled session");
        assert_eq!(display_title(None, None), "Untitled session");
    }
}
