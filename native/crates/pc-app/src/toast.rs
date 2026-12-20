//! Toasts: sonner as `components/ui/sonner.tsx` styles it, with the `toast.ts` wrapper's default
//! actions (OK on success and info, Copy on error and warning).
//!
//! Bottom right, 24 px in, 356 px wide. Collapsed, the newest toast is drawn in full and up to two
//! older ones peek out behind it: each lifted 14 px and scaled down 5% about its centre, at the
//! front toast's height, contents hidden. Hovering the stack expands it into a column with 14 px
//! gaps and holds every timer. A toast slides up and fades in over 400 ms and closes after 4 s.
//! Timers, not frames, drive the dismissal, so an idle stack draws nothing.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, BoxShadow, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px,
};
use pc_ui::motion::CubicBezier;
use pc_ui::{Icon, Palette, Ui};

use crate::shell::Shell;

/// sonner's `TOAST_LIFETIME`.
const LIFETIME: Duration = Duration::from_millis(4000);
/// Enter and restack transitions (`transition: transform 400ms, opacity 400ms`).
const ENTER: Duration = Duration::from_millis(400);
/// A closing toast fades for this long before it is dropped.
const EXIT: Duration = Duration::from_millis(200);
/// `VISIBLE_TOASTS_AMOUNT`.
const VISIBLE: usize = 3;
const WIDTH: f32 = 356.;
/// `--offset` and `GAP`.
const OFFSET: f32 = 24.;
const GAP: f32 = 14.;
/// CSS `ease`.
const EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Warning,
    Error,
}

impl ToastKind {
    fn icon(self) -> &'static str {
        match self {
            Self::Success => "toast-success",
            Self::Info => "toast-info",
            Self::Warning => "toast-warning",
            Self::Error => "toast-error",
        }
    }

    fn color(self) -> &'static str {
        match self {
            Self::Success => "status-success",
            Self::Info => "status-info",
            Self::Warning => "status-warning",
            Self::Error => "status-error",
        }
    }

    /// The `toast.ts` wrapper's default action.
    fn action(self) -> &'static str {
        match self {
            Self::Success | Self::Info => "OK",
            Self::Warning | Self::Error => "Copy",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Toast {
    id: u64,
    /// sonner's `id` option: a toast with the same key replaces this one in place.
    key: Option<String>,
    kind: ToastKind,
    title: SharedString,
    description: Option<SharedString>,
    created: Instant,
    /// Time left before it closes; counts down only while the stack is not hovered.
    remaining: Duration,
    /// When the countdown last resumed (`None` while held).
    running_since: Option<Instant>,
    closing: Option<Instant>,
}

impl Toast {
    /// `getToastCopyText`: the description, else the title.
    fn copy_text(&self) -> String {
        self.description
            .as_ref()
            .filter(|d| !d.is_empty())
            .unwrap_or(&self.title)
            .to_string()
    }
}

#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
    next_id: u64,
    hovered: bool,
    /// The front toast's measured height (collapsed peeks take it).
    front_height: Rc<Cell<f32>>,
}

impl Toasts {
    /// Queue a toast; returns its id. The caller arms its timer ([`Shell::toast`]).
    fn push(
        &mut self,
        kind: ToastKind,
        title: &str,
        description: Option<&str>,
        key: Option<String>,
    ) -> u64 {
        let description = description
            .filter(|d| !d.is_empty())
            .map(|d| SharedString::from(d.to_string()));
        if let Some(t) = self
            .items
            .iter_mut()
            .find(|t| key.is_some() && t.key == key && t.closing.is_none())
        {
            // sonner updates the toast's content and keeps its place and timer.
            t.kind = kind;
            t.title = title.to_string().into();
            t.description = description;
            return t.id;
        }
        self.next_id += 1;
        let now = Instant::now();
        self.items.push(Toast {
            id: self.next_id,
            key,
            kind,
            title: title.to_string().into(),
            description,
            created: now,
            remaining: LIFETIME,
            running_since: (!self.hovered).then_some(now),
            closing: None,
        });
        self.next_id
    }

