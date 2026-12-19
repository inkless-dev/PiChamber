//! View-state rules that live beside the projection: the activity rail's
//! open/closed state machine (`turnActivityDisclosure.ts` and the
//! `TurnItem.tsx` layout effect), long-rail windowing
//! (`turnActivityModel.ts`), history folding (`foldHistoryTurns.ts`) and the
//! expanded-tool cache (`chatToolExpansion.ts`).

use std::collections::{HashMap, HashSet, VecDeque};

use crate::activity::{ActivityKind, ActivityRecord};

/// Inputs of [`resolve_disclosure`] (`TurnActivityDisclosureInput`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisclosureInput {
    pub expanded: bool,
    pub user_toggled: bool,
    pub auto_collapsed: bool,
    pub has_activity: bool,
    pub live: bool,
    pub has_final_text: bool,
    pub previous_had_final_text: bool,
    pub has_new_activity: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisclosureOutput {
    pub expanded: bool,
    pub auto_collapsed: bool,
    pub reset_user_toggle: bool,
}

/// `resolveTurnActivityDisclosure`.
pub fn resolve_disclosure(i: DisclosureInput) -> DisclosureOutput {
    let keep = DisclosureOutput {
        expanded: i.expanded,
        auto_collapsed: i.auto_collapsed,
        reset_user_toggle: false,
    };
    if !i.has_activity {
        return keep;
    }
    if i.live && i.has_final_text && !i.previous_had_final_text {
        return DisclosureOutput {
            expanded: false,
            auto_collapsed: true,
            reset_user_toggle: i.user_toggled,
        };
    }
    if i.user_toggled {
        return keep;
    }
    if i.has_new_activity && i.auto_collapsed {
        return DisclosureOutput {
            expanded: true,
            auto_collapsed: false,
            reset_user_toggle: false,
        };
    }
    if i.live && !i.has_final_text && !i.expanded {
        return DisclosureOutput {
            expanded: true,
            ..keep
        };
    }
    if i.live && i.has_final_text && i.expanded {
        return DisclosureOutput {
            expanded: false,
            auto_collapsed: true,
            reset_user_toggle: false,
        };
    }
    keep
}

/// What one turn's rail needs from the projection each update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailFacts {
    pub activity_count: usize,
    pub has_final_text: bool,
    /// The turn shows live working status.
    pub live: bool,
}

/// Per-turn rail state (`TurnItem`'s `isActivityExpanded` and refs). Keep
/// one per turn id in the view-state entity; it survives re-projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnDisclosure {
    expanded: bool,
    user_toggled: bool,
    auto_collapsed: bool,
    previous_count: usize,
    previous_had_final_text: bool,
}

