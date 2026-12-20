//! Desktop session sidebar (workspace view): nav row, toolbar, folder list and session cards.
//! Geometry and colours come from the React layout dump (`tools/parity/dump-layout.mjs`):
//! `SidebarNav.tsx`, `SidebarHeader.tsx`, `SessionSidebar.tsx`, `SessionNodeItem.tsx`.

use gpui_kit::{
    BoxShadow, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, point, px,
};
use pc_ui::tokens::chrome::HEADER_HEIGHT;
use pc_ui::{
    Icon, IconButton, Palette, Placement, ProjectIcon, Side, Tip, Tone, Typo, TypoExt, Ui,
};

use crate::chrome::drag_region;
use crate::model::{SessionRow, ShellModel, compact_age};
use crate::shell::Shell;

const ROW_RADIUS: f32 = 12.0; // rounded-xl

#[allow(clippy::too_many_arguments)]
pub fn render(
    width: f32,
    model: &ShellModel,
    renaming: Option<&crate::session_menu::Renaming>,
    limit: usize,
    now: f64,
    scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let p = Ui::get(cx).palette.clone();
    div()
        .id("sidebar")
        .w(px(width))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(p.c("sidebar"))
        .text_color(p.c("foreground"))
        // shadow-[inset_-2px_0_10px_-2px_rgba(0,0,0,0.06)]
        .shadow(vec![BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., 0.06),
            offset: point(px(-2.), px(0.)),
            blur_radius: px(10.),
            spread_radius: px(-2.),
            inset: true,
        }])
        .child(nav_row(&p, cx))
        .child(toolbar())
        .child(folders(model, &p, window, cx))
        .child(session_list(
            model, renaming, limit, now, scroll, &p, window, cx,
        ))
        .child(footer())
}

