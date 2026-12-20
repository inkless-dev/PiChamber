//! The right-hand context panel (`ContextPanel.tsx`) and what opens it (`ContextPanelRail`,
//! `openContextSurface`, the `open_right_sidebar`/`toggle_terminal`/`switch_context_surface`
//! shortcuts).
//!
//! State is per folder, as React keys `contextPanelByDirectory`: whether it is open, the
//! surface shown, expanded or not, and a width the user dragged (otherwise 45% of the chat
//! area). Opening, closing and expanding move the width (0 ↔ the panel's width ↔ the whole
//! area) while the content fades, 200 ms on `cubic-bezier(0.22, 1, 0.36, 1)`; switching
//! surfaces is instant. The content keeps the panel's width while the frame moves, so it is
//! clipped rather than reflowed. Dragging the 3 px handle on the left edge follows the pointer
//! (React steps every 100 ms and lets the transition smooth it; following directly is what
//! that approximates).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Styled, Window, div, px,
};
use pc_ui::motion::CubicBezier;
use pc_ui::{Icon, IconButton, Typo, TypoExt as _, Ui};
use serde_json::{Value, json};

use crate::shell::Shell;

pub const MIN_WIDTH: f32 = 380.;
pub const MAX_WIDTH: f32 = 1400.;
/// `CONTEXT_SURFACE_DEFAULT_WIDTH_FRACTION`.
const DEFAULT_FRACTION: f32 = 0.45;
const TRANSITION: Duration = Duration::from_millis(200);
/// `ui-store` keeps 20 folders' panel state.
const MAX_FOLDERS: usize = 20;

fn ease(t: f32) -> f32 {
    CubicBezier::new(0.22, 1., 0.36, 1.).ease(t)
}

/// The built-in surfaces (`lib/surfaces/registry.ts`), by rail id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Context,
    Files,
    Git,
    Terminal,
    Browser,
}

impl Surface {
    pub const ALL: [Surface; 5] = [
        Surface::Context,
        Surface::Files,
        Surface::Git,
        Surface::Terminal,
        Surface::Browser,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Surface::Context => "context",
            Surface::Files => "files",
            Surface::Git => "git",
            Surface::Terminal => "terminal",
            Surface::Browser => "browser",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Surface::Context => "Context",
            Surface::Files => "Files",
            Surface::Git => "Git",
            Surface::Terminal => "Terminal",
            Surface::Browser => "Browser",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Surface::Context => "pie-chart",
            Surface::Files => "file-text",
            Surface::Git => "git-branch",
            Surface::Terminal => "terminal-box",
            Surface::Browser => "global",
        }
    }
}

/// One folder's panel (`ContextPanelDirectoryState`, without the tab list yet).
#[derive(Debug, Clone, PartialEq)]
pub struct FolderPanel {
    pub open: bool,
    pub surface: Surface,
    pub expanded: bool,
    /// A width the user dragged; otherwise the default fraction of the area.
    pub width: Option<f32>,
    /// `touchedAt`, for keeping the most recent folders.
    pub touched: u64,
}

/// A drag of the left-edge handle.
#[derive(Debug, Clone, Copy)]
struct Resize {
    start_x: f32,
    start_width: f32,
    width: f32,
}

/// The frame's motion: where the current transition started, and toward what.
#[derive(Debug, Clone, Copy, Default)]
struct Motion {
    /// `(open, expanded)` the frame last settled toward.
    phase: Option<(bool, bool)>,
    from: (f32, f32),
    start: Option<Instant>,
    /// Width and opacity drawn last frame.
    shown: (f32, f32),
}

#[derive(Default)]
pub struct ContextPanels {
    folders: BTreeMap<String, FolderPanel>,
    clock: u64,
    resize: Option<Resize>,
    motion: Motion,
    /// The folder the frame was drawn for (switching folders does not animate).
    drawn_for: Option<String>,
}

/// How to draw the panel this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// The width the frame takes (or covers, when expanded).
    pub width: f32,
    /// The content's width (it is clipped, not reflowed, while the frame moves).
    pub content_width: f32,
    pub opacity: f32,
    pub expanded: bool,
    pub animating: bool,
}

pub fn clamp_width(width: f32, area: f32) -> f32 {
    width.min(MAX_WIDTH).min(area).max(MIN_WIDTH.min(area))
}

