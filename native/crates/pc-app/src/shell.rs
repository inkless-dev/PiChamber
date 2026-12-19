//! The app shell: sidebar, header, chat area with composer, and the panel rail
//! (`MainLayout.tsx` desktop arrangement).

use gpui_kit::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, point, px,
};
use pc_sync::Transcript;
use pc_ui::Ui;

use crate::model::{ShellModel, now_ms};
use crate::{chrome, composer, header, rail, sidebar, timeline};

pub struct Shell {
    model: ShellModel,
    /// The open session's transcript (static until the live store is wired in).
    transcript: Option<Transcript>,
    sidebar_open: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Initial scroll offset (`--scroll`), applied once the transcript has been laid out.
    pending_scroll: Option<f32>,
}

impl Shell {
    pub fn new(model: ShellModel, transcript: Option<Transcript>, cx: &mut Context<Self>) -> Self {
        Self {
            model,
            transcript,
            sidebar_open: true,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            pending_scroll: None,
        }
    }

    pub fn scroll_to(&mut self, y: f32) {
        self.pending_scroll = Some(y);
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        self.model.selected_session = Some(id);
        cx.notify();
    }

    pub fn select_project(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.model.selected_project = id;
        cx.notify();
    }

    pub fn new_session(&mut self, cx: &mut Context<Self>) {
        self.model.selected_session = None;
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = now_ms();
        let ui = Ui::get(cx);
        let (bg, fg, border) = (
            ui.palette.c("background"),
            ui.palette.c("foreground"),
            ui.palette.c("border"),
        );
        let sans = ui.fonts.sans.clone();
        let viewport_width = f32::from(window.viewport_size().width);
        // The web UI autofocuses the composer when a session opens; the editor (N1.8) will own
        // a real focus handle.
        let focused = true;
        if let Some(y) = self.pending_scroll
            && f32::from(self.scroll.max_offset().y) > 0.0
        {
            self.scroll.set_offset(point(px(0.), px(-y)));
            self.pending_scroll = None;
        } else if self.pending_scroll.is_some() {
            cx.notify();
        }

        let chat = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .border_t_1()
            .border_color(border)
            .bg(bg)
            .child(
                div()
                    .id("timeline")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(self.transcript.as_ref().map(|t| {
                        let rows: Vec<_> = t.visible_messages().collect();
                        timeline::render(&rows, cx)
                    })),
            )
            .child(composer::render(viewport_width, focused, cx));
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(bg)
            .child(chat)
            .child(
                div()
                    .h_full()
                    .border_t_1()
                    .border_color(border)
                    .child(rail::render(&rail::DEFAULT_ITEMS, None, cx)),
            );
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .bg(bg)
            .child(header::render(&self.model, self.sidebar_open, window, cx))
            .child(body);

        let mut root = div()
            .track_focus(&self.focus)
            .flex()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .font_family(sans);
        if self.sidebar_open {
            root = root.child(sidebar::render(&self.model, now, cx));
        }
        let root = root.child(main);
        chrome::frame(root.into_any_element(), window, cx)
    }
}
