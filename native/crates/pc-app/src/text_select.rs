//! Transcript text selection: press and drag over assistant prose, then Ctrl+C (Cmd+C) copies,
//! as a browser selects the React transcript. The state and hit-testing live in
//! `pc_ui::selection`; this wires the pointer and keys and keeps the state in step with the
//! list (its keys are item indices).

use gpui_kit::{App, ClipboardItem, Context, Keystroke, MouseDownEvent, MouseMoveEvent, Window};
use pc_ui::selection::Selections;
use pc_ui::ui::Ui;

use crate::shell::Shell;

/// Install the window's selection state.
pub fn init(cx: &mut App) {
    cx.set_global(Selections::default());
}

impl Shell {
    /// Before the transcript paints: forget last frame's blocks, take the theme's highlight,
    /// and drop the selection when item indices moved under it.
    pub fn selection_frame(&mut self, cx: &App) {
        let Some(sel) = cx.try_global::<Selections>() else {
            return;
        };
        let mut s = sel.0.borrow_mut();
        if self.selection_epoch != self.timeline.keys_epoch {
            self.selection_epoch = self.timeline.keys_epoch;
            s.reset();
        }
        s.begin_frame();
        let p = &Ui::get(cx).palette;
        // `::selection` in light: `interactive-border-focus` at 18%. Dark keeps Chromium's
        // system highlight, which the same hue at 30% matches closely.
        let alpha = if p.dark { 0.30 } else { 0.18 };
        s.color = p.c("interactive-border-focus").opacity(alpha);
    }

    pub fn selection_press(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sel) = cx.try_global::<Selections>().cloned() else {
            return;
        };
        let mut s = sel.0.borrow_mut();
        let had = !s.is_empty();
        match (s.hit(e.position, window), e.click_count) {
            (Some(at), 1) => s.start(at),
            (Some(at), 2) => s.select_word(at),
            (Some(at), _) => s.select_block(at),
            (None, _) => s.clear(),
        }
        if had || !s.is_empty() {
            cx.notify();
        }
    }

    pub fn selection_drag(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sel) = cx.try_global::<Selections>().cloned() else {
            return;
        };
        let mut s = sel.0.borrow_mut();
        if !s.dragging || !e.dragging() {
            return;
        }
        if let Some(at) = s.hit(e.position, window)
            && s.extend(at)
        {
            cx.notify();
        }
    }

    /// A press elsewhere in the window drops the selection.
    pub fn selection_clear(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = cx.try_global::<Selections>().cloned() else {
            return;
        };
        let mut s = sel.0.borrow_mut();
        if !s.is_empty() {
            s.clear();
            cx.notify();
        }
    }

    pub fn selection_release(&mut self, cx: &mut Context<Self>) {
        if let Some(sel) = cx.try_global::<Selections>() {
            sel.0.borrow_mut().dragging = false;
        }
    }

    /// Ctrl+C / Cmd+C with text selected: copy it. `true` when handled.
    pub fn selection_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        let copy = ks.key == "c" && (m.control || m.platform) && !m.alt && !m.shift;
        if !copy {
            return false;
        }
        let Some(text) = cx
            .try_global::<Selections>()
            .and_then(|s| s.0.borrow().text())
        else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }
}
