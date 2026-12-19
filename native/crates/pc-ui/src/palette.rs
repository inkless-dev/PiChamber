//! Theme colours for views: `pc_theme::Tokens` resolved once into GPUI colours.
//!
//! Lookup uses Tailwind colour names, which map 1:1 to `--<name>` custom properties in
//! `design-system.css` (`--color-sidebar: var(--sidebar)`), with an optional `/<percent>` alpha
//! modifier as in `border-border/40`. Mixing with transparent in oklab (Tailwind's `/n`) keeps the
//! colour and multiplies its alpha, so `/40` is `alpha * 0.4`.

use std::collections::HashMap;

use gpui_kit::{Global, Hsla, Rgba};
use pc_theme::{Theme, Tokens, Variant, derive_tokens};

#[derive(Clone)]
pub struct Palette {
    pub theme_id: String,
    pub dark: bool,
    colors: HashMap<String, Hsla>,
    tokens: Tokens,
}

impl Global for Palette {}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        let tokens = derive_tokens(theme);
        let mut colors = HashMap::new();
        for (name, _) in tokens.iter() {
            if let Some(c) = tokens.color(name) {
                colors.insert(name.trim_start_matches("--").to_string(), to_hsla(c));
            }
        }
        Self {
            theme_id: theme.metadata.id.clone(),
            dark: theme.metadata.variant == Variant::Dark,
            colors,
            tokens,
        }
    }

    /// A Tailwind colour such as `"sidebar"`, `"muted-foreground"` or `"border/40"`.
    /// Unknown names are a programming error; they render magenta in debug builds.
    pub fn c(&self, spec: &str) -> Hsla {
        let (name, alpha) = match spec.split_once('/') {
            Some((n, pct)) => (n, pct.parse::<f32>().unwrap_or(100.0) / 100.0),
            None => (spec, 1.0),
        };
        match self.colors.get(name) {
            Some(c) => Hsla {
                a: c.a * alpha,
                ..*c
            },
            None => {
                debug_assert!(false, "unknown theme colour {name}");
                gpui_kit::hsla(0.83, 1.0, 0.5, 1.0)
            }
        }
    }

    /// CSS `color-mix(in srgb, <a> <pct>%, <b>)`; `b: None` is `transparent`.
    pub fn mix(&self, a: &str, pct: f32, b: Option<&str>) -> Hsla {
        let t = (pct / 100.0).clamp(0.0, 1.0);
        let ca = Rgba::from(self.c(a));
        let cb = b.map_or(
            Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
            |b| Rgba::from(self.c(b)),
        );
        // Premultiplied interpolation, as CSS mixes with alpha.
        let alpha = ca.a * t + cb.a * (1.0 - t);
        if alpha <= 0.0 {
            return Hsla::from(cb);
        }
        let ch = |x: f32, y: f32| (x * ca.a * t + y * cb.a * (1.0 - t)) / alpha;
        Hsla::from(Rgba {
            r: ch(ca.r, cb.r),
            g: ch(ca.g, cb.g),
            b: ch(ca.b, cb.b),
            a: alpha,
        })
    }

    pub fn try_c(&self, name: &str) -> Option<Hsla> {
        self.colors.get(name).copied()
    }

    /// Raw token access for non-colour values.
    pub fn tokens(&self) -> &Tokens {
        &self.tokens
    }
}

fn to_hsla(c: pc_theme::Rgba) -> Hsla {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_tailwind_names_and_alpha() {
        let p = Palette::new(pc_theme::preset("pichamber-dark").unwrap());
        let border = p.c("border");
        let faded = p.c("border/40");
        assert!((faded.a - border.a * 0.4).abs() < 1e-6);
        assert!(p.try_c("sidebar").is_some());
        assert!(p.try_c("background").is_some());
        assert!(p.try_c("muted-foreground").is_some());
    }
}
