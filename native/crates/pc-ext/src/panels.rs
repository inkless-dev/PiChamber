//! A session's live extension panels and how they open: `panelState.ts`
//! (selection), `ExtensionPanelSurface.tsx` (what a panel tab shows),
//! `ExtensionPanelOpener.tsx` and the open rules of `ExtensionToolView.tsx`.
//!
//! The reducer rules (`reduceExtensionPanel`, `extensionPanelsFromSnapshot`:
//! `keepBody`, `keepHtml`, `removed`, snapshot replacement) live in pc-sync,
//! which keeps the wire panels in `Transcript::extensions().panels`.
//! [`PanelStore`] parses those (`parseExtensionPanel`) into the block model
//! views draw. Build one with [`PanelStore::from_payloads`] from the
//! transcript's panels when its `version` moves, or keep one and feed it
//! events with [`PanelStore::apply_event`] / [`PanelStore::apply_snapshot`]
//! (the same pc-sync reducer underneath).

use std::collections::BTreeMap;

use pc_protocol::extension::PanelPayload;
use pc_protocol::payloads::PanelEventPayload;
use pc_sync::OrderedMap;

use crate::blocks::{Item, find_item};
use crate::rail::extension_rail_id;
use crate::surface::{ExtensionPanel, ExtensionToolView, parse_panel};

/// A session's live panels, in the order the daemon reported them (a
/// `Map`'s insertion order: an update keeps its place, a new panel goes last).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelStore {
    raw: OrderedMap<PanelPayload>,
    panels: Vec<ExtensionPanel>,
}

impl PanelStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// The parsed view of pc-sync's stored panels.
    pub fn from_payloads(raw: &OrderedMap<PanelPayload>) -> Self {
        let mut store = Self {
            raw: raw.clone(),
            panels: Vec::new(),
        };
        store.reparse();
        store
    }

    pub fn panels(&self) -> &[ExtensionPanel] {
        &self.panels
    }

    pub fn get(&self, id: &str) -> Option<&ExtensionPanel> {
        self.panels.iter().find(|p| p.id == id)
    }

    pub fn has(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.panels.is_empty()
    }

    fn reparse(&mut self) -> bool {
        let next: Vec<ExtensionPanel> = self.raw.values().filter_map(parse_panel).collect();
        let changed = next != self.panels;
        self.panels = next;
        changed
    }

    /// `extensionPanelsFromSnapshot`: a snapshot's panel list (even empty)
    /// is the whole set; `None` (no field: an older server) leaves the
    /// panels as they are. Returns whether anything changed.
    pub fn apply_snapshot(&mut self, list: Option<&[PanelPayload]>) -> bool {
        let Some(list) = list else { return false };
        self.raw = pc_sync::panels_from_snapshot(list);
        self.reparse()
    }

    /// `reduceExtensionPanel`: one `extension.panel` event (pc-sync's
    /// reducer). Returns whether the parsed panels changed.
    pub fn apply_event(&mut self, payload: &PanelEventPayload) -> bool {
        pc_sync::reduce_panel_event(&mut self.raw, payload) && self.reparse()
    }
}

// ----------------------------------------------------------- selection

/// Which row each panel shows on its own (`usePanelSelection`), per session
/// and rail id. Absent lists the panel. Not persisted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PanelSelection {
    selected: BTreeMap<(String, String), String>,
}

impl PanelSelection {
    pub fn new() -> Self {
        Self::default()
    }

    /// `useSelectedPanelItem`.
    pub fn get(&self, session_id: &str, rail_id: &str) -> Option<&str> {
        self.selected
            .get(&(session_id.to_owned(), rail_id.to_owned()))
            .map(String::as_str)
    }

    /// `select`: `None` goes back to the list. Returns whether it changed.
    pub fn select(&mut self, session_id: &str, rail_id: &str, item_id: Option<&str>) -> bool {
        let key = (session_id.to_owned(), rail_id.to_owned());
        let item_id = item_id.filter(|i| !i.is_empty());
        if self.selected.get(&key).map(String::as_str) == item_id {
            return false;
        }
        match item_id {
            Some(item) => {
                self.selected.insert(key, item.to_owned());
            }
            None => {
                self.selected.remove(&key);
            }
        }
        true
    }

    /// Forget a session's selections (it was closed or deleted).
    pub fn clear_session(&mut self, session_id: &str) {
        self.selected
            .retain(|(session, _), _| session != session_id);
    }
}

// -------------------------------------------------------------- surface

/// "Not running in this session" empty state.
pub const ABSENT_TITLE: &str = "Not running in this session";
pub const ABSENT_BODY: &str = "It shows here when its extension opens it in this session.";
/// A panel with no blocks yet.
pub const EMPTY_TEXT: &str = "Nothing to show yet";

/// What a panel tab or sheet shows (`ExtensionPanelSurface`).
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceView<'a> {
    /// The session is not loaded yet: panels are unknown, not absent.
    Nothing,
    /// The loaded session does not have the panel. Offer Close where the
    /// surface can close.
    Absent,
    /// The panel's own page in a sandboxed frame (`layout: fill`). With a
    /// row open (`selected`) the Back bar sits over the page and takes it
    /// back to its list (`select(None)`), and the page reads the row as
    /// `pichamber.item`.
    Page {
        panel: &'a ExtensionPanel,
        selected: Option<&'a str>,
        /// The badge line above the page (phone sheet, list state only).
        badge: Option<&'a str>,
    },
    /// One row on its own, under a Back bar. A row that went away (or never
    /// existed) shows the list instead.
    ItemDetail {
        panel: &'a ExtensionPanel,
        item: &'a Item,
    },
    /// The panel's blocks; [`EMPTY_TEXT`] when there are none. Pressing a
    /// row selects it.
    List {
        panel: &'a ExtensionPanel,
        /// The badge line above the list (phone sheet only).
        badge: Option<&'a str>,
    },
}

