//! Folder cycling (`lib/folderCycle.ts`). Ctrl+Shift+F moves the sidebar to the next folder,
//! as a click on it would, and opens that folder's newest session (a draft when it has none).
//! Ctrl+Shift+D moves an open draft to the next folder in its picker's order.

use gpui_kit::Context;

use crate::shell::Shell;

/// `getNextCycleId`: the id after `current`, wrapping; an unknown current starts at the first.
/// `None` when there is nothing to cycle (fewer than two).
pub fn next_id<'a>(ids: &[&'a str], current: Option<&str>) -> Option<&'a str> {
    if ids.len() <= 1 {
        return None;
    }
    let next = current
        .and_then(|c| ids.iter().position(|id| *id == c))
        .map_or(0, |i| (i + 1) % ids.len());
    Some(ids[next])
}

impl Shell {
    /// `cycleSessionFolder(1)`: `true` when it acted.
    pub fn cycle_session_folder(&mut self, cx: &mut Context<Self>) -> bool {
        let ids: Vec<&str> = self.model.projects.iter().map(|p| p.id.as_str()).collect();
        let current = self
            .model
            .selected_project
            .as_deref()
            .filter(|id| ids.contains(id))
            .or_else(|| self.model.selected().map(|s| s.project_id.as_str()));
        let Some(next) = next_id(&ids, current).map(str::to_string) else {
            return false;
        };
        let Some(directory) = self.model.project(&next).map(|p| p.directory.clone()) else {
            return false;
        };
        self.model.selected_project = Some(next.clone());
        let newest = self
            .model
            .sessions
            .iter()
            .filter(|s| s.project_id == next)
            .max_by(|a, b| a.updated_ms.total_cmp(&b.updated_ms))
            .map(|s| s.id.clone());
        match newest {
            Some(id) => self.select_session(id, cx),
            None => {
                // `openNewSessionDraft({ directoryOverride })`.
                if self.draft_open() {
                    self.choose_draft_folder(directory, cx);
                } else {
                    self.draft = Some(crate::draft::Draft::new(Some(&directory)));
                    if let Some(live) = self.live.as_mut() {
                        live.open_session(None);
                    }
                    self.model.selected_session = None;
                }
            }
        }
        cx.notify();
        true
    }

    /// `cycleDraftFolder`: only with a draft open; `true` when it acted.
    pub fn cycle_draft_folder(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.draft_open() {
            return false;
        }
        let options = self.draft_folder_options();
        let dirs: Vec<&str> = options.iter().map(|o| o.directory.as_str()).collect();
        let current = options
            .iter()
            .find(|o| o.selected)
            .map(|o| o.directory.as_str());
        let Some(next) = next_id(&dirs, current).map(str::to_string) else {
            return false;
        };
        // A project or one of its worktrees also moves the sidebar to that project.
        let owner = options
            .iter()
            .take_while(|o| o.directory != next)
            .chain(options.iter().find(|o| o.directory == next))
            .filter(|o| !o.worktree && o.project.is_some())
            .last()
            .and_then(|o| {
                self.model
                    .projects
                    .iter()
                    .find(|p| p.directory == o.directory)
                    .map(|p| p.id.clone())
            });
        let is_home = options
            .iter()
            .find(|o| o.directory == next)
            .is_some_and(|o| o.project.is_none());
        if !is_home && let Some(owner) = owner {
            self.model.selected_project = Some(owner);
        }
        self.choose_draft_folder(next, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_id_wraps_and_needs_two() {
        assert_eq!(next_id(&["a", "b", "c"], Some("b")), Some("c"));
        assert_eq!(next_id(&["a", "b", "c"], Some("c")), Some("a"));
        assert_eq!(next_id(&["a", "b"], Some("zz")), Some("a"));
        assert_eq!(next_id(&["a", "b"], None), Some("a"));
        assert_eq!(next_id(&["a"], Some("a")), None);
    }
}
