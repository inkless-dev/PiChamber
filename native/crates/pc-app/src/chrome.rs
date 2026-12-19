//! Frameless window chrome for Windows and Linux, as Electron does it (`usesFramelessChrome`):
//! header areas drag the window, double-click maximizes, classic minimize / maximize / close
//! buttons sit at the header's right end (`WindowsWindowControls.tsx`), and on Linux the app
//! handles edge resizing itself.

use gpui_kit::{
    AnyElement, App, CursorStyle, Decorations, InteractiveElement, IntoElement, MouseButton,
    ParentElement, ResizeEdge, Stateful, Styled, Window, WindowControlArea, div, px,
};
use pc_ui::{IconButton, Tone};

/// Resize band inside the window edge (client-side decorations only).
const RESIZE_BAND: f32 = 6.0;

/// Whether the app draws its own window frame.
pub fn frameless() -> bool {
    cfg!(any(target_os = "windows", target_os = "linux"))
}

/// Make a header element a window drag area (`app-region-drag`). Interactive children stop
/// mouse-down propagation (see `IconButton`), so only empty header space drags.
pub fn drag_region<E: InteractiveElement + Styled>(el: E) -> E {
    el.window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |ev, window, _| {
            if !cfg!(target_os = "linux") {
                return;
            }
            if ev.click_count >= 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
}

/// Minimize, maximize/restore and close: `h-12 w-11` squares, close turns red on hover.
pub fn window_controls(window: &Window) -> impl IntoElement {
    let maximized = window.is_maximized();
    div()
        .ml_1()
        .h(px(48.))
        .flex()
        .flex_none()
        .items_center()
        .child(
            IconButton::new("win-min", "subtract")
                .dims(44., 48.)
                .radius(0.)
                .on_click(|_, window, _| window.minimize_window())
                .window_area(WindowControlArea::Min),
        )
        .child(
            IconButton::new(
                "win-max",
                if maximized {
                    "fullscreen-exit"
                } else {
                    "checkbox-blank"
                },
            )
            .dims(44., 48.)
            .icon_size(14.)
            .radius(0.)
            .on_click(|_, window, _| window.zoom_window())
            .window_area(WindowControlArea::Max),
        )
        .child(
            IconButton::new("win-close", "close")
                .dims(44., 48.)
                .radius(0.)
                .tone(Tone::Danger)
                .on_click(|_, window, _| window.remove_window())
                .window_area(WindowControlArea::Close),
        )
}

/// Wrap the window content with Linux client-side resize edges when the compositor gave us
/// client decorations and the window is floating.
pub fn frame(content: AnyElement, window: &mut Window, _: &mut App) -> Stateful<gpui_kit::Div> {
    // Electron's frameless window has no drop-shadow margin, so the content fills the window.
    window.set_client_inset(px(0.));
    let root = div()
        .id("window-frame")
        .size_full()
        .relative()
        .child(content);
    let floating = match window.window_decorations() {
        Decorations::Client { tiling } => {
            !(tiling.top || tiling.bottom || tiling.left || tiling.right) && !window.is_maximized()
        }
        Decorations::Server => false,
    };
    if !floating {
        return root;
    }
    let band = px(RESIZE_BAND);
    let edge = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(id).absolute().cursor(cursor).on_mouse_down(
            MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            },
        )
    };
    root.child(
        edge("rz-t", ResizeEdge::Top, CursorStyle::ResizeUpDown)
            .top_0()
            .left(band)
            .right(band)
            .h(band),
    )
    .child(
        edge("rz-b", ResizeEdge::Bottom, CursorStyle::ResizeUpDown)
            .bottom_0()
            .left(band)
            .right(band)
            .h(band),
    )
    .child(
        edge("rz-l", ResizeEdge::Left, CursorStyle::ResizeLeftRight)
            .left_0()
            .top(band)
            .bottom(band)
            .w(band),
    )
    .child(
        edge("rz-r", ResizeEdge::Right, CursorStyle::ResizeLeftRight)
            .right_0()
            .top(band)
            .bottom(band)
            .w(band),
    )
    .child(
        edge(
            "rz-tl",
            ResizeEdge::TopLeft,
            CursorStyle::ResizeUpLeftDownRight,
        )
        .top_0()
        .left_0()
        .size(band),
    )
    .child(
        edge(
            "rz-tr",
            ResizeEdge::TopRight,
            CursorStyle::ResizeUpRightDownLeft,
        )
        .top_0()
        .right_0()
        .size(band),
    )
    .child(
        edge(
            "rz-bl",
            ResizeEdge::BottomLeft,
            CursorStyle::ResizeUpRightDownLeft,
        )
        .bottom_0()
        .left_0()
        .size(band),
    )
    .child(
        edge(
            "rz-br",
            ResizeEdge::BottomRight,
            CursorStyle::ResizeUpLeftDownRight,
        )
        .bottom_0()
        .right_0()
        .size(band),
    )
}