    fn close(&mut self, id: u64) {
        if let Some(t) = self
            .items
            .iter_mut()
            .find(|t| t.id == id && t.closing.is_none())
        {
            t.closing = Some(Instant::now());
        }
    }

    /// Drop toasts whose exit finished. True when something is still animating.
    fn sweep(&mut self, now: Instant) -> bool {
        self.items
            .retain(|t| t.closing.is_none_or(|c| now.duration_since(c) < EXIT));
        self.items
            .iter()
            .any(|t| now.duration_since(t.created) < ENTER || t.closing.is_some())
    }

    /// Hold or resume every countdown.
    fn set_hovered(&mut self, hovered: bool) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        let now = Instant::now();
        for t in &mut self.items {
            if hovered {
                if let Some(since) = t.running_since.take() {
                    t.remaining = t.remaining.saturating_sub(now.duration_since(since));
                }
            } else {
                t.running_since = Some(now);
            }
        }
    }

    /// When toast `id` should close, if its countdown runs.
    fn deadline(&self, id: u64) -> Option<Instant> {
        let t = self
            .items
            .iter()
            .find(|t| t.id == id && t.closing.is_none())?;
        Some(t.running_since? + t.remaining)
    }
}

impl Shell {
    /// `toast.success|info|warning|error(title, { description })`.
    pub fn toast(
        &mut self,
        kind: ToastKind,
        title: &str,
        description: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let id = self.toasts.push(kind, title, description, None);
        self.arm_toast(id, cx);
        cx.notify();
    }

    /// A toast with sonner's `id`: a live toast with the same key is updated instead.
    pub fn toast_keyed(
        &mut self,
        kind: ToastKind,
        title: &str,
        key: String,
        cx: &mut Context<Self>,
    ) {
        let fresh = !self
            .toasts
            .items
            .iter()
            .any(|t| t.key.as_ref() == Some(&key));
        let id = self.toasts.push(kind, title, None, Some(key));
        if fresh {
            self.arm_toast(id, cx);
        }
        cx.notify();
    }

    /// `--toasts`: the parity capture's stack (React's eval pushes the same three).
    pub fn toast_demo(&mut self, cx: &mut Context<Self>) {
        self.toast(ToastKind::Success, "Copied to clipboard", None, cx);
        self.toast(
            ToastKind::Warning,
            "Follow-up limit reached",
            Some("Remove a pending message before adding another."),
            cx,
        );
        self.toast(
            ToastKind::Error,
            "Shell command failed",
            Some("server answered 409 (SESSION_IN_USE)"),
            cx,
        );
    }

    /// Close toast `id` when its countdown ends; re-arms while the stack is held.
    fn arm_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let wait = match self.toasts.deadline(id) {
            Some(at) => at.saturating_duration_since(Instant::now()),
            // Held by a hover: look again shortly.
            None if self.toasts.items.iter().any(|t| t.id == id) => Duration::from_millis(500),
            None => return,
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| match this.toasts.deadline(id) {
                Some(at) if at <= Instant::now() => {
                    this.toasts.close(id);
                    cx.notify();
                }
                _ => this.arm_toast(id, cx),
            });
        })
        .detach();
    }

    /// The toaster, drawn over everything at the window's bottom right.
    pub fn toaster(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = Instant::now();
        if self.toasts.sweep(now) {
            window.request_animation_frame();
        }
        if self.toasts.items.is_empty() {
            return None;
        }
        let ui = Ui::get(cx);
        let p = &ui.palette;
        let sans = ui.fonts.sans.clone();
        let expanded = self.toasts.hovered;
        let front_height = self.toasts.front_height.clone();
        let h = front_height.get().max(1.);
        let shown: Vec<&Toast> = self.toasts.items.iter().rev().take(VISIBLE).collect();

        let mut stack = div()
            .id("toaster")
            .absolute()
            .right(px(OFFSET))
            .bottom(px(OFFSET))
            .w(px(WIDTH))
            .font_family(sans)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.toasts.set_hovered(*hovered);
                cx.notify();
            }));
        if expanded {
            // A column from the bottom, newest last, at natural heights.
            stack = stack
                .flex()
                .flex_col_reverse()
                .gap(px(GAP))
                .children(shown.iter().map(|t| card(t, now, p, cx).into_any_element()));
        } else {
            stack = stack.h(px(h));
            // Back to front: the oldest shown peek first.
            for (i, t) in shown.iter().enumerate().rev() {
                if i == 0 {
                    let measure = front_height.clone();
                    stack = stack.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .w_full()
                            .child(card(t, now, p, cx))
                            .child(
                                canvas(
                                    move |bounds, _, _| measure.set(f32::from(bounds.size.height)),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            ),
                    );
                } else {
                    stack = stack.child(peek(i, h, t, now, p));
                }
            }
            // The first frame measures the front toast; draw again with its height.
            if front_height.get() == 0. {
                window.request_animation_frame();
            }
        }
        Some(stack.into_any_element())
    }
}

