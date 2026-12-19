//! The app shell: sidebar, header, chat area with composer, and the panel rail
//! (`MainLayout.tsx` desktop arrangement).

use gpui_kit::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window,
    div,
};
use pc_ui::Ui;

use crate::model::{ShellModel, now_ms};
use crate::{chrome, composer, header, rail, sidebar};

pub struct Shell {
    model: ShellModel,
    sidebar_open: bool,
    focus: FocusHandle,
}

impl Shell {
    pub fn new(model: ShellModel, cx: &mut Context<Self>) -> Self {
        Self {
            model,
            sidebar_open: true,
            focus: cx.focus_handle(),
        }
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

        let chat = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .border_t_1()
            .border_color(border)
            .bg(bg)
            // Timeline (N1.7) goes here.
            .child(div().flex_1().min_h_0())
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