impl ContextPanels {
    /// Restore the saved document (`{ folder: { open, surface, expanded, width } }`).
    pub fn restore(doc: &Value) -> Self {
        let mut panels = Self::default();
        if let Some(map) = doc.as_object() {
            for (folder, v) in map {
                let Some(surface) = v["surface"].as_str().and_then(Surface::from_id) else {
                    continue;
                };
                panels.clock += 1;
                panels.folders.insert(
                    folder.clone(),
                    FolderPanel {
                        open: v["open"].as_bool().unwrap_or(false),
                        surface,
                        expanded: v["expanded"].as_bool().unwrap_or(false),
                        width: v["width"].as_f64().map(|w| w as f32),
                        touched: v["touched"].as_u64().unwrap_or(panels.clock),
                    },
                );
            }
        }
        panels.clock = panels
            .folders
            .values()
            .map(|f| f.touched)
            .max()
            .unwrap_or(0);
        panels
    }

    pub fn to_doc(&self) -> Value {
        let mut map = serde_json::Map::new();
        for (folder, f) in &self.folders {
            let mut v = json!({
                "open": f.open,
                "surface": f.surface.id(),
                "expanded": f.expanded,
                "touched": f.touched,
            });
            if let Some(w) = f.width {
                v["width"] = json!(w);
            }
            map.insert(folder.clone(), v);
        }
        Value::Object(map)
    }

    pub fn get(&self, folder: &str) -> Option<&FolderPanel> {
        self.folders.get(folder)
    }

    /// The surface open in `folder`, if the panel is open.
    pub fn open_surface(&self, folder: &str) -> Option<Surface> {
        self.folders
            .get(folder)
            .filter(|f| f.open)
            .map(|f| f.surface)
    }

    fn touch(&mut self, folder: &str, surface: Surface) -> &mut FolderPanel {
        self.clock += 1;
        let clock = self.clock;
        if !self.folders.contains_key(folder) && self.folders.len() >= MAX_FOLDERS {
            // `clampContextPanelRoots`: the least recently used folder goes.
            if let Some(oldest) = self
                .folders
                .iter()
                .min_by_key(|(_, f)| f.touched)
                .map(|(k, _)| k.clone())
            {
                self.folders.remove(&oldest);
            }
        }
        let f = self
            .folders
            .entry(folder.to_owned())
            .or_insert(FolderPanel {
                open: false,
                surface,
                expanded: false,
                width: None,
                touched: clock,
            });
        f.touched = clock;
        f
    }

    /// `openContextSurface`: the surface shown and open toggles closed; anything else opens.
    pub fn toggle_surface(&mut self, folder: &str, surface: Surface) {
        let f = self.touch(folder, surface);
        if f.open && f.surface == surface {
            f.open = false;
        } else {
            f.open = true;
            f.surface = surface;
        }
    }

    /// `open_right_sidebar`: open on the last surface, Git when there is none; never closes.
    pub fn open(&mut self, folder: &str) {
        let surface = self.folders.get(folder).map_or(Surface::Git, |f| f.surface);
        let f = self.touch(folder, surface);
        f.open = true;
    }

    pub fn close(&mut self, folder: &str) {
        if let Some(f) = self.folders.get_mut(folder) {
            f.open = false;
            self.resize = None;
        }
    }

    pub fn toggle_expanded(&mut self, folder: &str) {
        if let Some(f) = self.folders.get_mut(folder) {
            f.expanded = !f.expanded;
            self.resize = None;
        }
    }

    pub fn resizing(&self) -> bool {
        self.resize.is_some()
    }

    /// The panel's width in `folder` for an area `area` px wide.
    fn width_of(&self, folder: &str, area: f32) -> f32 {
        let dragged = self.folders.get(folder).and_then(|f| f.width);
        clamp_width(dragged.unwrap_or(area * DEFAULT_FRACTION), area)
    }

    pub fn start_resize(&mut self, folder: &str, x: f32, area: f32) {
        let open = self
            .folders
            .get(folder)
            .is_some_and(|f| f.open && !f.expanded);
        if open {
            let width = self.width_of(folder, area);
            self.resize = Some(Resize {
                start_x: x,
                start_width: width,
                width,
            });
        }
    }

