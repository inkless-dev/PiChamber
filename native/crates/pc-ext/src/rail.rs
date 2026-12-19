//! The context rail's extension panels: `lib/surfaces/panels.ts`
//! (`buildRailPanels`, `reorderRailGroup`, rail ids) and
//! `components/extensions/railPanels.ts` (`showingRailPanel`).
//!
//! Pure: the rail and the digit shortcut both build their list here, so a
//! digit opens what the rail shows.

use std::collections::{HashMap, HashSet};

use crate::icons::{FALLBACK_PANEL_ICON, resolve_panel_icon};
use crate::surface::{ExtensionPanel, PanelAttention};

/// The tab mode every rail panel opens in.
pub const EXTENSION_PANEL_MODE: &str = "extension-panel";
/// Extension items the rail shows; the rest are listed in the Extensions panel.
pub const MAX_EXTENSION_RAIL_ITEMS: usize = 4;

/// `ext:<panelId>`.
pub fn extension_rail_id(panel_id: &str) -> String {
    format!("ext:{panel_id}")
}

/// `plugin:<pluginId>/<panelId>`.
pub fn native_rail_id(plugin_id: &str, panel_id: &str) -> String {
    format!("plugin:{plugin_id}/{panel_id}")
}

/// Which panel a rail id (a tab's `targetPath`) names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RailPanelRef {
    Extension { panel_id: String },
    Native { plugin_id: String, panel_id: String },
}

impl RailPanelRef {
    pub fn panel_id(&self) -> &str {
        match self {
            Self::Extension { panel_id } | Self::Native { panel_id, .. } => panel_id,
        }
    }
}

/// `parseRailPanelId`.
pub fn parse_rail_panel_id(rail_id: Option<&str>) -> Option<RailPanelRef> {
    let rail_id = rail_id.filter(|id| !id.is_empty())?;
    if let Some(panel_id) = rail_id.strip_prefix("ext:") {
        return (!panel_id.is_empty()).then(|| RailPanelRef::Extension {
            panel_id: panel_id.to_owned(),
        });
    }
    let rest = rail_id.strip_prefix("plugin:")?;
    let slash = rest.find('/')?;
    if slash == 0 || slash == rest.len() - 1 {
        return None;
    }
    Some(RailPanelRef::Native {
        plugin_id: rest[..slash].to_owned(),
        panel_id: rest[slash + 1..].to_owned(),
    })
}

/// `isRailPanelId`.
pub fn is_rail_panel_id(value: &str) -> bool {
    parse_rail_panel_id(Some(value)).is_some()
}

/// One panel as the rail draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct RailPanelEntry {
    pub rail_id: String,
    pub label: String,
    pub icon: String,
    pub description: String,
    /// The panel's own short status, drawn beside its title.
    pub badge: Option<String>,
    /// Drawn as the rail badge.
    pub count: Option<u32>,
    pub attention: Option<PanelAttention>,
    pub native: bool,
    /// The session does not run it: an open tab keeps it on the rail, or it
    /// is hidden. Its action is Close (or Show on rail), never Hide.
    pub absent: bool,
}

/// A native plugin panel with its availability already worked out for the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeRailPanel {
    pub rail_id: String,
    pub label: String,
    pub icon: String,
    pub description: String,
    /// The session has content for it (Agents: a sub-agent call).
    pub available: bool,
}

/// The panel the context panel shows right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Showing {
    pub rail_id: String,
    pub label: Option<String>,
}

/// An open context-panel tab, for [`showing_rail_panel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextTab {
    pub id: String,
    pub mode: String,
    pub target_path: Option<String>,
    pub label: Option<String>,
}

