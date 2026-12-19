//! Right panel rail (`ContextPanelRail.tsx`): one 36 px button per panel surface, the open
//! panel's button filled; counts on an info-toned chip.

use gpui_kit::{App, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};
use pc_ui::tokens::chrome::RAIL_WIDTH;
use pc_ui::{IconButton, Ui};

pub struct RailItem {
    pub id: &'static str,
    pub icon: &'static str,
    pub badge: Option<u32>,
}

pub const DEFAULT_ITEMS: [RailItem; 5] = [
    RailItem {
        id: "context",
        icon: "pie-chart",
        badge: None,
    },
    RailItem {
        id: "files",
        icon: "file-text",
        badge: None,
    },
    RailItem {
        id: "git",
        icon: "git-branch",
        badge: None,
    },
    RailItem {
        id: "terminal",
        icon: "terminal-box",
        badge: None,
    },
    RailItem {
        id: "browser",
        icon: "global",
        badge: None,
    },
];

pub fn render(items: &[RailItem], active: Option<&str>, cx: &App) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let mut nav = div()
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .py_2()
        .bg(p.c("background"));
    for item in items {
        let mut slot = div().relative().child(
            IconButton::new(SharedString::from(format!("rail-{}", item.id)), item.icon)
                .size(36.)
                .icon_size(18.)
                .active(active == Some(item.id)),
        );
        if let Some(n) = item.badge.filter(|n| *n > 0) {
            slot = slot.child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .right(px(-2.))
                    .h(px(16.))
                    .min_w(px(16.))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(p.c("status-info-background"))
                    .text_color(p.c("status-info"))
                    .text_size(px(10.))
                    .line_height(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(badge_text(n)),
            );
        }
        nav = nav.child(slot);
    }
    nav
}

/// `formatRailBadgeCount`.
fn badge_text(n: u32) -> String {
    if n > 99 { "99+".into() } else { n.to_string() }
}
