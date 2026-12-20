//! The live turn's status line (`LiveTurnStatus` → `WorkingPlaceholder` →
//! `AgentThinkingLoader`): the provider logo, the pixel grid, "Claude is reading files" under
//! a sweeping shimmer, and the elapsed time. A new phase eases in (`agent-thinking-label-in`).
//!
//! The shell builds the [`LiveLabel`] once per frame (it keeps the sticky phase and measures
//! the glyphs); the header row only paints it.

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, HighlightStyle, Hsla, Image, IntoElement, ParentElement,
    SharedString, Styled, TextRun, Window, div, px,
};
use pc_sync::Transcript;
use pc_timeline::rows::LiveStatus;
use pc_ui::motion::curve;
use pc_ui::ui::{Typo, TypoExt as _, Ui};

use crate::shell::Shell;
use crate::working_status::{self, Displayed};

/// `oc-shimmer-band`: one sweep cycle.
const SHIMMER_CYCLE_S: f32 = 1.4;
/// `agent-thinking-label-in`.
const ENTER_MS: f32 = 180.;

/// What the live header shows this frame.
#[derive(Clone)]
pub struct LiveLabel {
    pub text: SharedString,
    /// The retry line: no logo, no timer, no enter animation.
    pub retry: bool,
    pub logo: Option<Arc<Image>>,
    pub started_at: Option<pc_sync::Ms>,
    /// When `text` last changed (the enter animation).
    pub since: Instant,
    /// Each character's byte range and centre x, and the label's width (the shimmer).
    glyphs: Arc<Vec<(std::ops::Range<usize>, f32)>>,
    width: f32,
}

/// The shell's live-label state across frames.
#[derive(Default)]
pub struct LiveLabels {
    displayed: Displayed,
    current: Option<LiveLabel>,
}

impl LiveLabels {
    pub fn current(&self) -> Option<&LiveLabel> {
        self.current.as_ref()
    }
}

impl LiveLabels {
    /// No live turn on screen.
    pub fn clear(&mut self) {
        self.displayed.reset();
        self.current = None;
    }

    /// After the timeline synced: the live header's label, or none when no turn is live.
    pub fn update(
        &mut self,
        status: Option<&LiveStatus>,
        t: &Transcript,
        providers: Option<&[pc_protocol::model::Provider]>,
        icons: &mut crate::icons::Icons,
        window: &mut Window,
        cx: &App,
    ) {
        let Some(status) = status.filter(|s| !s.hidden) else {
            return self.clear();
        };
        let (text, retry, model) = label_text(t, status, &mut self.displayed, providers);
        if let Some(c) = self.current.as_mut()
            && c.text.as_ref() == text
        {
            c.started_at = status.started_at;
            return;
        }
        let dark = Ui::get(cx).palette.dark;
        let logo = (!retry)
            .then_some(model.as_ref())
            .flatten()
            .and_then(|m| icons.logo(&m.provider_id, dark));
        let (glyphs, width) = measure(&text, window, cx);
        // The first label of a turn shows at once (the row itself has just appeared);
        // later phases ease in.
        let since = if self.current.is_some() && !retry {
            Instant::now()
        } else {
            Instant::now() - std::time::Duration::from_millis(ENTER_MS as u64)
        };
        self.current = Some(LiveLabel {
            text: text.into(),
            retry,
            logo,
            started_at: status.started_at,
            since,
            glyphs: Arc::new(glyphs),
            width,
        });
    }
}

/// The words: the retry line, the extension's message, or "<model> is <phase>".
fn label_text(
    t: &Transcript,
    status: &LiveStatus,
    displayed: &mut Displayed,
    providers: Option<&[pc_protocol::model::Provider]>,
) -> (String, bool, Option<pc_protocol::model::ModelRef>) {
    if let Some(retry) = t.lifecycle().retry() {
        displayed.reset();
        let countdown = retry.next.map(|next| {
            let remaining = (next as i64 - crate::model::now_ms() as i64).max(0);
            (remaining as u64).div_ceil(1000)
        });
        return (
            working_status::retry_text(retry.attempt, countdown),
            true,
            None,
        );
    }
    let (phase, model) = working_status::live_phase(t);
    // An extension's message or the steering line is a real phase, not filler.
    let (incoming, generic) = match &status.text {
        // Already free of ANSI codes (`ExtensionWorkingState::Message`).
        Some(text) => (text.clone(), false),
        None => (phase.text, phase.generic),
    };
    let shown = displayed.update(Some(&incoming), generic, false).to_owned();
    let name = model.as_ref().map(|m| match providers {
        Some(providers) => crate::selection::display_name(providers, m),
        None => m.model_id.clone(),
    });
    (working_status::label(name.as_deref(), &shown), false, model)
}