/// `SidebarNav`: New session on the left, Hide sessions on the right; the row drags the window.
fn nav_row(p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement {
    let (muted, fg) = (p.c("muted-foreground"), p.c("foreground"));
    drag_region(div().id("sidebar-nav"))
        .h(px(HEADER_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .pr_3()
        .child(div().w(px(12.)).h_full().flex_none())
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("new-session")
                        .group("new-session")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .pl_2()
                        .cursor_pointer()
                        .text_color(muted)
                        .hover(move |s| s.text_color(fg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| this.new_session(cx)))
                        .child(
                            Icon::new("chat-new")
                                .color(muted)
                                .group_hover_color("new-session", fg),
                        )
                        .child(div().typo(Typo::UiLabel).truncate().child("New session")),
                )
                .child(
                    IconButton::new("hide-sessions", "layout-left")
                        .tooltip(
                            format!("Hide sessions ({})", shortcut_label("toggle_sidebar")),
                            Placement::default(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                ),
        )
}

/// `SidebarHeader`: Add folder / Archive on the left, Search / Select on the right.
fn toolbar() -> impl IntoElement {
    // `side="bottom" sideOffset={4}` on every header action.
    let small = |id: &'static str, icon: &'static str, tip: &'static str| {
        IconButton::new(id, icon)
            .size(24.)
            .tone(Tone::Quiet)
            .tooltip(tip, Placement::new(Side::Bottom, 4.))
    };
    div().flex_none().px_2().py_1().child(
        div()
            .flex()
            .min_h(px(32.))
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(small("add-folder", "folder-add", "Add folder"))
                    .child(small("archive", "archive", "Archive")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(small("search-sessions", "search", "Search sessions"))
                    .child(small(
                        "select-sessions",
                        "checkbox-multiple",
                        "Select sessions",
                    )),
            ),
    )
}

/// Folder filter: All sessions, one row per project, Add folder.
fn folders(
    model: &ShellModel,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let mut list = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px_2()
        .pt_1()
        .pb_2()
        .border_b_1()
        .border_color(p.c("border/40"));
    list = list.child(
        nav_item(
            "all-sessions".into(),
            model.selected_project.is_none(),
            p,
            window,
            cx,
            NavIcon::Named("chat-history"),
            "All sessions".into(),
        )
        .on_click(cx.listener(|this, _, _, cx| this.select_project(None, cx))),
    );
    for project in &model.projects {
        let id = project.id.clone();
        list = list.child(
            nav_item(
                SharedString::from(format!("folder-{}", project.id)),
                model.selected_project.as_deref() == Some(&project.id),
                p,
                window,
                cx,
                NavIcon::Project(project.label.clone(), project.icon.clone()),
                project.label.clone().into(),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select_project(Some(id.clone()), cx))),
        );
    }
    list.child(nav_item(
        "add-folder-row".into(),
        false,
        p,
        window,
        cx,
        NavIcon::Named("add"),
        "Add folder".into(),
    ))
}

enum NavIcon {
    Named(&'static str),
    Project(String, Option<pc_ui::IconImage>),
}

/// `rounded-xl px-3 py-2` row with a 16 px icon and a label; selected rows take the selection
/// fill and foreground text.
fn nav_item(
    id: SharedString,
    selected: bool,
    p: &Palette,
    window: &mut Window,
    cx: &mut gpui_kit::App,
    icon: NavIcon,
    label: SharedString,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    // `transition-colors`: the hover fill and text fade.
    let fade = pc_ui::hover_fade::track(id.clone(), window, cx);
    let fg = if selected {
        p.c("foreground")
    } else {
        p.c("muted-foreground")
    };
    let hover_bg = p.c("interactive-hover");
    let hover_fg = p.c("foreground");
    let group = id.clone();
    let t = if selected { 0. } else { fade.t };
    let color = pc_ui::hover_fade::lerp(fg, hover_fg, t);
    let icon = match icon {
        NavIcon::Named(name) => Icon::new(name).color(color).into_any_element(),
        NavIcon::Project(label, image) => ProjectIcon::new(label).image(image).into_any_element(),
    };
    let mut row = div()
        .id(id)
        .group(group)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(36.))
        .px_3()
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .text_color(color)
        .child(icon)
        .child(div().min_w_0().truncate().typo(Typo::UiLabel).child(label));
    if selected {
        row = row.bg(p.c("interactive-selection"));
    } else {
        row = row.bg(pc_ui::hover_fade::lerp(
            gpui_kit::transparent_black(),
            hover_bg,
            t,
        ));
    }
    fade.listen(row)
}

/// Sessions the list shows at first, and how many more each Show more adds.
pub const SESSIONS_PAGE: usize = 30;

/// The sessions, newest first, the first `limit` of them, then `renderPaginationButtons`:
/// Show N more sessions while some are hidden, Show fewer sessions once more than a page shows.
#[allow(clippy::too_many_arguments)]
fn session_list(
    model: &ShellModel,
    renaming: Option<&crate::session_menu::Renaming>,
    limit: usize,
    now: f64,
    scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let rows = model.visible_sessions();
    let total = rows.len();
    let remaining = total.saturating_sub(limit);
    let mut list = div().flex().flex_col().gap_1().px_2();
    for row in rows.into_iter().take(limit) {
        let selected = model.selected_session.as_deref() == Some(&row.id);
        let project = model.project(&row.project_id);
        let label = project.map(|p| p.label.clone()).unwrap_or_default();
        let icon = project.and_then(|p| p.icon.clone());
        let renaming = renaming.filter(|r| r.session == row.id);
        list = list.child(session_card(
            row, &label, icon, selected, renaming, now, p, window, cx,
        ));
    }
    if remaining > 0 {
        let label = if remaining == 1 {
            "Show 1 more session".to_owned()
        } else {
            format!("Show {remaining} more sessions")
        };
        list = list.child(
            session_like_button("sessions-more", "arrow-down-s", label, p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.sessions_limit += SESSIONS_PAGE;
                    cx.notify();
                },
            )),
        );
    }
    if limit > SESSIONS_PAGE && total > SESSIONS_PAGE {
        list = list.child(
            session_like_button("sessions-fewer", "arrow-up-s", "Show fewer sessions", p).on_click(
                cx.listener(|this, _, _, cx| {
                    this.sessions_limit = SESSIONS_PAGE;
                    cx.notify();
                }),
            ),
        );
    }
    let (handle, smooth) = scroll;
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(pc_ui::smooth_scroll::layer(
            pc_ui::smooth_scroll::WheelTarget::Handle(handle.clone(), smooth),
        ))
        .child(
            div()
                .id("session-list")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&handle)
                .pt(px(12.))
                .pb_1()
                .child(list),
        )
}