/// `showingRailPanel`: the rail panel the folder's context panel shows right
/// now (open, on an extension-panel tab), the only tab that keeps a panel on
/// the rail.
pub fn showing_rail_panel(
    is_open: bool,
    tabs: &[ContextTab],
    active_tab_id: Option<&str>,
) -> Option<Showing> {
    if !is_open {
        return None;
    }
    let tab = tabs
        .iter()
        .find(|tab| Some(tab.id.as_str()) == active_tab_id)?;
    match &tab.target_path {
        Some(path) if tab.mode == EXTENSION_PANEL_MODE && !path.is_empty() => Some(Showing {
            rail_id: path.clone(),
            label: tab.label.clone(),
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BuildRailPanelsOptions<'a> {
    pub native: &'a [NativeRailPanel],
    /// The session's live panels, in the order the daemon reported them.
    pub live: &'a [ExtensionPanel],
    pub rail_order: &'a [String],
    pub hidden: &'a [String],
    /// The panel the context panel shows right now keeps its rail item even
    /// when hidden or absent. Other tabs pin nothing: tabs are kept per
    /// folder, so a panel opened in one session would otherwise follow you
    /// into every other session of the folder.
    pub showing: Option<&'a Showing>,
}

/// `RailPanels`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RailPanels {
    /// On the rail: native panels and at most [`MAX_EXTENSION_RAIL_ITEMS`]
    /// extension panels, in rail order.
    pub rail: Vec<RailPanelEntry>,
    /// Hidden (native or extension) or over the limit: listed in the
    /// Extensions panel only.
    pub overflow: Vec<RailPanelEntry>,
    /// Hidden panels this session does not run, listed in the Extensions
    /// panel so Show on rail is reachable from any session. Unlike
    /// `overflow`, they do not put the Extensions item on the rail.
    pub hidden_elsewhere: Vec<RailPanelEntry>,
}

impl RailPanels {
    /// The attention dot the Extensions rail item carries for hidden panels.
    pub fn overflow_attention(&self) -> Option<PanelAttention> {
        if self
            .overflow
            .iter()
            .any(|p| p.attention == Some(PanelAttention::Error))
        {
            Some(PanelAttention::Error)
        } else if self
            .overflow
            .iter()
            .any(|p| p.attention == Some(PanelAttention::Warning))
        {
            Some(PanelAttention::Warning)
        } else {
            None
        }
    }
}

/// Stable: unplaced entries keep their own order after the placed ones.
fn order_by_rail(entries: Vec<RailPanelEntry>, rail_order: &[String]) -> Vec<RailPanelEntry> {
    let mut position: HashMap<&str, usize> = HashMap::new();
    for (index, id) in rail_order.iter().enumerate() {
        position.entry(id.as_str()).or_insert(index);
    }
    let mut keyed: Vec<(usize, Option<usize>, RailPanelEntry)> = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| (index, position.get(entry.rail_id.as_str()).copied(), entry))
        .collect();
    keyed.sort_by(|a, b| match (a.1, b.1) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.0.cmp(&b.0),
    });
    keyed.into_iter().map(|(_, _, entry)| entry).collect()
}

