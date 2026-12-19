//! Size tokens from `packages/ui/src/styles/design-system.css` and `typography.css`.
//!
//! CSS sizes are in rem at the browser default of 16 px. Every value here is in logical pixels.

/// Root font size the CSS rem values are relative to.
pub const REM: f32 = 16.0;

/// Semantic type scale (`--text-*`, "must match SEMANTIC_TYPOGRAPHY").
pub mod text {
    use super::REM;
    pub const MARKDOWN: f32 = 0.875 * REM; // 14
    pub const CODE: f32 = 0.8125 * REM; // 13
    pub const UI_HEADER: f32 = 0.9375 * REM; // 15
    pub const UI_LABEL: f32 = 0.875 * REM; // 14
    pub const META: f32 = 0.8125 * REM; // 13
    pub const MICRO: f32 = 0.75 * REM; // 12
    pub const SETTINGS_PAGE_TITLE: f32 = 1.125 * REM; // 18
}

/// `line-height: round(1.45em, 1px)`, used by the `typography-ui-*`, `-meta` and `-micro` classes.
pub fn ui_line_height(font_size: f32) -> f32 {
    css_round(font_size * 1.45)
}

/// CSS `round(x, 1px)`: nearest integer, ties toward +infinity.
pub fn css_round(x: f32) -> f32 {
    (x + 0.5).floor()
}

/// `--radius-*`.
pub mod radius {
    pub const NONE: f32 = 0.0;
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 7.0;
    pub const LG: f32 = 9.0;
    pub const XL: f32 = 12.0;
    pub const FULL: f32 = 9999.0;
    /// `--radius` (Tailwind's `rounded` base in this theme).
    pub const BASE: f32 = 9.0;
}

/// Tailwind spacing (`--spacing-N`), scaled by the user's `--padding-scale` setting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    pub padding_scale: f32,
}

impl Default for Spacing {
    fn default() -> Self {
        Self { padding_scale: 1.0 }
    }
}

impl Spacing {
    /// `--spacing-<n>` where `n` is the Tailwind step (0.5 = 2 px, 1 = 4 px, ...).
    pub fn step(&self, n: f32) -> f32 {
        n * 0.25 * REM * self.padding_scale
    }
}

/// Chrome dimensions from `design-system.css`.
pub mod chrome {
    /// `--oc-header-height`.
    pub const HEADER_HEIGHT: f32 = 56.0;
}

/// Glass surface parameters (`--oc-glass-*`). GPUI has no backdrop blur; see PLAN.md §11.
pub mod glass {
    pub const BLUR: f32 = 22.0;
    pub const OPACITY: f32 = 0.52;
    pub const POPOVER_OPACITY: f32 = 0.50;
    pub const TOOLTIP_OPACITY: f32 = 0.62;
    pub const SATURATION: f32 = 1.24;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_line_heights_match_chrome() {
        // round(1.45em, 1px) as Chrome computes it.
        assert_eq!(ui_line_height(text::UI_LABEL), 20.0); // 20.3
        assert_eq!(ui_line_height(text::UI_HEADER), 22.0); // 21.75
        assert_eq!(ui_line_height(text::META), 19.0); // 18.85
        assert_eq!(ui_line_height(text::MICRO), 17.0); // 17.4
    }

    #[test]
    fn spacing_scales() {
        assert_eq!(Spacing::default().step(4.0), 16.0);
        assert_eq!(Spacing::default().step(0.5), 2.0);
        assert_eq!(
            Spacing {
                padding_scale: 1.25
            }
            .step(2.0),
            10.0
        );
    }
}
