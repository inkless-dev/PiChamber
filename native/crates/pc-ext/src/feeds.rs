//! Status chips, widgets and notices: the view rules around what pc-sync
//! already stores in `Transcript::extensions()` (`statuses`, `widgets`,
//! `notices`, `errors`), from `ExtensionStatusWidgets.tsx`,
//! `ExtensionsSurface.tsx`, the widget part of `reduceExtensionWidget` and
//! `ExtensionNoticeRow.tsx`.
//!
//! What pc-sync already does matches React and needs nothing more here:
//! status and widget clearing (empty text or no lines remove the key), the
//! notice dedupe by the daemon's stable id, the 50-notice and 10-error caps,
//! and notice placement among messages (`pc-timeline`). Notices never
//! expire: they are live-only transcript rows that last as long as the
//! session's live state does.
//!
//! One thing it does differently is order: React keeps statuses and widgets
//! in a `Map`, so they draw in the order each key first arrived, while
//! pc-sync's `BTreeMap` sorts them by key. [`KeyOrder`] restores the arrival
//! order until pc-sync stores them in order.

use std::collections::BTreeMap;

use pc_protocol::enums::{NotifyLevel, WidgetPlacement};
use pc_protocol::extension::ExtensionWidget;

use crate::js::{is_js_space, js_trim};
use crate::open_request::{OpenRequestTarget, extract_openable_urls, resolve_open_request_target};

// -------------------------------------------------------------- ordering

/// First-arrival order of keys, to draw a sorted map the way React's `Map`
/// iterates. Feed every status and widget event through [`KeyOrder::observe`]
/// (present: the event set the key; absent: it cleared it).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyOrder {
    keys: Vec<String>,
}

impl KeyOrder {
    pub fn new() -> Self {
        Self::default()
    }

    /// A key was set (kept in place if known, else last) or cleared.
    pub fn observe(&mut self, key: &str, present: bool) {
        let at = self.keys.iter().position(|k| k == key);
        match (present, at) {
            (true, None) => self.keys.push(key.to_owned()),
            (false, Some(index)) => {
                self.keys.remove(index);
            }
            _ => {}
        }
    }

    /// A snapshot replaced the whole set: keys in the snapshot's order.
    pub fn reset<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>) {
        self.keys = keys.into_iter().map(str::to_owned).collect();
    }

    /// The map's entries in arrival order. A key never observed (state from
    /// before this tracker) goes last, in key order.
    pub fn ordered<'a, V>(&self, map: &'a BTreeMap<String, V>) -> Vec<(&'a str, &'a V)> {
        let mut out: Vec<(&str, &V)> = Vec::with_capacity(map.len());
        for key in &self.keys {
            if let Some((k, v)) = map.get_key_value(key) {
                out.push((k.as_str(), v));
            }
        }
        for (k, v) in map {
            if !self.keys.iter().any(|known| known == k) {
                out.push((k.as_str(), v));
            }
        }
        out
    }
}

// -------------------------------------------------------------- widgets

/// A widget's placement; anything but `belowEditor` reads as above
/// (`reduceExtensionWidget`, snapshot reduction).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    AboveEditor,
    BelowEditor,
}

impl Placement {
    pub fn of(placement: Option<&WidgetPlacement>) -> Self {
        match placement {
            Some(WidgetPlacement::BelowEditor) => Self::BelowEditor,
            _ => Self::AboveEditor,
        }
    }

    /// The meta text in the Extensions list.
    pub fn label(self) -> &'static str {
        match self {
            Self::AboveEditor => "above editor",
            Self::BelowEditor => "below editor",
        }
    }
}

/// `humanizeKey`: `my-widget_key` becomes `My Widget Key`.
pub fn humanize_key(key: &str) -> String {
    let mut spaced = String::with_capacity(key.len());
    let mut in_run = false;
    for c in key.chars() {
        if c == '-' || c == '_' {
            if !in_run {
                spaced.push(' ');
            }
            in_run = true;
        } else {
            in_run = false;
            spaced.push(c);
        }
    }
    let words = spaced.trim_matches(is_js_space);
    if words.is_empty() {
        return key.to_owned();
    }
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(words.len());
    let mut prev_word = false;
    for c in words.chars() {
        let word = is_word(c);
        out.push(if word && !prev_word {
            c.to_ascii_uppercase()
        } else {
            c
        });
        prev_word = word;
    }
    out
}

