//! Right panel rail (`ContextPanelRail.tsx`): one 36 px button per panel surface, the open
//! panel's button filled; counts on an info-toned chip.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px,
};
use pc_ui::tokens::chrome::RAIL_WIDTH;
use pc_ui::{IconButton, Palette, Typo, TypoExt, Ui};

use crate::context_usage::RailUsage;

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

/// What a rail button does, given its item id.
pub type OnRailClick = std::rc::Rc<dyn Fn(&'static str, &mut gpui_kit::Window, &mut App)>;

pub fn render(
    items: &[RailItem],
    active: Option<&str>,
    usage: &RailUsage,
    on_click: OnRailClick,
    cx: &App,
) -> impl IntoElement {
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
                .on_click({
                    let (on_click, id) = (on_click.clone(), item.id);
                    move |_, window, cx| on_click(id, window, cx)
                })
                // `ContextProgressIcon` once the session has reported usage.
                .when_some(
                    usage.chart_percentage.filter(|_| item.id == "context"),
                    |b, pct| b.content(pc_ui::progress_ring::context_ring(pct, p)),
                )
                .when(item.id == "context", |b| {
                    let (usage, label, description) = (usage.clone(), item.label, item.description);
                    b.tooltip_custom(
                        std::rc::Rc::new(move |_, cx| {
                            usage_card(&usage, label, description, &Ui::get(cx).palette)
                        }),
                        pc_ui::Placement::new(pc_ui::Side::Left, 8.),
                    )
                })
                // `side="left" sideOffset={8}`: the label over its description; Context's is
                // the usage card.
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

/// The Context item's tooltip: `ContextPanelRail`'s chart-details card.
fn usage_card(u: &RailUsage, label: &str, description: &str, p: &Palette) -> AnyElement {
    use crate::context_usage::{format_tokens_compact, rail_percentage_color};
    let (fg, muted) = (p.c("foreground"), p.c("muted-foreground"));
    // `flex justify-between rounded-xl px-2.5 py-1.5 typography-micro`.
    let row = |name: &'static str, value: String| {
        div()
            .flex()
            .justify_between()
            .rounded(px(12.))
            .px(px(10.))
            .py(px(6.))
            .typo(Typo::Micro)
            .child(div().text_color(muted).child(name))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(value),
            )
    };
    let figure = if u.has_data {
        div()
            .flex()
            .items_baseline()
            .gap(px(6.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.c(rail_percentage_color(u.percentage)))
                    .child(format!("{:.1}%", u.percentage)),
            )
            .child(div().text_color(muted).child(format!(
                "{}/{}",
                format_tokens_compact(u.total_tokens),
                format_tokens_compact(u.context_limit)
            )))
            .into_any_element()
    } else {
        div()
            .typo(Typo::Micro)
            .text_color(muted)
            .child("No data yet")
            .into_any_element()
    };
    let mut rows = Vec::new();
    if u.has_data {
        rows.push(row("Used tokens", format_tokens_compact(u.total_tokens)));
        rows.push(row("Context limit", format_tokens_compact(u.context_limit)));
        // React reads it from models.dev metadata and falls back to 0; native has no
        // metadata yet, so it is 0 unless a source supplies it.
        rows.push(row(
            "Output limit",
            format_tokens_compact(u.output_limit.unwrap_or(0.)),
        ));
        if let (Some(read), Some(write)) = (u.cache_read, u.cache_write) {
            rows.push(row("Cache read", format_tokens_compact(read)));
            rows.push(row("Cache write", format_tokens_compact(write)));
        }
        if let Some(hit) = u.cache_hit_percent {
            rows.push(row("Cache hit", format!("{hit:.1}%")));
        }
    }
    div()
        .w(px(300.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(p.c("border").opacity(0.7))
        .bg(p.c("surface-elevated"))
        .p_2()
        // `shadow-[0_8px_24px_rgb(0_0_0_/_0.18)]`, blur halved (GPUI's is the sigma).
        .shadow(vec![gpui_kit::BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., 0.18),
            offset: gpui_kit::point(px(0.), px(8.)),
            blur_radius: px(12.),
            spread_radius: px(0.),
            inset: false,
        }])
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap_3()
                        .rounded(px(12.))
                        .p(px(10.))
                        .child(
                            div()
                                .size(px(20.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(pc_ui::progress_ring::context_ring(u.percentage, p)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .typo(Typo::UiLabel)
                                .text_color(muted)
                                .child(label.to_string()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .justify_end()
                                .typo(Typo::UiLabel)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .child(figure),
                        ),
                )
                .children(rows)
                .when(!u.has_data, |d| {
                    d.child(
                        div()
                            .px(px(10.))
                            .py_2()
                            .typo(Typo::Micro)
                            .text_color(muted)
                            .child(description.to_string()),
                    )
                }),
        )
        .into_any_element()
}
