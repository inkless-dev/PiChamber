//! Floating surfaces: `dropdownMenuPopupClass` (`oc-glass-popover oc-glass-floating rounded-xl`).
//!
//! GPUI has no backdrop blur (PLAN.md §11), so the glass is drawn opaque: `--oc-glass-color`
//! (`surface-elevated`) at the popover opacity over `background`, which is what the blurred
//! glass reads as over the chat. Shadow blur radii are halved: CSS blur is twice the gaussian's
//! sigma, GPUI's field is sigma itself.

use gpui_kit::{
    Animation, AnimationExt as _, BoxShadow, Div, ElementId, Hsla, IntoElement, ParentElement as _,
    Rgba, Styled, div, point, px,
};

use crate::palette::Palette;

/// How long a popup takes to fade in (`transition-all duration-150 ease-out` from
/// `data-[starting-style]:opacity-0`).
pub const ENTER: std::time::Duration = std::time::Duration::from_millis(150);

/// A popup that fades in each time it opens, as base-ui's popups do. React also scales it
/// up from 95%; GPUI has no layout-free scale, so only the fade is kept.
pub fn appear(id: impl Into<ElementId>, popup: impl IntoElement) -> impl IntoElement {
    div().flex().child(popup).with_animation(
        id,
        Animation::new(ENTER).with_easing(|t| crate::motion::curve::TW_EASE_OUT.ease(t)),
        |d, t| d.opacity(t),
    )
}

/// `rounded-xl`.
pub const RADIUS: f32 = 12.0;

/// `.oc-glass-floating` (light) and `.dark .oc-glass-floating`.
pub fn floating_shadows(dark: bool) -> Vec<BoxShadow> {
    let black = |a: f32| gpui_kit::hsla(0., 0., 0., a);
    let white = |a: f32| gpui_kit::hsla(0., 0., 1., a);
    // (inset, y, css blur, spread, colour)
    let layers: [(bool, f32, f32, f32, Hsla); 6] = if dark {
        [
            (true, 1., 0., 0., white(0.12)),
            (true, 0., 0., 1., white(0.08)),
            (false, 0., 0., 1., black(0.36)),
            (false, 1., 1., -0.5, black(0.22)),
            (false, 3., 3., -1.5, black(0.20)),
            (false, 6., 6., -3., black(0.16)),
        ]
    } else {
        [
            (true, 1., 0., 0., white(0.8)),
            (true, 0., 0., 1., black(0.04)),
            (false, 0., 0., 1., black(0.10)),
            (false, 1., 2., -0.5, black(0.08)),
            (false, 4., 8., -2., black(0.08)),
            (false, 12., 20., -4., black(0.08)),
        ]
    };
    layers
        .into_iter()
        .map(|(inset, y, blur, spread, color)| BoxShadow {
            color,
            offset: point(px(0.), px(y)),
            blur_radius: px(blur / 2.),
            spread_radius: px(spread),
            inset,
        })
        .collect()
}

/// The glass fill without blur: `surface-elevated` at `--oc-glass-popover-opacity` over
/// `background`, opaque.
pub fn glass_fill(p: &Palette) -> Hsla {
    let opacity = if p.dark { 0.52 } else { 0.50 };
    mix(p.c("surface-elevated"), p.c("background"), opacity)
}

/// `a` at `t` over `b`, in sRGB (`color-mix(in srgb, …)` composited).
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let l = |x: f32, y: f32| x * t + y * (1. - t);
    Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: 1.,
    }
    .into()
}

/// The popover surface: glass fill, `rounded-xl`, the floating shadow. `fill` overrides the
/// glass (the thinking popover sets `surface-elevated`).
pub fn surface(p: &Palette, fill: Option<Hsla>) -> Div {
    div()
        .rounded(px(RADIUS))
        .bg(fill.unwrap_or_else(|| glass_fill(p)))
        .shadow(floating_shadows(p.dark))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_is_linear_in_srgb() {
        let white: Hsla = Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        }
        .into();
        let black: Hsla = Rgba {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 1.,
        }
        .into();
        let m: Rgba = mix(white, black, 0.25).into();
        assert!((m.r - 0.25).abs() < 1e-3 && (m.a - 1.).abs() < 1e-6);
    }

    #[test]
    fn floating_blur_is_half_the_css_value() {
        let dark = floating_shadows(true);
        assert_eq!(dark.len(), 6);
        assert_eq!(dark[5].blur_radius, px(3.));
        assert!(dark[0].inset && !dark[2].inset);
    }
}
