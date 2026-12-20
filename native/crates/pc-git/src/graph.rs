//! Commit-graph lane assignment. Ports `gitGraph.ts` (and its tests) from
//! `packages/ui/src/components/views/git`.
//!
//! [`assign_lanes`] takes a newest-first commit list and decides which
//! lane each commit sits on, plus the line segments to draw in its row.

use crate::model_history::GitLogEntry;

/// Lane colour tokens (CSS variables), cycled by lane index.
const LANE_COLORS: [&str; 8] = [
    "var(--chart-1)",
    "var(--chart-2)",
    "var(--chart-3)",
    "var(--chart-4)",
    "var(--chart-5)",
    "var(--syntax-keyword)",
    "var(--syntax-string)",
    "var(--status-info)",
];

fn lane_color(lane: usize) -> &'static str {
    LANE_COLORS[lane % LANE_COLORS.len()]
}

/// Kind of one line/curve in a commit row. Each segment covers the full
/// row height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorType {
    /// Straight vertical line; lane active but this row is not its commit.
    Passing,
    /// Straight vertical line for this commit's lane (incoming and outgoing).
    CommitLane,
    /// Line from the top to the dot only (branch head, no child above).
    TopStub,
    /// Line from the dot to the bottom only (nothing above).
    BottomStub,
    /// Bezier from the dot to the bottom of `to_lane` (new parent lane).
    BranchOut,
    /// Bezier from the top of `from_lane` to the dot (lane converges).
    MergeIn,
}

/// One visible line segment in a commit row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorSegment {
    pub from_lane: usize,
    pub to_lane: usize,
    /// CSS colour token such as `var(--chart-1)`.
    pub color: &'static str,
    pub kind: ConnectorType,
}

/// A commit with its lane and row connectors. Owns a clone of the input
/// entry, so the result does not borrow from the commit slice.
#[derive(Debug, Clone, PartialEq)]
pub struct LanedCommit {
    pub commit: GitLogEntry,
    pub lane: usize,
    /// CSS colour token such as `var(--chart-1)`.
    pub color: &'static str,
    /// All visible line segments in this row's height.
    pub connectors: Vec<ConnectorSegment>,
}

fn segment(from_lane: usize, to_lane: usize, kind: ConnectorType) -> ConnectorSegment {
    ConnectorSegment {
        from_lane,
        to_lane,
        color: lane_color(if kind == ConnectorType::MergeIn {
            from_lane
        } else {
            to_lane
        }),
        kind,
    }
}

fn index_of(lanes: &[Option<String>], hash: &str) -> Option<usize> {
    lanes.iter().position(|l| l.as_deref() == Some(hash))
}

fn first_free(lanes: &[Option<String>]) -> Option<usize> {
    lanes.iter().position(Option::is_none)
}