/// One widget row of the Extensions list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetRow<'a> {
    pub key: &'a str,
    pub title: String,
    pub placement: Placement,
    pub lines: &'a [String],
}

/// The widget rows for a session, in the given order (use
/// [`KeyOrder::ordered`] on pc-sync's map).
pub fn widget_rows<'a>(
    widgets: impl IntoIterator<Item = &'a ExtensionWidget>,
) -> Vec<WidgetRow<'a>> {
    widgets
        .into_iter()
        .map(|w| WidgetRow {
            key: &w.key,
            title: humanize_key(&w.key),
            placement: Placement::of(w.placement.as_ref()),
            lines: &w.lines,
        })
        .collect()
}

/// The rail chip's `1 widget` / `n widgets`; empty with none.
pub fn widgets_summary(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "1 widget".to_owned(),
        n => format!("{n} widgets"),
    }
}

/// Whether the composer's status strip shows at all.
pub fn status_strip_visible(status_count: usize, widget_count: usize) -> bool {
    status_count > 0 || widget_count > 0
}

/// `extensionSignature`: changes when any widget's lines change, so an
/// in-place update can raise the Extensions rail's activity dot.
pub fn widgets_signature<'a>(widgets: impl IntoIterator<Item = &'a ExtensionWidget>) -> String {
    widgets
        .into_iter()
        .map(|w| format!("{}:{}", w.key, w.lines.join("\n")))
        .collect::<Vec<_>>()
        .join(";")
}

// -------------------------------------------------------------- notices

/// Notices longer than this many lines draw behind a Show more toggle.
pub const NOTICE_CLAMPED_LINES: usize = 12;
/// The body of an empty notice.
pub const EMPTY_NOTICE_TEXT: &str = "Extension notification";

/// `NOTICE_META`: label, icon and theme tokens for a notice level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoticeMeta {
    pub label: &'static str,
    pub icon: &'static str,
    pub icon_token: &'static str,
    /// Warnings and errors mark the label with the status token; info keeps
    /// the normal tool-row title color (`tools-title` mixed 72% into
    /// `tools-description`).
    pub label_token: Option<&'static str>,
}

/// `NOTICE_META[level]`; an unknown level reads as info.
pub fn notice_meta(level: &NotifyLevel) -> NoticeMeta {
    match level {
        NotifyLevel::Warning => NoticeMeta {
            label: "Warning",
            icon: "alert",
            icon_token: "status-warning",
            label_token: Some("status-warning"),
        },
        NotifyLevel::Error => NoticeMeta {
            label: "Error",
            icon: "error-warning",
            icon_token: "status-error",
            label_token: Some("status-error"),
        },
        _ => NoticeMeta {
            label: "Notice",
            icon: "information",
            icon_token: "tools-icon",
            label_token: None,
        },
    }
}

/// One notice row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeView {
    pub meta: NoticeMeta,
    /// The body split on `\n`, one ANSI text line each (empty lines keep their height).
    pub lines: Vec<String>,
    /// More than [`NOTICE_CLAMPED_LINES`] lines: show a toggle, and only the
    /// first 12 until expanded.
    pub clamped: bool,
    /// Links in the message, offered as buttons.
    pub urls: Vec<String>,
}

impl NoticeView {
    pub fn visible_lines(&self, expanded: bool) -> &[String] {
        if !self.clamped || expanded {
            &self.lines
        } else {
            &self.lines[..NOTICE_CLAMPED_LINES]
        }
    }
}

