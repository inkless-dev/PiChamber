//! Main header (`Header.tsx`, desktop): session breadcrumb on the left; project action, server
//! button and (frameless windows) window controls on the right. The whole row drags the window.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px, rgb,
};
use pc_ui::tokens::chrome::HEADER_HEIGHT;
use pc_ui::{Icon, IconButton, Typo, TypoExt, Ui};

use crate::chrome::{drag_region, frameless, window_controls};
use crate::model::ShellModel;
use crate::shell::Shell;

pub fn render(
    model: &ShellModel,
    // The open new-session draft's folder label and branch (`None` without a draft).
    draft: Option<(String, Option<String>)>,
    // `BackgroundTasksMenu`'s button, while there are tasks.
    tasks: Option<gpui_kit::AnyElement>,
    sidebar_open: bool,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let p = Ui::get(cx).palette.clone();
    let session = model.selected();
    // Title, folder and branch: the open session's, else the draft's ("New session").
    let crumbs = match session {
        Some(s) => Some((
            s.title.clone(),
            model.project(&s.project_id).map(|p| p.label.clone()),
            s.branch.clone(),
        )),
        None => draft.map(|(label, branch)| ("New session".to_string(), Some(label), branch)),
    };
    // `leading-tight` (1.25) on the breadcrumb labels.
    let crumb = |text: String, color| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(14.))
            .line_height(px(17.5))
            .text_color(color)
            .child(text)
    };
    let mut trail = div().flex().min_w_0().items_center().gap(px(6.)).px_1();
    if let Some((title, project, branch)) = crumbs {
        trail = trail.child(crumb(title, p.c("foreground")));
        if let Some(project) = project {
            trail = trail
                .child(div().h(px(12.)).w(px(1.)).flex_none().bg(p.c("border")))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(crumb(project, p.c("subtle-foreground")))
                        .when_some(branch, |d, branch| {
                            d.child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(2.))
                                    .child(
                                        Icon::new("git-branch")
                                            .size(12.)
                                            .color(p.c("subtle-foreground")),
                                    )
                                    .child(crumb(branch, p.c("subtle-foreground"))),
                            )
                        }),
                );
        }
    }
    let left = div()
        .flex()
        .min_w_0()
        .items_center()
        .mr_3()
        .py(px(2.))
        .child(trail)
        .when(session.is_some(), |d| {
            d.child(
                div().ml(px(2.)).flex_none().child(
                    IconButton::new("session-actions", "more")
                        .dims(24., 18.)
                        .radius(50.),
                ),
            )
        });

    // Project action split button: `rounded-full border border-border/60 bg-surface-elevated`.
    let project_action = div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(28.))
        .rounded(px(50.))
        .border_1()
        .border_color(p.c("border/60"))
        .bg(p.c("surface-elevated"))
        .overflow_hidden()
        .child(
            div()
                .id("run-action")
                .h_full()
                .w(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover({
                    let c = p.c("interactive-hover");
                    move |s| s.bg(c)
                })
                .child(Icon::new("scan-2").color(p.c("foreground"))),
        )
        .child(
            div()
                .h_full()
                .border_l_1()
                .border_color(p.c("border"))
                .child(
                    IconButton::new("project-action-menu", "arrow-down-s")
                        .dims(28., 26.)
                        .radius(0.),
                ),
        );

    // `ProjectActionsButton` server chip: OS mark + server name.
    let server = div()
        .id("server-info")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(10.))
        .rounded(px(pc_ui::tokens::radius::MD))
        .cursor_pointer()
        .hover({
            let c = p.c("interactive-hover");
            move |s| s.bg(c)
        })
        // Brand colour of the server OS mark (Ubuntu orange), not a theme colour.
        .child(Icon::new(os_icon()).size(18.).color(rgb(0xe95420)))
        .child(
            div()
                .typo(Typo::UiLabel)
                .medium()
                .truncate()
                .text_color(p.c("foreground"))
                .child(model.server_label.clone()),
        );

    drag_region(div().id("header"))
        .h(px(HEADER_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .bg(p.c("background"))
        .pr_3()
        .child(div().w(px(12.)).h_full().flex_none())
        .when(!sidebar_open, |d| {
            d.child(
                div().mr_2().child(
                    IconButton::new("show-sessions", "layout-left")
                        .tooltip(
                            format!(
                                "Open sessions ({})",
                                crate::sidebar::shortcut_label("toggle_sidebar")
                            ),
                            pc_ui::Placement::default(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                ),
            )
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(left)
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .children(tasks)
                        .child(project_action)
                        .child(server),
                ),
        )
        .when(frameless(), |d| d.child(window_controls(window)))
}

/// The server's OS mark. The demo server is Ubuntu; the runtime info will supply it.
fn os_icon() -> &'static str {
    "ubuntu-fill"
}
