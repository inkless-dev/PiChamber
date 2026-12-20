//! Graph mode's lane column (`GitGraphSegment`) and ref badges (`parseRefBadges`). Lanes
//! come from `pc_git::graph::assign_lanes`; each row draws its own slice: straight lines
//! first, then the curves, then the commit's dot ringed in the background colour.

use gpui_kit::{
    Bounds, Hsla, IntoElement, LineCap, ParentElement, PathBuilder, PathStyle, Pixels, Point,
    StrokeOptions, Styled, canvas, div, point, px,
};
use pc_git::graph::{ConnectorType, LanedCommit};
use pc_ui::{Palette, Typo, TypoExt as _};

/// `LANE_WIDTH`.
pub const LANE_WIDTH: f32 = 8.;

/// The column's width for `total_lanes`.
pub fn width(laned: &LanedCommit, total_lanes: usize) -> f32 {
    total_lanes.max(laned.lane + 1) as f32 * LANE_WIDTH + LANE_WIDTH / 2.
}

/// `design-system.css`'s `--chart-1`…`--chart-5`, for themes without a chart series.
const CHART_LIGHT: [u32; 5] = [0x0088c1, 0x33903c, 0xe66200, 0xc53829, 0xab7500];
const CHART_DARK: [u32; 5] = [0x5aa9d9, 0x81af6c, 0xc2974d, 0xd8886d, 0xd29470];

/// `var(--chart-1)` and the like through the palette.
fn color(value: &str, p: &Palette) -> Hsla {
    let name = value
        .strip_prefix("var(--")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or(value);
    if let Some(c) = p.try_c(name) {
        return c;
    }
    match name
        .strip_prefix("chart-")
        .and_then(|n| n.parse::<usize>().ok())
    {
        Some(n @ 1..=5) => {
            let table = if p.dark { CHART_DARK } else { CHART_LIGHT };
            gpui_kit::rgb(table[n - 1]).into()
        }
        _ => p.c("muted-foreground"),
    }
}

/// The lane slice, filling its (absolutely positioned) box.
pub fn segment(laned: &LanedCommit, p: &Palette) -> impl IntoElement + use<> {
    let lane = laned.lane;
    let dot = color(laned.color, p);
    let ring = p.c("background");
    let mut segments: Vec<_> = laned
        .connectors
        .iter()
        .map(|s| (s.from_lane, s.to_lane, s.kind, color(s.color, p)))
        .collect();
    // Straight lines first so the curves draw on top.
    segments.sort_by_key(|s| matches!(s.2, ConnectorType::BranchOut | ConnectorType::MergeIn));
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let origin = bounds.origin;
            let h = f32::from(bounds.size.height);
            let at = |x: f32, y: f32| -> Point<Pixels> { origin + point(px(x), px(y)) };
            let dot_cy = h / 2.;
            let dot_cx = lane as f32 * LANE_WIDTH + LANE_WIDTH / 2.;
            for (from, to, kind, c) in &segments {
                let x1 = *from as f32 * LANE_WIDTH + LANE_WIDTH / 2.;
                let x2 = *to as f32 * LANE_WIDTH + LANE_WIDTH / 2.;
                let alpha = match kind {
                    ConnectorType::Passing => 0.72,
                    ConnectorType::BranchOut | ConnectorType::MergeIn => 0.95,
                    _ => 1.,
                };
                let mut b = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: 1.25,
                    line_cap: LineCap::Round,
                    ..Default::default()
                }));
                match kind {
                    ConnectorType::Passing | ConnectorType::CommitLane => {
                        b.move_to(at(x1, 0.));
                        b.line_to(at(x1, h));
                    }
                    ConnectorType::TopStub => {
                        b.move_to(at(x1, 0.));
                        b.line_to(at(x1, dot_cy));
                    }
                    ConnectorType::BottomStub => {
                        b.move_to(at(x1, dot_cy));
                        b.line_to(at(x1, h));
                    }
                    ConnectorType::BranchOut => {
                        let mid = (dot_cy + h) / 2.;
                        b.move_to(at(dot_cx, dot_cy));
                        b.cubic_bezier_to(at(x2, h), at(dot_cx, mid), at(x2, mid));
                    }
                    ConnectorType::MergeIn => {
                        let mid = dot_cy / 2.;
                        b.move_to(at(x1, 0.));
                        b.cubic_bezier_to(at(dot_cx, dot_cy), at(x1, mid), at(dot_cx, mid));
                    }
                }
                if let Ok(path) = b.build() {
                    window.paint_path(path, c.opacity(alpha));
                }
            }
            // The dot (r 4) inside a 2 px ring of the background (r 5, stroke 2).
            let disc = |r: f32, fill: Hsla| {
                gpui_kit::fill(
                    Bounds::new(
                        at(dot_cx - r, dot_cy - r),
                        gpui_kit::size(px(2. * r), px(2. * r)),
                    ),
                    fill,
                )
                .corner_radii(px(r))
            };
            window.paint_quad(disc(6., ring));
            window.paint_quad(disc(4., dot));
        },
    )
    .size_full()
}

/// One `%D` decoration as a badge: `HEAD -> x` is the head branch, `tag: x` a tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefBadge {
    pub label: String,
    pub is_head: bool,
    pub is_tag: bool,
}

/// `parseRefBadges`.
pub fn ref_badges(refs: &str) -> Vec<RefBadge> {
    refs.split(',')
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| {
            let is_head = r.starts_with("HEAD ->");
            let label = if is_head {
                r.replacen("HEAD -> ", "", 1)
            } else {
                r.replacen("tag: ", "", 1)
            };
            RefBadge {
                label,
                is_head,
                is_tag: r.starts_with("tag: "),
            }
        })
        .collect()
}

/// The badges row (`flex flex-wrap gap-1 mb-0.5`), or nothing.
pub fn badges(refs: &str, p: &Palette) -> Option<impl IntoElement + use<>> {
    let list = ref_badges(refs);
    if list.is_empty() {
        return None;
    }
    let mut row = div().flex().flex_wrap().gap_1().mb(px(2.));
    for b in list {
        let (bg, fg) = if b.is_head {
            (color("chart-1", p), p.c("primary-foreground"))
        } else if b.is_tag {
            (color("chart-5", p), p.c("primary-foreground"))
        } else {
            (p.c("interactive-hover"), p.c("foreground"))
        };
        row = row.child(
            div()
                .px(px(6.))
                .rounded(px(4.))
                .typo(Typo::Micro)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .bg(bg)
                .text_color(fg)
                .child(b.label),
        );
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_parse_like_react() {
        let b = ref_badges("HEAD -> main, origin/main, tag: v1.0");
        assert_eq!(b.len(), 3);
        assert!(b[0].is_head && b[0].label == "main");
        assert!(!b[1].is_head && !b[1].is_tag && b[1].label == "origin/main");
        assert!(b[2].is_tag && b[2].label == "v1.0");
        assert!(ref_badges("").is_empty());
    }
}
