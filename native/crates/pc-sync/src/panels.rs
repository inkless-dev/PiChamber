//! Live extension panels: `reduceExtensionPanel` and
//! `extensionPanelsFromSnapshot` in `reducers/extensionReducers.ts`.
//!
//! The stored value is the wire [`PanelPayload`]. React parses it with
//! `parseExtensionPanel` before storing; the block model that parse builds
//! lives in pc-ext, so pc-sync applies only the parse's *admission* rules
//! (a valid id and a non-blank title) and the `keepBody` / `keepHtml` /
//! `removed` merge on the payload, and pc-ext parses the stored payloads
//! when a view reads them.

use pc_protocol::extension::{PanelBody, PanelPayload};
use pc_protocol::payloads::PanelEventPayload;

use crate::ordered::OrderedMap;

/// `EXTENSION_PANEL_ID_PATTERN`: `^[a-z0-9][a-z0-9-]{0,39}$`.
fn is_panel_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    let lower_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    !bytes.is_empty()
        && bytes.len() <= 40
        && lower_alnum(bytes[0])
        && bytes[1..].iter().all(|b| lower_alnum(*b) || *b == b'-')
}

/// JS `\s` (what `trim` strips).
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Whether `parseExtensionPanel` accepts the panel at all: a valid id and a
/// title with something left after trimming.
pub fn is_admissible(panel: &PanelPayload) -> bool {
    is_panel_id(&panel.id) && panel.title.chars().any(|c| !is_js_space(c))
}

/// A page the panel draws itself (`body.html`; empty counts as none).
fn page(panel: &PanelPayload) -> Option<&str> {
    panel
        .body
        .as_ref()
        .and_then(|b| b.html.as_deref())
        .filter(|h| !h.is_empty())
}

/// `extensionPanelsFromSnapshot`: a snapshot's list (even empty) is the whole
/// set. Entries parse would refuse are dropped; a repeated id keeps its first
/// position and the last content.
pub fn panels_from_snapshot(list: &[PanelPayload]) -> OrderedMap<PanelPayload> {
    list.iter()
        .filter(|p| is_admissible(p))
        .map(|p| (p.id.clone(), p.clone()))
        .collect()
}

/// `reduceExtensionPanel`: one `extension.panel` event. Returns whether the
/// set changed.
///
/// - `removed: true` with an `id`: the panel goes.
/// - `keepBody` (header only): the body this client has stays; without a
///   previous panel the header stands alone.
/// - `keepHtml` (new `data` only): the page this client has stays, with no
///   blocks. Without the page (this client missed it) the event is dropped
///   and the next snapshot fixes it.
/// - otherwise the whole panel is replaced.
pub fn reduce_panel_event(
    panels: &mut OrderedMap<PanelPayload>,
    payload: &PanelEventPayload,
) -> bool {
    if payload.removed == Some(true) {
        return match payload.id.as_deref() {
            Some(id) => panels.remove(id).is_some(),
            None => false,
        };
    }
    let Some(parsed) = payload.panel.as_ref().filter(|p| is_admissible(p)) else {
        return false;
    };
    let previous = panels.get(&parsed.id);
    let mut panel = parsed.clone();
    if payload.keep_body == Some(true)
        && let Some(previous) = previous
    {
        // A header-only event carries no page or data of its own worth
        // keeping over the ones this client has.
        let own = panel.body.take().unwrap_or_default();
        let kept = previous.body.clone().unwrap_or_default();
        panel.body = Some(PanelBody {
            blocks: kept.blocks,
            html: if page(previous).is_some() {
                kept.html
            } else {
                own.html
            },
            data: kept.data.or(own.data),
        });
    } else if payload.keep_html == Some(true) {
        let Some(html) = previous.and_then(page).map(str::to_owned) else {
            return false;
        };
        let own = panel.body.take().unwrap_or_default();
        panel.body = Some(PanelBody {
            blocks: None,
            html: Some(html),
            data: own.data,
        });
    }
    if panels.get(&panel.id) == Some(&panel) {
        return false;
    }
    panels.insert(panel.id.clone(), panel);
    true
}