    /// The pointer moved during a drag: `true` when the width changed.
    pub fn drag_to(&mut self, x: f32, area: f32) -> bool {
        let Some(r) = self.resize.as_mut() else {
            return false;
        };
        let next = clamp_width((r.start_width + r.start_x - x).round(), area);
        let changed = next != r.width;
        r.width = next;
        changed
    }

    /// The drag ended: keep the width for `folder`.
    pub fn end_resize(&mut self, folder: &str) -> bool {
        let Some(r) = self.resize.take() else {
            return false;
        };
        if let Some(f) = self.folders.get_mut(folder) {
            f.width = Some(r.width);
        }
        true
    }

    /// The frame for `folder` in an area `area` px wide, at `now`; `None` once closed and
    /// settled.
    pub fn layout(&mut self, folder: Option<&str>, area: f32, now: Instant) -> Option<Layout> {
        let state = folder.and_then(|f| self.folders.get(f));
        let (open, expanded) = state.map_or((false, false), |f| (f.open, f.expanded));
        let content = match (self.resize, folder) {
            (Some(r), _) => r.width,
            (None, Some(f)) => self.width_of(f, area),
            (None, None) => clamp_width(area * DEFAULT_FRACTION, area),
        };
        let target = match (open, expanded) {
            (false, _) => (0., 0.),
            (true, false) => (content, 1.),
            (true, true) => (area, 1.),
        };
        let m = &mut self.motion;
        let same_folder = self.drawn_for.as_deref() == folder;
        if m.phase != Some((open, expanded)) {
            // A new folder shows its own state at once; a toggle in this one animates.
            if same_folder && m.phase.is_some() {
                m.from = m.shown;
                m.start = Some(now);
            } else {
                m.start = None;
            }
            m.phase = Some((open, expanded));
        }
        self.drawn_for = folder.map(str::to_owned);
        let t = m.start.map_or(1., |s| {
            (now.saturating_duration_since(s).as_secs_f32() / TRANSITION.as_secs_f32()).min(1.)
        });
        let animating = t < 1.;
        // Drags and window resizes follow at once; only the toggle eases.
        let shown = if animating && self.resize.is_none() {
            let e = ease(t);
            (
                m.from.0 + (target.0 - m.from.0) * e,
                m.from.1 + (target.1 - m.from.1) * e,
            )
        } else {
            m.start = None;
            target
        };
        m.shown = shown;
        if !open && !animating {
            return None;
        }
        Some(Layout {
            width: shown.0,
            content_width: if expanded {
                shown.0.max(content)
            } else {
                content
            },
            opacity: shown.1,
            expanded,
            animating,
        })
    }
}

impl Shell {
    /// The folder the panel belongs to: the open session's, or the draft's.
    pub fn panel_folder(&self) -> Option<String> {
        self.session_directory()
    }

    fn save_panels(&mut self) {
        let doc = self.panels.to_doc();
        self.persist.save_context_panel(doc);
    }

    /// A rail button.
    pub fn rail_click(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.panel_folder() else {
            return;
        };
        self.panels.toggle_surface(&folder, surface);
        self.after_panel_change(&folder, window, cx);
    }