/// `SidebarSessionLikeButton`: a session-row-shaped button (`my-0.5 gap-1.5 rounded-xl px-3
/// py-2`) with a muted icon and label.
fn session_like_button(
    id: &'static str,
    icon: &'static str,
    label: impl Into<SharedString>,
    p: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let muted = p.c("muted-foreground");
    div()
        .id(id)
        .my(px(2.))
        .flex()
        .w_full()
        .items_center()
        .gap(px(6.))
        .rounded(px(12.))
        .px_3()
        .py_2()
        .cursor_pointer()
        .hover(|s| s.bg(p.c("interactive-hover")))
        .child(
            div()
                .flex_none()
                .child(Icon::new(icon).size(16.).color(muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .typo(Typo::UiLabel)
                .text_color(muted)
                .child(label.into()),
        )
}

/// `SessionNodeItem`: title (+ sandbox lock) with the compact age at the right, which swaps to
/// an Archive button on hover; the project icon and name below.
#[allow(clippy::too_many_arguments)]
fn session_card(
    row: &SessionRow,
    project_label: &str,
    project_icon: Option<pc_ui::IconImage>,
    selected: bool,
    renaming: Option<&crate::session_menu::Renaming>,
    now: f64,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement {
    let group: SharedString = format!("card-{}", row.id).into();
    let card_id = SharedString::from(format!("session-{}", row.id));
    // `transition-colors` on the row, `transition-opacity` on the age and quick actions.
    let fade = pc_ui::hover_fade::track(card_id.clone(), window, cx);
    let id = row.id.clone();
    // `showWorkingOverlay`: rows always have the quick Archive action, so the overlay gives
    // way to it on hover.
    let working = row.working && renaming.is_none();
    let mut title_row = div()
        .flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(6.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .typo(Typo::UiLabel)
                .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                .text_color(p.c("foreground"))
                .child(row.title.clone()),
        );
    if row.sandboxed {
        title_row = title_row.child(
            div()
                .mt(px(2.))
                .child(Icon::new("lock").size(14.).color(p.c("subtle-foreground"))),
        );
    }
    let age = div()
        .flex()
        .items_center()
        .justify_end()
        .h_full()
        .typo(Typo::Micro)
        .text_color(p.c("subtle-foreground"))
        .whitespace_nowrap()
        .opacity(1. - fade.t)
        // Under the working overlay, where the fade hides it.
        .when(working, |d| d.opacity(0.))
        // A session waiting on the user shows the needs-input dot where its age goes.
        .map(|d| match &row.needs_input {
            Some(pending) => d.child(
                crate::dialog_dock::needs_input_dot(p)
                    .id(SharedString::from(format!("needs-input-{}", row.id)))
                    .title(needs_input_label(pending)),
            ),
            None => d.child(compact_age(row.updated_ms, now)),
        });
    let archive = div()
        .absolute()
        .top_0()
        .right_0()
        .bottom_0()
        .flex()
        .items_center()
        .justify_end()
        .opacity(fade.t)
        .child({
            let (shell, id) = (cx.entity().downgrade(), row.id.clone());
            IconButton::new(SharedString::from(format!("archive-{}", row.id)), "archive")
                .size(24.)
                .icon_size(14.)
                .tooltip("Archive", Placement::new(Side::Left, 8.))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = shell.update(cx, |this, cx| this.archive_session(&id, cx));
                })
        });
    title_row = title_row.child(
        div()
            .relative()
            .ml(px(4.))
            .h(px(20.))
            .min_w(px(24.))
            .flex_none()
            .child(age)
            .child(archive),
    );
    let meta = div()
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(
            ProjectIcon::new(project_label.to_string())
                .image(project_icon)
                .size(12.),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .typo(Typo::Xs)
                .text_color(p.c("muted-foreground"))
                .child(project_label.to_string()),
        );
    let hover_bg = p.c("interactive-hover");
    let overlay = working.then(|| {
        // The fade has to match what is under it: the sidebar, or the selection over it.
        let under = if selected {
            p.c("sidebar").blend(p.c("interactive-selection"))
        } else {
            p.c("sidebar")
        };
        // `SessionActivityDuration`: the running turn's time, once its start is known.
        let duration = row
            .turn_started_ms
            .map(|start| pc_sync::format_session_activity_duration((now - start).max(0.)));
        working_overlay(row, duration, under, fade.t, p)
    });
    let mut card = div()
        .id(card_id)
        .group(group)
        .relative()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px_3()
        .py(px(10.))
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .when_some(renaming, |d, r| {
            d.child(crate::session_menu::rename_form(r, cx))
        })
        .when(renaming.is_none(), |d| d.child(title_row).child(meta))
        .children(overlay.into_iter().flatten())
        .on_click(cx.listener(move |this, _, _, cx| this.select_session(id.clone(), cx)))
        .on_mouse_down(gpui_kit::MouseButton::Right, {
            let id = row.id.clone();
            cx.listener(move |this, e: &gpui_kit::MouseDownEvent, _, cx| {
                this.open_row_menu(id.clone(), e.position, cx)
            })
        });
    card = if selected {
        card.bg(p.c("interactive-selection"))
    } else {
        card.bg(fade.mix(gpui_kit::transparent_black(), hover_bg))
    };
    fade.listen(card)
}

/// The glow's `pulse-opacity` (0.4 → 1 → 0.4 over 2.4 s, each half `ease-in-out`), on one
/// clock for every row. It needs no frames of its own: the working mark beside it asks for them.
fn aura_opacity() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let ms = START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32()
        * 1000.;
    let t = (ms % 2400.) / 2400.;
    let ease = pc_ui::motion::CubicBezier::new(0.42, 0., 0.58, 1.);
    let (from, to, x) = if t < 0.5 {
        (0.4, 1., t * 2.)
    } else {
        (1., 0.4, (t - 0.5) * 2.)
    };
    from + (to - from) * ease.ease(x)
}