/// `ExtensionNoticeRow`'s content. `is_mobile` and `has_directory` decide
/// which links can open: external ones always, server-local ones only where
/// the PiChamber browser exists (not on a phone, with a project).
pub fn notice_view(
    level: &NotifyLevel,
    message: &str,
    is_mobile: bool,
    has_directory: bool,
) -> NoticeView {
    let body = if js_trim(message).is_empty() {
        EMPTY_NOTICE_TEXT
    } else {
        message
    };
    let lines: Vec<String> = body.split('\n').map(str::to_owned).collect();
    let urls = extract_openable_urls(body, 3)
        .into_iter()
        .filter(|url| {
            resolve_open_request_target(url) == OpenRequestTarget::External
                || (!is_mobile && has_directory)
        })
        .collect();
    NoticeView {
        meta: notice_meta(level),
        clamped: lines.len() > NOTICE_CLAMPED_LINES,
        lines,
        urls,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(key: &str, lines: &[&str], placement: Option<WidgetPlacement>) -> ExtensionWidget {
        ExtensionWidget {
            key: key.into(),
            lines: lines.iter().map(|l| (*l).into()).collect(),
            placement,
        }
    }

    #[test]
    fn key_order_restores_arrival_order() {
        let mut order = KeyOrder::new();
        let mut map = BTreeMap::new();
        for key in ["zeta", "alpha", "mid"] {
            order.observe(key, true);
            map.insert(key.to_owned(), 1);
        }
        // An update keeps its place; a clear drops it; a re-add goes last.
        order.observe("zeta", true);
        order.observe("alpha", false);
        map.remove("alpha");
        order.observe("alpha", true);
        map.insert("alpha".into(), 2);
        let keys: Vec<&str> = order.ordered(&map).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["zeta", "mid", "alpha"]);
        // Keys the tracker never saw go last, sorted.
        map.insert("b".into(), 3);
        map.insert("a".into(), 3);
        let keys: Vec<&str> = order.ordered(&map).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["zeta", "mid", "alpha", "a", "b"]);
        order.reset(["b", "a"]);
        let keys: Vec<&str> = order.ordered(&map).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["b", "a", "alpha", "mid", "zeta"]);
    }

    #[test]
    fn placement_defaults_above() {
        assert_eq!(Placement::of(None), Placement::AboveEditor);
        assert_eq!(
            Placement::of(Some(&WidgetPlacement::BelowEditor)),
            Placement::BelowEditor
        );
        assert_eq!(
            Placement::of(Some(&WidgetPlacement::Other("x".into()))),
            Placement::AboveEditor
        );
        assert_eq!(Placement::BelowEditor.label(), "below editor");
    }

    #[test]
    fn humanizes_keys() {
        assert_eq!(humanize_key("my-widget_key"), "My Widget Key");
        assert_eq!(humanize_key("explore"), "Explore");
        assert_eq!(humanize_key("a--b__c"), "A B C");
        assert_eq!(humanize_key("--"), "--");
        assert_eq!(humanize_key("x1y"), "X1y");
    }

    #[test]
    fn summaries_and_signatures() {
        assert_eq!(widgets_summary(0), "");
        assert_eq!(widgets_summary(1), "1 widget");
        assert_eq!(widgets_summary(3), "3 widgets");
        assert!(!status_strip_visible(0, 0));
        assert!(status_strip_visible(0, 1) && status_strip_visible(2, 0));
        let a = widget("a", &["x", "y"], None);
        let b = widget("b", &["z"], Some(WidgetPlacement::BelowEditor));
        assert_eq!(widgets_signature([&a, &b]), "a:x\ny;b:z");
        let rows = widget_rows([&a, &b]);
        assert_eq!(rows[1].title, "B");
        assert_eq!(rows[1].placement, Placement::BelowEditor);
    }

    #[test]
    fn notice_levels_and_empty_bodies() {
        let info = notice_view(&NotifyLevel::Info, "  ", false, true);
        assert_eq!(info.meta.label, "Notice");
        assert_eq!(info.lines, [EMPTY_NOTICE_TEXT]);
        assert_eq!(notice_meta(&NotifyLevel::Error).icon, "error-warning");
        assert_eq!(
            notice_meta(&NotifyLevel::Warning).label_token,
            Some("status-warning")
        );
        assert_eq!(notice_meta(&NotifyLevel::Other("x".into())).label, "Notice");
    }

    #[test]
    fn long_notices_clamp_to_twelve_lines() {
        let message = (0..20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let view = notice_view(&NotifyLevel::Info, &message, false, false);
        assert!(view.clamped);
        assert_eq!(view.visible_lines(false).len(), 12);
        assert_eq!(view.visible_lines(true).len(), 20);
        let short = notice_view(&NotifyLevel::Info, "a\nb", false, false);
        assert!(!short.clamped);
        assert_eq!(short.visible_lines(false).len(), 2);
    }

    #[test]
    fn notice_links_open_only_where_they_can_load() {
        let message = "Review ready at http://localhost:4000/r and docs https://example.com/a.";
        let desktop = notice_view(&NotifyLevel::Info, message, false, true);
        assert_eq!(
            desktop.urls,
            ["http://localhost:4000/r", "https://example.com/a"]
        );
        let phone = notice_view(&NotifyLevel::Info, message, true, true);
        assert_eq!(phone.urls, ["https://example.com/a"]);
        let no_project = notice_view(&NotifyLevel::Info, message, false, false);
        assert_eq!(no_project.urls, ["https://example.com/a"]);
    }
}