/// The label's font: `typography-markdown font-medium`.
fn label_font(cx: &App) -> gpui_kit::Font {
    let mut font = gpui_kit::font(SharedString::from(Ui::get(cx).fonts.sans.clone()));
    font.weight = FontWeight::MEDIUM;
    font
}

/// Each character's centre x and the line's width.
fn measure(text: &str, window: &mut Window, cx: &App) -> (Vec<(std::ops::Range<usize>, f32)>, f32) {
    let line = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(Typo::Markdown.size()),
        &[TextRun {
            len: text.len(),
            font: label_font(cx),
            color: gpui_kit::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let mut out = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        let x0 = f32::from(line.x_for_index(i));
        let x1 = f32::from(line.x_for_index(end));
        out.push((i..end, (x0 + x1) / 2.));
    }
    (out, f32::from(line.width()))
}

/// The shimmer's brightness (0..1) at `x` across a `width`-wide label, `t` seconds in.
///
/// The CSS mask tiles every two label widths with its peak mid-tile and falls off linearly
/// over 15% of the tile on each side; the band travels four widths per 1.4 s cycle.
fn shimmer_at(x: f32, width: f32, t: f32) -> f32 {
    if width <= 0. {
        return 0.;
    }
    let phase = (t % SHIMMER_CYCLE_S) / SHIMMER_CYCLE_S;
    let tile = 2. * width;
    // Peaks sit at `-4W + 4W·phase + W + 2W·k`.
    let peak = (-4. * width + 4. * width * phase + width).rem_euclid(tile);
    let d = (x - peak).rem_euclid(tile);
    let d = d.min(tile - d);
    (1. - d / (0.15 * tile)).max(0.)
}

fn mix(a: Hsla, b: Hsla, k: f32) -> Hsla {
    let (ra, rb) = (a.to_rgb(), b.to_rgb());
    gpui_kit::Rgba {
        r: ra.r + (rb.r - ra.r) * k,
        g: ra.g + (rb.g - ra.g) * k,
        b: ra.b + (rb.b - ra.b) * k,
        a: ra.a + (rb.a - ra.a) * k,
    }
    .into()
}

/// One shared clock so the sweep doesn't restart when the label changes.
fn clock() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// The status line, drawn in the header row in place of "Agent working".
pub fn render(label: &LiveLabel, now: pc_sync::Ms, cx: &Context<Shell>) -> AnyElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let (dim, bright) = (p.c("muted-foreground"), p.c("foreground"));
    let t = clock().elapsed().as_secs_f32();
    let highlights: Vec<_> = label
        .glyphs
        .iter()
        .map(|(range, x)| {
            let k = shimmer_at(*x, label.width, t);
            (
                range.clone(),
                HighlightStyle {
                    color: Some(mix(dim, bright, k)),
                    ..Default::default()
                },
            )
        })
        .collect();
    let enter = (label.since.elapsed().as_secs_f32() * 1000. / ENTER_MS).min(1.);
    let e = curve::CSS_EASE_OUT.ease(enter);
    let text = div()
        .relative()
        .top(px(3. * (1. - e)))
        .opacity(e)
        .min_w_0()
        .truncate()
        .typo(Typo::Markdown)
        .font_weight(FontWeight::MEDIUM)
        .text_color(dim)
        .child(gpui_kit::StyledText::new(label.text.clone()).with_highlights(highlights));
    let elapsed = (!label.retry)
        .then_some(label.started_at)
        .flatten()
        .map(|start| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .font_family(SharedString::from(ui.fonts.mono.clone()))
                .text_size(px(pc_ui::tokens::text::CODE))
                .text_color(dim)
                .child(working_status::elapsed(now as i64 - start as i64))
        });
    let loader = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(10.))
        .child(pc_ui::WorkingMark::new(dim))
        .child(text)
        .children(elapsed);
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .h_full()
        .line_height(px(20.))
        .when_some(label.logo.clone(), |d, logo| {
            d.child(gpui_kit::img(logo).size(px(14.)).flex_none().mr(px(2.)))
        })
        .child(loader)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shimmer_peak_sweeps_twice_per_cycle() {
        let w = 100.;
        // At t = 0 the peak sits at x = W (mod 2W).
        assert!((shimmer_at(100., w, 0.) - 1.).abs() < 1e-5);
        assert_eq!(shimmer_at(0., w, 0.), 0.);
        // A quarter cycle on, the band has moved one width: the peak is at 0 (= 2W).
        assert!((shimmer_at(0., w, SHIMMER_CYCLE_S / 4.) - 1.).abs() < 1e-4);
        // Falls to zero 30% of a width from the peak.
        assert!(shimmer_at(130., w, 0.) < 1e-4);
        assert!((shimmer_at(115., w, 0.) - 0.5).abs() < 1e-4);
    }
}