/// Enter progress (0 to 1) and the exit fade (1 to 0) of `t` at `now`.
fn presence(t: &Toast, now: Instant) -> (f32, f32) {
    let enter = EASE.ease(now.duration_since(t.created).as_secs_f32() / ENTER.as_secs_f32());
    let exit = t.closing.map_or(1., |c| {
        1. - (now.duration_since(c).as_secs_f32() / EXIT.as_secs_f32()).min(1.)
    });
    (enter, exit)
}

/// A collapsed toast behind the front one: its box only, lifted and scaled about its centre.
fn peek(index: usize, front: f32, t: &Toast, now: Instant, p: &Palette) -> impl IntoElement {
    let (enter, exit) = presence(t, now);
    let scale = 1. - 0.05 * index as f32;
    let (w, h) = (WIDTH * scale, front * scale);
    let bottom = GAP * index as f32 + (front - h) / 2.;
    div()
        .absolute()
        .left(px((WIDTH - w) / 2.))
        .bottom(px(bottom))
        .w(px(w))
        .h(px(h))
        .rounded(px(12. * scale))
        .bg(p.c("surface-elevated"))
        .shadow(shadow(p))
        .opacity(enter * exit)
}

/// One toast: icon, title and description, and the action.
fn card(t: &Toast, now: Instant, p: &Palette, cx: &Context<Shell>) -> impl IntoElement {
    let (enter, exit) = presence(t, now);
    let (id, kind, copy) = (t.id, t.kind, t.copy_text());
    div()
        .id(SharedString::from(format!("toast-{id}")))
        .relative()
        // `translateY(100%)` to 0 on the way in.
        .top(px((1. - enter) * 40.))
        .opacity(enter * exit)
        .flex()
        .items_center()
        .gap(px(10.))
        .w_full()
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(p.c("surface-elevated"))
        .shadow(shadow(p))
        .text_color(p.c("foreground"))
        .child(
            div()
                .flex()
                .flex_none()
                .size(px(16.))
                .ml(px(-3.))
                .mr(px(4.))
                .items_center()
                .justify_center()
                // sonner's 20 px icon overflows its 16 px box to the right by 1 px more than centring.
                .child(
                    div()
                        .ml(px(1.))
                        .child(Icon::new(kind.icon()).size(20.).color(p.c(kind.color()))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(t.title.clone()),
                )
                .when_some(t.description.clone(), |d, text| {
                    d.child(
                        div()
                            // The content column's 2 px gap plus the description's own 2 px.
                            .mt(px(4.))
                            .text_size(px(13.))
                            .line_height(px(18.2))
                            .text_color(p.c("muted-foreground"))
                            .child(text),
                    )
                }),
        )
        .child(
            div()
                .id(SharedString::from(format!("toast-action-{id}")))
                .flex_none()
                .h(px(24.))
                .flex()
                .items_center()
                .px_2()
                .rounded(px(7.))
                .bg(p.c("primary-base"))
                .text_color(p.c("primary-foreground"))
                .text_size(px(12.))
                .line_height(px(17.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if kind.action() == "Copy" {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copy.clone()));
                    }
                    this.toasts.close(id);
                    cx.notify();
                }))
                .child(kind.action()),
        )
}