    /// `open_right_sidebar` (Mod+B).
    pub fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(folder) = self.panel_folder() else {
            return false;
        };
        self.panels.open(&folder);
        self.after_panel_change(&folder, window, cx);
        true
    }

    /// `switch_context_surface` + digit: the nth rail item, toggled.
    pub fn switch_surface(
        &mut self,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match Surface::ALL.get(n) {
            Some(surface) => {
                self.rail_click(*surface, window, cx);
                true
            }
            None => false,
        }
    }

    pub fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(folder) = self.panel_folder() {
            self.panels.close(&folder);
            self.after_panel_change(&folder, window, cx);
        }
    }

    fn after_panel_change(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        // React focuses the panel as it opens, so Escape reaches it.
        if self.panels.open_surface(folder).is_some() {
            self.panel_focus.focus(window, cx);
        } else if self.panel_focus.contains_focused(window, cx) || window.focused(cx).is_none() {
            // The focused panel is going away: hand the keyboard back to the shell.
            self.focus.focus(window, cx);
        }
        self.save_panels();
        cx.notify();
    }

    pub fn panel_drag(&mut self, x: f32, area: f32, cx: &mut Context<Self>) {
        if self.panels.drag_to(x, area) {
            cx.notify();
        }
    }

    pub fn panel_drop(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.panel_folder() else {
            return;
        };
        if self.panels.end_resize(&folder) {
            self.save_panels();
            cx.notify();
        }
    }

    /// The panel beside the chat (or over it, expanded); `None` when closed.
    pub fn context_panel(
        &mut self,
        area: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let folder = self.panel_folder();
        let layout = self
            .panels
            .layout(folder.as_deref(), area, Instant::now())?;
        if layout.animating {
            window.request_animation_frame();
        }
        let folder = folder?;
        let state = self.panels.get(&folder)?.clone();
        if state.surface == Surface::Git {
            self.git_panel_sync(&folder, window, cx);
        }
        if state.surface == Surface::Files {
            self.files_panel.panel_width = layout.content_width;
            self.files_panel_sync(&folder, window, cx);
        }
        // The slot is the header less its actions (`gap-1 px-1.5`, two 32 px buttons) and its
        // own `px-1`.
        let slot_width = layout.content_width - 80. - 8.;
        let slot = match state.surface {
            Surface::Git => Some(self.git_header(slot_width, cx)),
            Surface::Files => Some(self.files_header(cx)),
            _ => None,
        };
        let body = self.panel_body(state.surface, window, cx);
        let p = &Ui::get(cx).palette;
        let (border, background) = (p.c("border"), p.c("background"));
        let (hover, active) = (p.c("interactive-border/80"), p.c("interactive-border"));
        let resizing = self.panels.resizing();
        let content = div()
            .relative()
            .h_full()
            .min_h_0()
            .flex_none()
            .flex()
            .flex_col()
            .w(px(layout.content_width))
            .opacity(layout.opacity)
            .child(header(&state, slot, cx))
            .child(div().flex_1().min_h_0().child(body));
        let frame = div()
            .id("context-panel")
            .track_focus(&self.panel_focus)
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(background)
            .w(px(layout.width))
            .map(|d| {
                if layout.expanded {
                    d.absolute().top_0().bottom_0().right_0()
                } else {
                    d.relative().flex_none()
                }
            })
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                // Escape inside the panel closes it (the terminal keeps its own Escape).
                if e.keystroke.key == "escape"
                    && this
                        .panel_folder()
                        .and_then(|f| this.panels.open_surface(&f))
                        .is_some_and(|s| s != Surface::Terminal)
                {
                    this.close_panel(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(content)
            // `w-px bg-border` on both edges; the left one only beside the chat.
            .when(!layout.expanded, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(1.))
                        .bg(border),
                )
            })
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .h_full()
                    .w(px(1.))
                    .bg(border),
            )
            .when(state.open && !state.expanded, |d| {
                d.child(
                    div()
                        .id("context-panel-resize")
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(3.))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .when(resizing, |d| d.bg(active))
                        .when(!resizing, |d| d.hover(move |s| s.bg(hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &gpui_kit::MouseDownEvent, _, cx| {
                                if let Some(folder) = this.panel_folder() {
                                    this.panels.start_resize(
                                        &folder,
                                        f32::from(e.position.x),
                                        area,
                                    );
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                )
            });
        Some(frame.into_any_element())
    }

    /// One surface's content.
    fn panel_body(
        &mut self,
        surface: Surface,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if surface == Surface::Git {
            return self.git_body(_window, cx);
        }
        if surface == Surface::Files {
            return self.files_body(cx);
        }
        let p = &Ui::get(cx).palette;
        // Surfaces are ported one at a time; until then the panel says which is coming.
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .typo(Typo::UiLabel)
            .text_color(p.c("muted-foreground"))
            .child(format!(
                "{} is not available in this build yet.",
                surface.title()
            ))
            .into_any_element()
    }
}

/// `<header className="flex h-10 items-stretch border-b border-border">`: icon and title on
/// the left, expand and close on the right.
fn header(state: &FolderPanel, slot: Option<AnyElement>, cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let surface = state.surface;
    let button = |id: &'static str, icon: &'static str, label: &'static str| {
        IconButton::new(id, icon)
            .size(32.)
            .icon_size(16.)
            .tooltip(label, pc_ui::Placement::new(pc_ui::Side::Bottom, 4.))
    };
    let expanded = state.expanded;
    let has_slot = slot.is_some();
    div()
        .flex()
        .flex_none()
        .h(px(40.))
        .items_stretch()
        .border_b_1()
        .border_color(p.c("border"))
        .when_some(slot, |d, slot| d.child(slot))
        .when(!has_slot, |d| {
            d.child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .px_3()
                    .child(
                        Icon::new(surface.icon())
                            .size(14.)
                            .color(p.c("muted-foreground")),
                    )
                    .child(
                        div()
                            .truncate()
                            .typo(Typo::UiLabel)
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(p.c("foreground"))
                            .child(SharedString::from(surface.title())),
                    ),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px(px(6.))
                .child({
                    let shell = cx.entity().downgrade();
                    button(
                        "context-panel-expand",
                        if expanded {
                            "fullscreen-exit"
                        } else {
                            "fullscreen"
                        },
                        if expanded {
                            "Collapse panel"
                        } else {
                            "Expand panel"
                        },
                    )
                    .on_click(move |_, _, cx| {
                        let _ = shell.update(cx, |this, cx| {
                            if let Some(folder) = this.panel_folder() {
                                this.panels.toggle_expanded(&folder);
                                this.save_panels();
                                cx.notify();
                            }
                        });
                    })
                })
                .child({
                    let shell = cx.entity().downgrade();
                    button("context-panel-close", "close", "Close panel").on_click(
                        move |_, window, cx| {
                            let _ = shell.update(cx, |this, cx| this.close_panel(window, cx));
                        },
                    )
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_clicks_toggle_and_switch() {
        let mut p = ContextPanels::default();
        p.toggle_surface("/a", Surface::Git);
        assert_eq!(p.open_surface("/a"), Some(Surface::Git));
        p.toggle_surface("/a", Surface::Terminal);
        assert_eq!(p.open_surface("/a"), Some(Surface::Terminal));
        p.toggle_surface("/a", Surface::Terminal);
        assert_eq!(p.open_surface("/a"), None);
        // Mod+B reopens the last surface and never closes.
        p.open("/a");
        p.open("/a");
        assert_eq!(p.open_surface("/a"), Some(Surface::Terminal));
        // Another folder has its own state; Mod+B there falls back to Git.
        p.open("/b");
        assert_eq!(p.open_surface("/b"), Some(Surface::Git));
    }

    #[test]
    fn width_defaults_to_a_fraction_and_drags_are_clamped_and_kept() {
        let mut p = ContextPanels::default();
        p.toggle_surface("/a", Surface::Git);
        let t = Instant::now();
        let l = p.layout(Some("/a"), 1000., t).unwrap();
        assert_eq!(l.width, 450.);
        p.start_resize("/a", 500., 1000.);
        assert!(p.drag_to(400., 1000.));
        p.drag_to(-2000., 1000.);
        assert_eq!(p.layout(Some("/a"), 1000., t).unwrap().width, 1000.);
        p.drag_to(900., 1000.);
        assert!(p.end_resize("/a"));
        assert_eq!(p.get("/a").unwrap().width, Some(MIN_WIDTH));
    }

    #[test]
    fn toggles_animate_and_closing_lets_go_after_the_transition() {
        let mut p = ContextPanels::default();
        let t = Instant::now();
        p.toggle_surface("/a", Surface::Git);
        // First draw of the folder: no animation.
        assert!(!p.layout(Some("/a"), 1000., t).unwrap().animating);
        p.close("/a");
        // The transition starts with the first frame drawn after the toggle.
        let start = p.layout(Some("/a"), 1000., t).unwrap();
        assert!(start.animating && start.width == 450.);
        let mid = p
            .layout(Some("/a"), 1000., t + Duration::from_millis(60))
            .unwrap();
        assert!(mid.animating && mid.width < 450. && mid.width > 0.);
        let later = t + Duration::from_millis(400);
        assert!(p.layout(Some("/a"), 1000., later).is_none());
    }

    #[test]
    fn the_document_round_trips() {
        let mut p = ContextPanels::default();
        p.toggle_surface("/a", Surface::Files);
        p.toggle_expanded("/a");
        let q = ContextPanels::restore(&p.to_doc());
        assert_eq!(q.get("/a"), p.get("/a"));
    }
}