/// `ExtensionPanelSurface`'s decision. `show_badge` is true on the phone
/// sheet, whose title is the panel title alone; a desktop tab draws the badge
/// in its header instead.
pub fn resolve_surface<'a>(
    panel: Option<&'a ExtensionPanel>,
    session_loaded: bool,
    selected: Option<&'a str>,
    show_badge: bool,
) -> SurfaceView<'a> {
    let Some(panel) = panel else {
        return if session_loaded {
            SurfaceView::Absent
        } else {
            SurfaceView::Nothing
        };
    };
    let selected = selected.filter(|s| !s.is_empty());
    let badge = if show_badge {
        panel.badge.as_deref()
    } else {
        None
    };
    if panel.html.is_some() {
        return SurfaceView::Page {
            panel,
            selected,
            badge: if selected.is_none() { badge } else { None },
        };
    }
    if let Some(item) = selected.and_then(|id| find_item(&panel.blocks, id)) {
        return SurfaceView::ItemDetail { panel, item };
    }
    SurfaceView::List { panel, badge }
}

/// What a page's `pichamber.open(panel, item)` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageOpen {
    /// Its own panel: select the row (`None` goes back to the list).
    SelectHere(Option<String>),
    /// Another panel the session has running.
    Open {
        panel: String,
        item: Option<String>,
    },
    Ignore,
}

/// The page's `onOpenPanel` routing (panel surface). `opener_available` is
/// [`can_open_panels`]; `target_live` is whether the session has `target`.
pub fn route_page_open(
    own_panel: &str,
    target: &str,
    item: Option<&str>,
    opener_available: bool,
    target_live: bool,
) -> PageOpen {
    if target == own_panel {
        return PageOpen::SelectHere(item.map(str::to_owned));
    }
    if opener_available && target_live {
        return PageOpen::Open {
            panel: target.to_owned(),
            item: item.map(str::to_owned),
        };
    }
    PageOpen::Ignore
}

// --------------------------------------------------------------- opener

/// Whether this surface can open panels at all (`ExtensionPanelOpenerProvider`
/// `canOpen`): a session, and either a phone sheet or a folder for a tab.
pub fn can_open_panels(session_id: Option<&str>, directory: Option<&str>, is_mobile: bool) -> bool {
    session_id.is_some_and(|s| !s.is_empty())
        && (is_mobile || directory.is_some_and(|d| !d.is_empty()))
}

/// Where an opened panel appears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenPanelPlan {
    /// Phones have no context panel: draw the panel in a sheet titled
    /// `title` (the live panel's title, else its id).
    Sheet { panel_id: String, title: String },
    /// Desktop: open (not toggle) a context-panel rail tab.
    ContextTab {
        directory: String,
        rail_id: String,
        /// The tab's label: the live panel's title, else its id.
        label: String,
    },
}

/// `ExtensionPanelOpenerProvider.open`: remember which row the panel shows
/// (even when it ends up not opening, as in React), then say where it opens.
/// `panel_title` is the live panel's title, when the session has it.
pub fn plan_open_panel(
    selection: &mut PanelSelection,
    session_id: Option<&str>,
    directory: Option<&str>,
    is_mobile: bool,
    panel_id: &str,
    item_id: Option<&str>,
    panel_title: Option<&str>,
) -> Option<OpenPanelPlan> {
    let session_id = session_id.filter(|s| !s.is_empty())?;
    let rail_id = extension_rail_id(panel_id);
    selection.select(session_id, &rail_id, item_id);
    let title = panel_title.unwrap_or(panel_id).to_owned();
    if is_mobile {
        return Some(OpenPanelPlan::Sheet {
            panel_id: panel_id.to_owned(),
            title,
        });
    }
    let directory = directory.filter(|d| !d.is_empty())?;
    Some(OpenPanelPlan::ContextTab {
        directory: directory.to_owned(),
        rail_id,
        label: title,
    })
}

/// `ExtensionToolView`'s "Open in panel" header link: `(panel, item)` when
/// the view names a panel the session has live, an opener exists and this is
/// not a phone (its rows open the sheet instead). Saved tool views outlive
/// panels, so the link shows only while the session has it.
pub fn tool_view_header_link(
    view: &ExtensionToolView,
    opener_available: bool,
    panel_live: bool,
    is_mobile: bool,
) -> Option<(&str, Option<&str>)> {
    let panel = view.panel.as_deref()?;
    (opener_available && panel_live && !is_mobile).then_some((panel, view.item.as_deref()))
}

/// A tool view's rows: pressing one opens the panel at that row, when the
/// view names a panel the session has live and an opener exists. `None`
/// leaves rows as plain (rows with a detail view of their own stay
/// pressable only through the block's default rule, [`Item::has_detail`]).
pub fn tool_view_row_panel(
    view: &ExtensionToolView,
    opener_available: bool,
    panel_live: bool,
) -> Option<&str> {
    let panel = view.panel.as_deref()?;
    (opener_available && panel_live).then_some(panel)
}

/// A page tool view's `pichamber.open(target, item)`: allowed for any panel
/// the session has running.
pub fn tool_view_page_open(
    target: &str,
    item: Option<&str>,
    opener_available: bool,
    target_live: bool,
) -> Option<(String, Option<String>)> {
    (opener_available && target_live).then(|| (target.to_owned(), item.map(str::to_owned)))
}

#[cfg(test)]
#[path = "panels_tests.rs"]
mod tests;