impl TurnDisclosure {
    /// Initial state: open while live work has no final text yet.
    pub fn new(facts: RailFacts) -> Self {
        Self {
            expanded: facts.live && facts.activity_count > 0 && !facts.has_final_text,
            user_toggled: false,
            auto_collapsed: false,
            previous_count: facts.activity_count,
            previous_had_final_text: facts.has_final_text,
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// The user pressed the header.
    pub fn toggle(&mut self) {
        self.user_toggled = true;
        self.expanded = !self.expanded;
    }

    /// Apply a projection update (the layout effect). Returns true when the
    /// open state changed.
    pub fn observe(&mut self, facts: RailFacts) -> bool {
        let next = resolve_disclosure(DisclosureInput {
            expanded: self.expanded,
            user_toggled: self.user_toggled,
            auto_collapsed: self.auto_collapsed,
            has_activity: facts.activity_count > 0,
            live: facts.live,
            has_final_text: facts.has_final_text,
            previous_had_final_text: self.previous_had_final_text,
            has_new_activity: facts.activity_count > self.previous_count,
        });
        self.previous_count = facts.activity_count;
        self.previous_had_final_text = facts.has_final_text;
        self.auto_collapsed = next.auto_collapsed;
        if next.reset_user_toggle {
            self.user_toggled = false;
        }
        let changed = next.expanded != self.expanded;
        self.expanded = next.expanded;
        changed
    }
}

/// `INITIAL_VISIBLE_TOOL_COUNT`.
pub const INITIAL_VISIBLE_TOOL_COUNT: usize = 40;
/// `ACTIVITY_LOAD_BATCH_SIZE`.
pub const ACTIVITY_LOAD_BATCH_SIZE: usize = 40;

/// `getVisibleTurnActivity`: keep the newest `visible_tools` tools and the
/// rows after the first of them. Returns (first visible index, hidden tools).
pub fn visible_activity(activities: &[ActivityRecord], visible_tools: usize) -> (usize, usize) {
    let tools = activities
        .iter()
        .filter(|a| a.kind == ActivityKind::Tool)
        .count();
    let hidden = tools.saturating_sub(visible_tools);
    if hidden == 0 {
        return (0, 0);
    }
    let mut remaining = hidden;
    let mut first = 0;
    for (index, activity) in activities.iter().enumerate() {
        if activity.kind != ActivityKind::Tool {
            continue;
        }
        remaining -= 1;
        first = index + 1;
        if remaining == 0 {
            break;
        }
    }
    (first, hidden)
}

/// `HISTORY_FOLD_KEEP_RECENT`.
pub const HISTORY_FOLD_KEEP_RECENT: usize = 2;
/// `HISTORY_FOLD_REVEAL_BATCH`.
pub const HISTORY_FOLD_REVEAL_BATCH: usize = 2;
/// `HISTORY_GATE_ESTIMATED_SIZE` (px).
pub const HISTORY_GATE_ESTIMATED_SIZE: f32 = 72.0;

/// `shouldFoldHistoryTurn`.
pub fn should_fold_history_turn(
    ordinal: usize,
    history_turns: usize,
    revealed_older: usize,
) -> bool {
    let visible = HISTORY_FOLD_KEEP_RECENT + revealed_older;
    history_turns > visible && ordinal < history_turns - visible
}

/// `revealedCountForTurn`.
pub fn revealed_count_for_turn(ordinal: usize, history_turns: usize) -> usize {
    history_turns.saturating_sub(HISTORY_FOLD_KEEP_RECENT + ordinal)
}

/// `nextRevealedOlderCount`.
pub fn next_revealed_older_count(revealed_older: usize, folded: usize) -> usize {
    revealed_older + folded.min(HISTORY_FOLD_REVEAL_BATCH)
}

/// `INITIAL_ASSISTANT_MESSAGE_COUNT` / `ASSISTANT_MESSAGE_REVEAL_BATCH`.
pub const INITIAL_ASSISTANT_MESSAGE_COUNT: usize = 32;
pub const ASSISTANT_MESSAGE_REVEAL_BATCH: usize = 32;

/// `EXPANDED_TOOLS_CACHE_MAX`.
pub const EXPANDED_TOOLS_CACHE_MAX: usize = 4000;

/// Which tool rows are expanded, per message, bounded like
/// `expandedToolsStateCache` (oldest message evicted first).
#[derive(Debug, Clone, Default)]
pub struct ExpandedTools {
    by_message: HashMap<String, HashSet<String>>,
    order: VecDeque<String>,
}

impl ExpandedTools {
    pub fn read(&self, message_id: &str) -> HashSet<String> {
        self.by_message.get(message_id).cloned().unwrap_or_default()
    }

    pub fn write(&mut self, message_id: &str, value: HashSet<String>) {
        if !self.by_message.contains_key(message_id) {
            if self.by_message.len() >= EXPANDED_TOOLS_CACHE_MAX
                && let Some(oldest) = self.order.pop_front()
            {
                self.by_message.remove(&oldest);
            }
            self.order.push_back(message_id.to_owned());
        }
        self.by_message.insert(message_id.to_owned(), value);
    }

    pub fn len(&self) -> usize {
        self.by_message.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_message.is_empty()
    }
}