/// `buildRailPanels`.
pub fn build_rail_panels(options: &BuildRailPanelsOptions<'_>) -> RailPanels {
    let hidden: Vec<&str> = {
        let mut seen = HashSet::new();
        options
            .hidden
            .iter()
            .map(String::as_str)
            .filter(|id| seen.insert(*id))
            .collect()
    };
    let is_hidden = |id: &str| hidden.contains(&id);
    let showing_id = options.showing.map(|s| s.rail_id.as_str());

    let mut listed: HashSet<String> = HashSet::new();
    let mut native_shown = Vec::new();
    let mut native_overflow = Vec::new();
    for panel in options.native {
        let pinned = showing_id == Some(panel.rail_id.as_str());
        if !panel.available && !pinned {
            continue;
        }
        listed.insert(panel.rail_id.clone());
        let entry = RailPanelEntry {
            rail_id: panel.rail_id.clone(),
            label: panel.label.clone(),
            icon: panel.icon.clone(),
            description: if panel.available {
                panel.description.clone()
            } else {
                "Not running in this session".to_owned()
            },
            badge: None,
            count: None,
            attention: None,
            native: true,
            absent: !panel.available,
        };
        // Native panels can be hidden too; they never count toward the limit.
        if is_hidden(&panel.rail_id) && !pinned {
            native_overflow.push(entry);
        } else {
            native_shown.push(entry);
        }
    }

    let mut extension_entries: Vec<RailPanelEntry> = options
        .live
        .iter()
        .map(|panel| RailPanelEntry {
            rail_id: extension_rail_id(&panel.id),
            label: panel.title.clone(),
            icon: resolve_panel_icon(panel.icon.as_deref()).to_owned(),
            description: panel
                .badge
                .clone()
                .unwrap_or_else(|| "Extension panel".to_owned()),
            badge: panel.badge.clone(),
            count: panel.count,
            attention: panel.attention,
            native: false,
            absent: false,
        })
        .collect();
    // The panel showing now stays on the rail even when this session does not
    // have it (removed, or opened in another session of the folder).
    if let Some(showing) = options.showing
        && let Some(RailPanelRef::Extension { panel_id }) =
            parse_rail_panel_id(Some(&showing.rail_id))
        && !extension_entries
            .iter()
            .any(|e| e.rail_id == showing.rail_id)
    {
        extension_entries.push(RailPanelEntry {
            rail_id: showing.rail_id.clone(),
            label: showing.label.clone().unwrap_or(panel_id),
            icon: FALLBACK_PANEL_ICON.to_owned(),
            description: "Not running in this session".to_owned(),
            badge: None,
            count: None,
            attention: None,
            native: false,
            absent: true,
        });
    }
    for entry in &extension_entries {
        listed.insert(entry.rail_id.clone());
    }

    let ordered = order_by_rail(extension_entries, options.rail_order);
    let mut shown: Vec<RailPanelEntry> = Vec::new();
    let mut overflow = native_overflow;
    for entry in ordered {
        // The panel showing now keeps its item even when hidden or over the
        // limit, so the open panel always has a rail item.
        let pinned = showing_id == Some(entry.rail_id.as_str());
        if !pinned && (is_hidden(&entry.rail_id) || shown.len() >= MAX_EXTENSION_RAIL_ITEMS) {
            overflow.push(entry);
        } else {
            shown.push(entry);
        }
    }

    let native_by_id: HashMap<&str, &NativeRailPanel> = options
        .native
        .iter()
        .map(|p| (p.rail_id.as_str(), p))
        .collect();
    let mut hidden_elsewhere = Vec::new();
    for rail_id in &hidden {
        let Some(reference) = parse_rail_panel_id(Some(rail_id)) else {
            continue;
        };
        if listed.contains(*rail_id) {
            continue;
        }
        let native_panel = native_by_id.get(rail_id);
        // A native panel no installed plugin ships has nothing to bring back.
        if matches!(reference, RailPanelRef::Native { .. }) && native_panel.is_none() {
            continue;
        }
        hidden_elsewhere.push(RailPanelEntry {
            rail_id: (*rail_id).to_owned(),
            label: native_panel
                .map_or_else(|| reference.panel_id().to_owned(), |p| p.label.clone()),
            icon: native_panel.map_or_else(|| FALLBACK_PANEL_ICON.to_owned(), |p| p.icon.clone()),
            description: "Not running in this session".to_owned(),
            badge: None,
            count: None,
            attention: None,
            native: matches!(reference, RailPanelRef::Native { .. }),
            absent: true,
        });
    }

    // Native and extension panels share one order, so either can be dragged
    // above the other.
    let mut rail = native_shown;
    rail.extend(shown);
    RailPanels {
        rail: order_by_rail(rail, options.rail_order),
        overflow,
        hidden_elsewhere,
    }
}

/// `reorderRailGroup`: a rail order after dragging `active_id` onto
/// `over_id` within one group (the built-ins, or the panels). The group's ids
/// fill the slots the group already held in the saved order, so every other
/// id, an absent panel included, keeps its exact place; group ids the order
/// did not have yet go last. `None` when nothing moves.
pub fn reorder_rail_group(
    rail_order: &[String],
    group_ids: &[String],
    active_id: &str,
    over_id: &str,
) -> Option<Vec<String>> {
    let from = group_ids.iter().position(|id| id == active_id)?;
    let to = group_ids.iter().position(|id| id == over_id)?;
    if from == to {
        return None;
    }
    let mut moved: Vec<String> = group_ids.to_vec();
    let item = moved.remove(from);
    moved.insert(to, item);
    let group: HashSet<&str> = group_ids.iter().map(String::as_str).collect();
    let mut next = 0;
    let mut placed: Vec<String> = rail_order
        .iter()
        .map(|id| {
            if group.contains(id.as_str()) {
                let slot = moved.get(next).cloned().unwrap_or_else(|| id.clone());
                next += 1;
                slot
            } else {
                id.clone()
            }
        })
        .collect();
    placed.extend(moved.iter().skip(next).cloned());
    Some(placed)
}

#[cfg(test)]
#[path = "rail_tests.rs"]
mod tests;
