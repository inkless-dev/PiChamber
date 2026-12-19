//! `knownIcon.ts` and `resolvePanelIcon`: which extension-supplied icon
//! names this build draws.
//!
//! The allow-list is the sprite's name set (`iconSpriteData`), the same set
//! `pc_ui::ICONS` is generated from. The crate cannot depend on `pc-ui`
//! (it pulls the UI framework), so the names are copied here; use
//! [`is_known_icon_in`] to check against `pc_ui::ICONS` directly instead.

use crate::icon_names::ICON_NAMES;

/// The icon a panel without a usable `icon` draws.
pub const FALLBACK_PANEL_ICON: &str = "puzzle";

/// `isKnownIcon`: a non-empty name the sprite has.
pub fn is_known_icon(name: Option<&str>) -> bool {
    name.is_some_and(|name| !name.is_empty() && ICON_NAMES.binary_search(&name).is_ok())
}

/// [`is_known_icon`] against the caller's own icon set.
pub fn is_known_icon_in(name: Option<&str>, has: impl Fn(&str) -> bool) -> bool {
    name.is_some_and(|name| !name.is_empty() && has(name))
}

/// The icon to draw for an extension's name: it when known, else `None`
/// (items and action buttons draw no icon for an unknown name).
pub fn known_icon(name: Option<&str>) -> Option<&str> {
    name.filter(|name| is_known_icon(Some(name)))
}

/// `resolvePanelIcon`: the panel's icon when the sprite has it, else the puzzle mark.
pub fn resolve_panel_icon(name: Option<&str>) -> &str {
    known_icon(name).unwrap_or(FALLBACK_PANEL_ICON)
}

/// Every name in the allow-list, sorted.
pub fn known_icon_names() -> &'static [&'static str] {
    ICON_NAMES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list_matches_the_sprite() {
        assert!(is_known_icon(Some("puzzle")));
        assert!(is_known_icon(Some("close-circle")));
        assert!(is_known_icon(Some("robot-2")));
        assert!(!is_known_icon(Some("not-an-icon")));
        assert!(!is_known_icon(Some("")));
        assert!(!is_known_icon(None));
        assert_eq!(known_icon_names().len(), 201);
    }

    #[test]
    fn panel_icons_fall_back_to_the_puzzle() {
        assert_eq!(resolve_panel_icon(Some("robot-2")), "robot-2");
        assert_eq!(resolve_panel_icon(Some("nope")), "puzzle");
        assert_eq!(resolve_panel_icon(None), "puzzle");
    }

    #[test]
    fn a_caller_set_can_replace_the_list() {
        assert!(is_known_icon_in(Some("x"), |n| n == "x"));
        assert!(!is_known_icon_in(Some(""), |_| true));
    }
}