/// A working row's trailing edge (`oc-session-row-working-fade` and `data-session-working`):
/// the row's content fades out under a breathing primary glow, the working mark where the age
/// goes (the needs-input dot instead while it waits on the user), and the turn time under it.
/// React fades the content with a mask; GPUI has none, so the fade is painted in `under`, the
/// row's resolved background. Hovering clears both for the Archive button.
fn working_overlay(
    row: &SessionRow,
    duration: Option<String>,
    under: gpui_kit::Hsla,
    hover: f32,
    p: &Palette,
) -> [gpui_kit::AnyElement; 2] {
    // `--oc-working-clear`: 1.75rem, 3.5rem with the turn time; then a 1.5rem ramp.
    let clear = if duration.is_some() { 56. } else { 28. };
    let ramp = 24.;
    let fade = div()
        .absolute()
        .top_0()
        .bottom_0()
        // The mask is on the content box, inside the row's `px-3`.
        .right(px(12.))
        .w(px(clear + ramp))
        .bg(gpui_kit::linear_gradient(
            90.,
            gpui_kit::linear_color_stop(under.opacity(0.), 0.),
            gpui_kit::linear_color_stop(under, ramp / (clear + ramp)),
        ))
        .opacity(1. - hover)
        .into_any_element();
    let primary = p.c("primary");
    let waiting = row.needs_input.is_some();
    let indicator = div()
        .flex()
        .h(px(20.))
        .items_center()
        .map(|d| match &row.needs_input {
            Some(pending) => d.child(
                div()
                    .flex()
                    .size(px(12.))
                    .items_center()
                    .justify_center()
                    .child(
                        crate::dialog_dock::needs_input_dot(p)
                            .id(SharedString::from(format!("working-input-{}", row.id)))
                            .title(needs_input_label(pending)),
                    ),
            ),
            None => d.child(pc_ui::WorkingMark::new(primary).small()),
        });
    let overlay = div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .flex()
        .items_center()
        .pr_3()
        .rounded_tr(px(ROW_RADIUS))
        .rounded_br(px(ROW_RADIUS))
        .opacity(1. - hover)
        // A session waiting on the user is not working: no glow.
        .when(!waiting, |d| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(96.))
                    .rounded_tr(px(ROW_RADIUS))
                    .rounded_br(px(ROW_RADIUS))
                    .bg(gpui_kit::linear_gradient(
                        90.,
                        gpui_kit::linear_color_stop(primary.opacity(0.), 0.),
                        gpui_kit::linear_color_stop(primary.opacity(0.15), 1.),
                    ))
                    .opacity(aura_opacity()),
            )
        })
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.))
                .child(indicator)
                .when_some(duration, |d, text| {
                    d.child(
                        div()
                            .typo(Typo::Micro)
                            .line_height(px(16.))
                            .text_color(primary)
                            .child(text),
                    )
                }),
        )
        .into_any_element();
    [fade, overlay]
}

/// Settings, Shortcuts, About.
fn footer() -> impl IntoElement {
    // `side="top" sideOffset={4}`.
    let top = Placement::new(Side::Top, 4.);
    div()
        .h(px(48.))
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px_3()
        .py_2()
        .child(IconButton::new("settings", "settings-3").tooltip("Settings", top))
        .child(IconButton::new("shortcuts", "command").tooltip("Shortcuts", top))
        .child(IconButton::new("about", "information").tooltip("About PiChamber", top))
}

use gpui_kit::prelude::FluentBuilder as _;

/// `formatShortcutForDisplay(getEffectiveShortcutCombo(action))` with no user overrides yet.
pub fn shortcut_label(action: &str) -> String {
    use pc_settings::shortcuts::{Platform, effective_combo, format_for_display};
    format_for_display(
        &effective_combo(action, &Default::default()),
        Platform::current(),
    )
}

/// `formatNeedsInputLabel`.
fn needs_input_label(pending: &pc_protocol::model::PendingInputSummary) -> String {
    let base = match pending.kind {
        pc_protocol::enums::PendingInputKind::Approval => "Needs approval",
        _ => "Needs input",
    };
    if pending.count > 1 {
        format!("{base} ({} requests)", pending.count)
    } else {
        base.to_string()
    }
}