/// Assigns visual lanes to commits in newest-first order.
///
/// Greedy: `active_lanes[i]` holds the hash expected next on lane `i` (or
/// `None` if free). A commit takes the lane waiting for it, else the first
/// free lane; merge commits open lanes for extra parents.
pub fn assign_lanes(commits: &[GitLogEntry]) -> Vec<LanedCommit> {
    let mut active_lanes: Vec<Option<String>> = Vec::new();
    let mut result = Vec::with_capacity(commits.len());

    for commit in commits {
        let waiting_lanes: Vec<usize> = active_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.as_deref() == Some(commit.hash.as_str()))
            .map(|(i, _)| i)
            .collect();

        let assigned_lane = match waiting_lanes.first() {
            Some(&lane) => lane,
            None => match first_free(&active_lanes) {
                Some(free) => free,
                None => {
                    active_lanes.push(None);
                    active_lanes.len() - 1
                }
            },
        };

        let converging_lanes = waiting_lanes.get(1..).unwrap_or(&[]);
        let color = lane_color(assigned_lane);
        let has_incoming = active_lanes[assigned_lane].as_deref() == Some(commit.hash.as_str());
        let has_parent = !commit.parents.is_empty();

        active_lanes[assigned_lane] = commit.parents.first().cloned();

        let mut extra_parent_lanes: Vec<usize> = Vec::new();
        for parent_hash in commit.parents.iter().skip(1) {
            if let Some(existing) = index_of(&active_lanes, parent_hash) {
                extra_parent_lanes.push(existing);
                continue;
            }
            let new_lane = match first_free(&active_lanes) {
                Some(free) => {
                    active_lanes[free] = Some(parent_hash.clone());
                    free
                }
                None => {
                    active_lanes.push(Some(parent_hash.clone()));
                    active_lanes.len() - 1
                }
            };
            extra_parent_lanes.push(new_lane);
        }

        let mut connectors = Vec::new();

        match (has_incoming, has_parent) {
            (true, true) => {
                connectors.push(segment(
                    assigned_lane,
                    assigned_lane,
                    ConnectorType::CommitLane,
                ));
            }
            (true, false) => {
                connectors.push(segment(
                    assigned_lane,
                    assigned_lane,
                    ConnectorType::TopStub,
                ));
            }
            (false, true) => {
                connectors.push(segment(
                    assigned_lane,
                    assigned_lane,
                    ConnectorType::BottomStub,
                ));
            }
            // Orphan with no parent and no child: just the dot.
            (false, false) => {}
        }

        for &converging in converging_lanes {
            connectors.push(segment(converging, assigned_lane, ConnectorType::MergeIn));
            active_lanes[converging] = None;
        }

        for &extra in &extra_parent_lanes {
            connectors.push(segment(assigned_lane, extra, ConnectorType::BranchOut));
        }

        for (lane, hash) in active_lanes.iter().enumerate() {
            if hash.is_none() || lane == assigned_lane || extra_parent_lanes.contains(&lane) {
                continue;
            }
            connectors.push(segment(lane, lane, ConnectorType::Passing));
        }

        result.push(LanedCommit {
            commit: commit.clone(),
            lane: assigned_lane,
            color,
            connectors,
        });
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_commit(hash: &str, parents: &[&str]) -> GitLogEntry {
        GitLogEntry {
            hash: hash.to_string(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            date: "2024-01-01T00:00:00Z".to_string(),
            message: format!("commit {hash}"),
            refs: String::new(),
            body: String::new(),
            author_name: "Test".to_string(),
            author_email: "test@test.com".to_string(),
            files_changed: 0,
            insertions: 0,
            deletions: 0,
        }
    }

    fn find<'a>(result: &'a [LanedCommit], hash: &str) -> &'a LanedCommit {
        result
            .iter()
            .find(|r| r.commit.hash == hash)
            .expect("commit present in result")
    }

    fn count(r: &LanedCommit, kind: ConnectorType) -> usize {
        r.connectors.iter().filter(|c| c.kind == kind).count()
    }

    #[test]
    fn returns_empty_array_for_empty_input() {
        assert_eq!(assign_lanes(&[]), Vec::<LanedCommit>::new());
    }

    #[test]
    fn assigns_lane_0_to_all_commits_in_a_linear_history() {
        let commits = [
            make_commit("c", &["b"]),
            make_commit("b", &["a"]),
            make_commit("a", &[]),
        ];
        let result = assign_lanes(&commits);
        assert!(result.iter().all(|r| r.lane == 0));
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn assigns_a_color_to_every_commit() {
        let result = assign_lanes(&[make_commit("a", &[])]);
        assert!(!result[0].color.is_empty());
        assert!(result[0].color.contains("var(--"));
    }

    #[test]
    fn assigns_separate_lanes_to_two_diverging_branches() {
        let commits = [
            make_commit("c", &["a"]),
            make_commit("b", &["a"]),
            make_commit("a", &[]),
        ];
        let result = assign_lanes(&commits);
        let c_lane = find(&result, "c").lane;
        let b_lane = find(&result, "b").lane;
        assert_ne!(c_lane, b_lane);
        let a_lane = find(&result, "a").lane;
        assert!(a_lane <= c_lane.min(b_lane));
    }

    #[test]
    fn handles_a_merge_commit_2_parents() {
        let commits = [
            make_commit("m", &["b", "a"]),
            make_commit("b", &["base"]),
            make_commit("a", &["base"]),
            make_commit("base", &[]),
        ];
        let result = assign_lanes(&commits);
        assert_eq!(result.len(), 4);
        assert_eq!(find(&result, "base").lane, 0);
    }

    #[test]
    fn handles_an_octopus_merge_3_parents() {
        let commits = [
            make_commit("oct", &["p1", "p2", "p3"]),
            make_commit("p1", &["base"]),
            make_commit("p2", &["base"]),
            make_commit("p3", &["base"]),
            make_commit("base", &[]),
        ];
        let result = assign_lanes(&commits);
        assert_eq!(result.len(), 5);
    }

    #[test]
    fn root_commit_gets_a_top_stub_connector() {
        let commits = [make_commit("b", &["a"]), make_commit("a", &[])];
        let result = assign_lanes(&commits);
        assert!(
            find(&result, "a")
                .connectors
                .iter()
                .any(|c| c.kind == ConnectorType::TopStub)
        );
    }

    #[test]
    fn commit_with_both_parent_and_child_gets_a_commit_lane_connector() {
        let commits = [
            make_commit("c", &["b"]),
            make_commit("b", &["a"]),
            make_commit("a", &[]),
        ];
        let result = assign_lanes(&commits);
        assert!(
            find(&result, "b")
                .connectors
                .iter()
                .any(|c| c.kind == ConnectorType::CommitLane)
        );
    }

    #[test]
    fn merge_commit_produces_branch_out_connectors_for_extra_parents() {
        let commits = [
            make_commit("m", &["main", "feat"]),
            make_commit("main", &["base"]),
            make_commit("feat", &["base"]),
            make_commit("base", &[]),
        ];
        let result = assign_lanes(&commits);
        assert!(count(find(&result, "m"), ConnectorType::BranchOut) > 0);
    }

    #[test]
    fn converges_two_branches_cleanly_with_merge_in_connectors() {
        let commits = [
            make_commit("c", &["a"]),
            make_commit("b", &["a"]),
            make_commit("a", &["base"]),
            make_commit("base", &[]),
        ];
        let result = assign_lanes(&commits);
        assert!(count(find(&result, "a"), ConnectorType::MergeIn) > 0);
        assert_eq!(count(find(&result, "base"), ConnectorType::Passing), 0);
    }

    #[test]
    fn produces_passing_connectors_for_unrelated_active_lanes() {
        let commits = [
            make_commit("c", &["a"]),
            make_commit("b", &["a"]),
            make_commit("a", &[]),
        ];
        let result = assign_lanes(&commits);
        assert!(count(find(&result, "b"), ConnectorType::Passing) > 0);
    }

    #[test]
    fn produces_a_bottom_stub_connector_when_a_new_branch_starts() {
        let commits = [
            make_commit("c", &["a"]),
            make_commit("b", &["a"]),
            make_commit("a", &[]),
        ];
        let result = assign_lanes(&commits);
        assert!(
            find(&result, "c")
                .connectors
                .iter()
                .any(|c| c.kind == ConnectorType::BottomStub)
        );
    }
}
