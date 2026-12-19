//! Port of `packages/ui/src/lib/theme/inkStates.ts`.

use crate::color::Raw;
use crate::js;
use crate::model::{Theme, Variant};

struct Steps {
    hover: f64,
    active: f64,
    selection: f64,
    border: f64,
    border_hover: f64,
}

/// Share of the theme's primary text colour used for each state, by variant.
/// Dark themes need a little more ink than light ones for the same step.
const DARK: Steps = Steps {
    hover: 0.06,
    active: 0.1,
    selection: 0.15,
    border: 0.13,
    border_hover: 0.26,
};
const LIGHT: Steps = Steps {
    hover: 0.04,
    active: 0.07,
    selection: 0.1,
    border: 0.15,
    border_hover: 0.28,
};

/// Derives hover, pressed, border and (opaque) selection colours from the
/// theme's primary text at fixed alphas, so every theme gets the same state
/// ladder. A translucent selection is kept (themes tint it on purpose). An
/// unparseable foreground leaves the theme as it is.
///
/// The React app applies this both to the theme it hands to editors/terminals
/// and inside the CSS generator; it is idempotent.
pub fn with_ink_states(theme: &Theme) -> Theme {
    let mut out = theme.clone();
    let Some(ink) = Raw::parse(&theme.colors.surface.foreground) else {
        return out;
    };
    let rgb = ink.to_hex();
    let steps = if theme.metadata.variant == Variant::Dark {
        &DARK
    } else {
        &LIGHT
    };
    let at = |alpha: f64| format!("{rgb}{}", js::hex_byte(alpha * 255.0));
    let interactive = &mut out.colors.interactive;
    let keep_selection = Raw::parse(&interactive.selection).is_some_and(|s| s.a < 1.0);
    interactive.hover = at(steps.hover);
    interactive.active = Some(at(steps.active));
    if !keep_selection {
        interactive.selection = at(steps.selection);
    }
    interactive.border = at(steps.border);
    interactive.border_hover = Some(at(steps.border_hover));
    out
}
