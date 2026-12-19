//! The app shell: sidebar, header, chat area with composer, and the panel rail
//! (`MainLayout.tsx` desktop arrangement).

use futures::StreamExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, Window, div, list, px,
};
use pc_sync::Transcript;
use pc_ui::Ui;

use crate::icons::{Icons, Wake};
use crate::live::Live;

use crate::model::{ShellModel, now_ms};
use crate::{chrome, composer, header, rail, sidebar, timeline};

pub struct Shell {
    model: ShellModel,
    /// A transcript loaded with `--detail` (no server).
    transcript: Option<Transcript>,
    /// The server connection, when there is one.
    live: Option<Live>,
    timeline: timeline::TimelineState,
    icons: Icons,
    /// Wakes the window from worker and transport threads.
    wake: Wake,
    sidebar_open: bool,
    focus: FocusHandle,
    /// The assistant message under the pointer (its items share one hover).
    hovered_assistant: Option<String>,
    /// Initial scroll offset (`--scroll`), applied once the transcript has been laid out.
    pending_scroll: Option<f32>,
}

impl Shell {
    pub fn new(model: ShellModel, transcript: Option<Transcript>, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        // Transport and asset threads ping this channel; the UI thread then redraws, and the
        // redraw drains whatever arrived.
        cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = tx.unbounded_send(());
        });
        Self {
            model,
            transcript,
            live: None,
            timeline: timeline::TimelineState::default(),
            icons: {
                let w = wake.clone();
                pc_markdown::highlight::set_waker(move || w());
                Icons::new(wake.clone())
            },
            wake,
            sidebar_open: true,
            focus: cx.focus_handle(),
            hovered_assistant: None,
            pending_scroll: None,
        }
    }

    /// Connect to a server; the store then drives the sidebar and the transcript.
    pub fn connect(&mut self, base: &str) {
        let wake = self.wake.clone();
        let live = Live::connect(base, None, Box::new(move || wake()));
        self.model = live.shell_model(&self.model);
        self.live = Some(live);
    }

    /// Drain one frame's slice of the inbox before drawing.
    fn pump(&mut self, window: &mut Window) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let drained = live.drain(true);
        crate::frame_log::drain(None, drained.remaining);
        if drained.catalog || drained.transcript {
            self.model = live.shell_model(&self.model);
        }
        if drained.remaining > 0 {
            window.request_animation_frame();
        }
        for project in &mut self.model.projects {
            project.icon = self.icons.project(live.http(), &project.directory);
        }
    }

    pub fn scroll_to(&mut self, y: f32) {
        self.pending_scroll = Some(y);
        self.timeline.measure_all = true;
    }

    /// The open transcript: the store's selected session, or the `--detail` one.
    fn transcript(&self) -> Option<&Transcript> {
        match &self.live {
            Some(live) => live
                .store
                .selected()
                .and_then(|id| live.store.transcript(id)),
            None => self.transcript.as_ref(),
        }
    }

    /// One list item, built only when it is in or near the viewport.
    fn render_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (rows, items) = self.timeline.snapshot();
        let Some(item) = items.get(ix) else {
            return div().into_any_element();
        };
        let dark = Ui::get(cx).palette.dark;
        let mut logos = timeline::Logos::new();
        if let Some(provider) = timeline::item_provider(item, &rows)
            && let Some(image) = self.icons.logo(&provider, dark)
        {
            logos.insert(provider, image);
        }
        let Some(t) = self.transcript() else {
            return div().into_any_element();
        };
        let c = timeline::ItemCx {
            rows: &rows,
            t,
            logos: &logos,
            now: now_ms(),
            viewport_height: f32::from(window.viewport_size().height),
            hovered: self.hovered_assistant.as_deref(),
        };
        // Each item is a layout root; this wrapper gives the column (`mx_auto`) a parent to centre in.
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(timeline::render_item(item, &c, cx))
            .into_any_element()
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            live.open_session(Some(&id));
        }
        self.model.selected_session = Some(id);
        cx.notify();
    }

    pub fn select_project(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.model.selected_project = id;
        cx.notify();
    }

    /// Open every turn's activity rail (parity captures).
    pub fn expand_all(&mut self) {
        self.timeline.expand_all = true;
    }

    /// The pointer entered or left part of an assistant message.
    pub fn hover_assistant(&mut self, key: &str, hovered: bool, cx: &mut Context<Self>) {
        let next = if hovered {
            Some(key.to_string())
        } else if self.hovered_assistant.as_deref() == Some(key) {
            None
        } else {
            return;
        };
        if self.hovered_assistant != next {
            self.hovered_assistant = next;
            cx.notify();
        }
    }

    /// Open or close a turn's activity rail.
    pub fn toggle_turn(&mut self, turn_id: &str, cx: &mut Context<Self>) {
        self.timeline.toggle(turn_id);
        cx.notify();
    }

    pub fn new_session(&mut self, cx: &mut Context<Self>) {
        self.model.selected_session = None;
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_log::begin();
        self.pump(window);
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
        // Borrow the transcript next to (not through) `self.timeline`.
        let transcript = match &self.live {
            Some(live) => live
                .store
                .selected()
                .and_then(|id| live.store.transcript(id)),
            None => self.transcript.as_ref(),
        };
        let has_transcript = transcript.is_some();
        if let Some(t) = transcript {
            self.timeline.sync(t);
        }
        // `--scroll`: once every row is measured, scroll by pixels.
        if let Some(y) = self.pending_scroll {
            if self.timeline.list.is_scrolled_to_end().is_some() {
                self.timeline.list.scroll_by(px(y));
                self.pending_scroll = None;
            } else {
                cx.notify();
            }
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
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(has_transcript, |d| {
                        d.child(
                            list(self.timeline.list.clone(), cx.processor(Self::render_item))
                                .flex_1()
                                .min_h_0(),
                        )
                    }),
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