/// `SHADOW_DARK` / `SHADOW_LIGHT`.
fn shadow(p: &Palette) -> Vec<BoxShadow> {
    let s = |x: f32, y: f32, blur: f32, spread: f32, rgba: (f32, f32, f32, f32), inset: bool| {
        BoxShadow {
            color: gpui_kit::Rgba {
                r: rgba.0 / 255.,
                g: rgba.1 / 255.,
                b: rgba.2 / 255.,
                a: rgba.3,
            }
            .into(),
            offset: point(px(x), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset,
        }
    };
    if p.dark {
        vec![
            s(0., 1., 0., 0., (255., 255., 255., 0.12), true),
            s(0., 0., 0., 1., (255., 255., 255., 0.08), true),
            s(0., 0., 0., 1., (0., 0., 0., 0.36), false),
            s(0., 1., 1., -0.5, (0., 0., 0., 0.22), false),
            s(0., 3., 3., -1.5, (0., 0., 0., 0.20), false),
            s(0., 6., 6., -3., (0., 0., 0., 0.16), false),
        ]
    } else {
        vec![
            s(0., 1., 0., 0., (255., 255., 255., 0.8), true),
            s(0., 0., 0., 1., (0., 0., 0., 0.04), true),
            s(0., 0., 0., 1., (0., 0., 0., 0.10), false),
            s(0., 1., 2., -0.5, (0., 0., 0., 0.08), false),
            s(0., 4., 8., -2., (0., 0., 0., 0.08), false),
            s(0., 12., 20., -4., (0., 0., 0., 0.08), false),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wrapper_picks_the_action_and_copy_text() {
        let mut toasts = Toasts::default();
        toasts.push(ToastKind::Error, "Shell command failed", Some("409"), None);
        toasts.push(ToastKind::Success, "Copied", None, None);
        assert_eq!(toasts.items[0].copy_text(), "409");
        assert_eq!(toasts.items[1].copy_text(), "Copied");
        assert_eq!(ToastKind::Error.action(), "Copy");
        assert_eq!(ToastKind::Info.action(), "OK");
    }

    #[test]
    fn hovering_holds_the_countdown() {
        let mut toasts = Toasts::default();
        let id = toasts.push(ToastKind::Info, "a", None, None);
        assert!(toasts.deadline(id).is_some());
        toasts.set_hovered(true);
        assert_eq!(toasts.deadline(id), None);
        toasts.set_hovered(false);
        let left = toasts.deadline(id).unwrap() - Instant::now();
        assert!(left <= LIFETIME && left > LIFETIME - Duration::from_millis(200));
    }

    #[test]
    fn a_repeated_key_updates_the_live_toast() {
        let mut toasts = Toasts::default();
        let a = toasts.push(ToastKind::Error, "one", None, Some("k".into()));
        let b = toasts.push(ToastKind::Error, "two", None, Some("k".into()));
        assert_eq!(a, b);
        assert_eq!(toasts.items.len(), 1);
        assert_eq!(toasts.items[0].title.as_ref(), "two");
        toasts.close(a);
        toasts.push(ToastKind::Error, "three", None, Some("k".into()));
        assert_eq!(toasts.items.len(), 2);
    }

    #[test]
    fn a_closed_toast_fades_then_goes() {
        let mut toasts = Toasts::default();
        let id = toasts.push(ToastKind::Info, "a", None, None);
        toasts.close(id);
        assert!(toasts.sweep(Instant::now()));
        assert_eq!(toasts.items.len(), 1);
        assert!(!toasts.sweep(Instant::now() + EXIT + ENTER));
        assert!(toasts.items.is_empty());
    }
}
