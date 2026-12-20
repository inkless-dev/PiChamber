//! Right panel rail (`ContextPanelRail.tsx`): one 36 px button per panel surface, the open
//! panel's button filled; counts on an info-toned chip.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};
use pc_ui::tokens::chrome::RAIL_WIDTH;
use pc_ui::{IconButton, Ui};

pub struct RailItem {
    pub id: &'static str,
    pub icon: &'static str,
    pub badge: Option<u32>,
    /// The surface registry's label and description (`lib/surfaces/registry.ts`).
    pub label: &'static str,
    pub description: &'static str,
}

pub const DEFAULT_ITEMS: [RailItem; 5] = [
    RailItem {
        id: "context",
        label: "Context",
        description: "Session context and token usage",
        icon: "pie-chart",
        badge: None,
    },
    RailItem {
        id: "files",
        label: "Files",
        description: "Edit project files",
        icon: "file-text",
        badge: None,
    },
    RailItem {
        id: "git",
        label: "Git",
        description: "Review diffs, commit, and push",
        icon: "git-branch",
        badge: None,
    },
    RailItem {
        id: "terminal",
        label: "Terminal",
        description: "Built-in terminal",
        icon: "terminal-box",
        badge: None,
    },
    RailItem {
        id: "browser",
        label: "Browser",
        description: "Built-in web browser",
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
                .active(active == Some(item.id))
                // `side="left" sideOffset={8}`: the label over its description. Context draws
                // a usage card in React (TODO), so it gets none yet.
                .when(item.id != "context", |b| {
                    let mut tip = pc_ui::TipContent::text(item.label)
                        .muted_line(item.description, pc_ui::Typo::Micro)
                        .gap(2.);
                    // The badge's count as a third line.
                    if let Some(n) = item.badge.filter(|n| *n > 0) {
                        let noun = if n == 1 {
                            "changed file"
                        } else {
                            "changed files"
                        };
                        tip = tip.muted_line(format!("{n} {noun}"), pc_ui::Typo::Micro);
                    }
                    b.tooltip_content(tip, pc_ui::Placement::new(pc_ui::Side::Left, 8.))
                }),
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
