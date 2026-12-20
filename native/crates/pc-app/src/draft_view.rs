//! The new-session draft's chrome around the composer: the target row above it
//! (`DraftTargetSelectors`: folder, branch, New worktree, pending changes) and the starter
//! chips below it (`DraftPresetChips`).

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use pc_ui::{Icon, ProjectIcon, Typo, TypoExt, Ui};
use std::cell::Cell;
use std::rc::Rc;

use crate::shell::Shell;

/// The draft row's open menu and where its trigger is.
#[derive(Default)]
pub struct DraftUi {
    pub folder_open: bool,
    pub folder_anchor: Rc<Cell<gpui_kit::Bounds<gpui_kit::Pixels>>>,
    pub branch_open: bool,
    pub branch_anchor: Rc<Cell<gpui_kit::Bounds<gpui_kit::Pixels>>>,
    /// The open select's highlighted item (`data-highlighted`): the pointer's, or the one the
    /// arrow keys moved to. Opening starts it on the selected item.
    pub highlight: Option<usize>,
    /// The branch checkout dialog (`DraftBranchCheckoutDialog`'s state).
    pub checkout: Option<crate::draft_branch::Pending>,
}

/// One folder the draft can target (`DraftTargetProject`): a project, or the server's home.
pub struct FolderOption {
    pub directory: String,
    /// `None`: "Don't work in a folder".
    pub project: Option<(String, Option<pc_ui::IconImage>)>,
    /// A linked worktree under its project (`kind: 'worktree'`): the branch icon, indented.
    pub worktree: bool,
    pub selected: bool,
}

/// `FOLDER_LABEL_MAX_LENGTH`.
const FOLDER_LABEL_MAX: usize = 20;

/// `GLOBAL_PROJECT_LABEL`.
pub const HOME_LABEL: &str = "Don't work in a folder";

/// What the target row shows.
pub struct Target {
    /// The folder's project (label and icon); `None` for "Don't work in a folder".
    pub project: Option<(String, Option<pc_ui::IconImage>)>,
    /// The folder's branch when it is a repository (`Detached HEAD` while detached).
    pub branch: Option<String>,
    /// New worktree is on: the branch reads "from …" and the chip is pressed.
    pub worktree: bool,
    /// The draft is in a linked worktree: the folder shows the branch icon.
    pub folder_is_worktree: bool,
    /// The pending-changes summary (`endAccessory`).
    pub changes: Option<AnyElement>,
}

/// `truncateWithEllipsis`.
fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let head: String = value.chars().take(max - 1).collect();
    format!("{head}…")
}

/// `draftSelectTriggerClassName`: `h-7 px-1.5 gap-1`, muted text that turns foreground on
/// hover, the chevron at 70%.
fn select_trigger(
    id: &'static str,
    content: gpui_kit::Div,
    shrink: bool,
    cx: &Context<Shell>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let p = &Ui::get(cx).palette;
    let muted = p.c("muted-foreground");
    let hover = p.c("foreground");
    div()
        .id(id)
        .h(px(28.))
        .flex()
        .items_center()
        .gap_1()
        .px(px(6.))
        .rounded(px(7.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .min_w_0()
        .when(!shrink, |d| d.flex_none())
        .cursor_pointer()
        .typo(Typo::Meta)
        .text_color(muted)
        .group(id)
        .hover(move |s| s.text_color(hover))
        .child(content)
        .child(
            div().flex_none().opacity(0.7).child(
                Icon::new("arrow-down-s")
                    .size(14.)
                    .color(muted)
                    .group_hover_color(id, hover),
            ),
        )
}

/// The row above the draft's composer (`mb-3 pl-2 pr-1`).
pub fn target_row(target: Target, ui: &DraftUi, cx: &Context<Shell>) -> AnyElement {
    let p = Ui::get(cx).palette.clone();
    let muted = p.c("muted-foreground");
    let folder = folder_label(
        target.project.as_ref(),
        target.folder_is_worktree,
        Some(FOLDER_LABEL_MAX),
        muted,
    );
    let left = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(
            select_trigger("draft-folder", folder, false, cx)
                .relative()
                .child(crate::model_controls::anchor_probe(&ui.folder_anchor))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_draft_folders(cx))),
        )
        .when_some(target.branch, |d, branch| {
            d.child(
                select_trigger(
                    "draft-branch",
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_none()
                                .opacity(0.7)
                                .child(Icon::new("git-branch").size(14.).color(muted)),
                        )
                        .when(target.worktree, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_color(p.c("subtle-foreground"))
                                    .child("from"),
                            )
                        })
                        .child(div().min_w_0().truncate().child(branch)),
                    true,
                    cx,
                )
                .relative()
                .child(crate::model_controls::anchor_probe(&ui.branch_anchor))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_draft_branches(cx))),
            )
            .child(
                div().flex_none().child(
                    pc_ui::Button::new("draft-worktree", "New worktree")
                        .icon("git-branch")
                        .icon_size(14.)
                        .variant(pc_ui::ButtonVariant::Chip)
                        .size(pc_ui::ButtonSize::Xs)
                        .pressed(target.worktree)
                        .trailing_icon(target.worktree.then_some("check"))
                        .tip(
                            pc_ui::tooltip::TipContent::text(
                                "Starts from the selected branch's latest commit. Uncommitted changes are not copied.",
                            )
                            .max_width(288.),
                            pc_ui::tooltip::Placement::new(pc_ui::tooltip::Side::Top, 6.)
                                .delayed(300),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_draft_worktree(cx))),
                ),
            )
        });
    div()
        .mb_3()
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .pl_2()
        .pr(px(4.))
        .child(left)
        .when_some(target.changes, |d, changes| {
            d.child(div().min_w_0().flex_none().child(changes))
        })
        .into_any_element()
}

/// `ProjectLabel`: the project's icon (home for "Don't work in a folder") and its label in
/// muted text, cut at `max` characters on the trigger.
fn folder_label(
    project: Option<&(String, Option<pc_ui::IconImage>)>,
    worktree: bool,
    max: Option<usize>,
    muted: gpui_kit::Hsla,
) -> gpui_kit::Div {
    let in_menu = max.is_none();
    let (icon, label) = match project {
        Some((label, _)) if worktree => (
            Icon::new("git-branch")
                .size(14.)
                .color(muted)
                .into_any_element(),
            label.as_str(),
        ),
        Some((label, icon)) => (
            ProjectIcon::new(label.clone())
                .image(icon.clone())
                .size(14.)
                .when(in_menu, |i| i.letter_color(muted))
                .into_any_element(),
            label.as_str(),
        ),
        None => (
            Icon::new("home").size(14.).color(muted).into_any_element(),
            HOME_LABEL,
        ),
    };
    let label = match max {
        Some(max) => truncate(label, max),
        None => label.to_string(),
    };
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .text_color(muted)
        .child(div().flex_none().child(icon))
        .child(div().truncate().child(label))
}

/// A `SelectItem`: `py-1.5 pl-2 pr-8 rounded-lg`, hover-tinted, the selected one filled with
/// the selection colour and checked at `right-2`.
fn select_item(
    id: (&'static str, usize),
    selected: bool,
    highlighted: bool,
    content: gpui_kit::Div,
    on_click: impl Fn(&mut Shell, &mut Context<Shell>) + 'static,
    cx: &Context<Shell>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let index = id.1;
    let p = &Ui::get(cx).palette;
    let hover = p.c("interactive-hover");
    let muted = p.c("muted-foreground");
    div()
        .id(id)
        .relative()
        .flex()
        .w_full()
        .items_center()
        .gap_2()
        .py(px(6.))
        .pl_2()
        .pr(px(32.))
        .rounded(px(9.))
        .cursor_pointer()
        .typo(Typo::UiLabel)
        .when(selected, |d| d.bg(p.c("interactive-selection")))
        .when(!selected && highlighted, |d| d.bg(hover))
        // base-ui moves the highlight with the pointer; one item is highlighted at a time.
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered && this.draft_ui.highlight != Some(index) {
                this.draft_ui.highlight = Some(index);
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .child(content)
        .when(selected, |d| {
            // `absolute right-2 size-3.5`, the 16 px check centred in it.
            d.child(
                div()
                    .absolute()
                    .right(px(7.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(Icon::new("check").size(16.).color(muted)),
            )
        })
}

/// A select's popup (`SelectContent`, `w-max`, `p-1`) centred 4 px below its trigger like
/// base-ui's popper, over a scrim that closes it.
fn select_popup(
    anchor: &Rc<Cell<gpui_kit::Bounds<gpui_kit::Pixels>>>,
    min_width: f32,
    content: impl IntoIterator<Item = AnyElement>,
    cx: &Context<Shell>,
) -> AnyElement {
    use gpui_kit::{MouseButton, anchored, deferred, point};
    let p = Ui::get(cx).palette.clone();
    let surface = pc_ui::popover::surface(&p, None)
        .min_w(px(min_width))
        .p_1()
        .flex()
        .flex_col()
        .occlude()
        .text_color(p.c("foreground"))
        .children(content);
    let scrim = deferred(
        div()
            .id("draft-select-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_draft_menus(cx)),
            ),
    )
    .with_priority(1);
    // `data-[side=bottom]:translate-y-1` below the trigger's border box (the probe covers its
    // padding box), at whole pixels as base-ui places it.
    let b = anchor.get();
    let popover = deferred(
        anchored()
            .position(point(
                b.center().x.round(),
                (b.bottom() + px(1. + 4.)).round(),
            ))
            .anchor(gpui_kit::Anchor::TopCenter)
            .snap_to_window_with_margin(px(8.))
            .child(surface),
    )
    .with_priority(2);
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(scrim)
        .child(popover)
        .into_any_element()
}

/// The folder select's popup (`w-max min-w-48`): one item per folder, the current one selected.
pub fn folder_menu(options: Vec<FolderOption>, ui: &DraftUi, cx: &Context<Shell>) -> AnyElement {
    let muted = Ui::get(cx).palette.c("muted-foreground");
    let rows = options.into_iter().enumerate().map(|(i, o)| {
        let directory = o.directory.clone();
        // The item text box is 22 px (`ItemText` around the 20 px label).
        let label = folder_label(o.project.as_ref(), o.worktree, None, muted).h(px(22.));
        select_item(
            ("draft-folder-option", i),
            o.selected,
            ui.highlight == Some(i),
            label,
            move |this, cx| this.choose_draft_folder(directory.clone(), cx),
            cx,
        )
        // `max-w-[24rem] truncate`, worktrees `pl-7`.
        .max_w(px(384.))
        .when(o.worktree, |d| d.pl(px(28.)))
        .into_any_element()
    });
    select_popup(&ui.folder_anchor, 192., rows, cx)
}

/// The branch select's popup (`w-max min-w-56`): "Local branches" (or the loading line) over
/// the folder's local branches.
pub fn branch_menu(
    options: Vec<String>,
    selected: Option<&str>,
    loading: bool,
    ui: &DraftUi,
    cx: &Context<Shell>,
) -> AnyElement {
    let muted = Ui::get(cx).palette.c("muted-foreground");
    // `SelectLabel`: `px-2 py-1.5 typography-meta text-muted-foreground`.
    let header = div()
        .px_2()
        .py(px(6.))
        .typo(Typo::Meta)
        .text_color(muted)
        .child(if loading {
            "Loading branches..."
        } else {
            "Local branches"
        })
        .into_any_element();
    let rows = options.into_iter().enumerate().map(|(i, branch)| {
        let is_selected = selected == Some(branch.as_str());
        let label = div().whitespace_nowrap().child(branch.clone());
        select_item(
            ("draft-branch-option", i),
            is_selected,
            ui.highlight == Some(i),
            label,
            move |this, cx| this.choose_draft_branch(branch.clone(), cx),
            cx,
        )
        .into_any_element()
    });
    select_popup(
        &ui.branch_anchor,
        224.,
        std::iter::once(header).chain(rows),
        cx,
    )
}

/// `DraftBranchCheckoutDialog` (`DialogContent` without its close button, `max-w-md gap-5`):
/// what the checkout changes, the other active sessions, uncommitted files, the error, and
/// Cancel/Close with the confirm action.
pub fn checkout_dialog(pending: &crate::draft_branch::Pending, cx: &Context<Shell>) -> AnyElement {
    use pc_ui::{Button, ButtonSize, ButtonVariant};
    let p = Ui::get(cx).palette.clone();
    let checking = pending.is_checking();
    let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
    let header = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(14.))
                .line_height(px(14.))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(pending.title()),
        )
        .child(
            div()
                .typo(Typo::UiLabel)
                .text_color(p.c("muted-foreground"))
                .child(pending.description()),
        );
    let sessions = pending.active_sessions_heading().map(|heading| {
        div()
            .rounded(px(9.))
            .border_1()
            .border_color(p.c("status-warning-border"))
            .bg(p.c("status-warning-background"))
            .p_3()
            .child(
                div()
                    .typo(Typo::UiLabel)
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .child(heading),
            )
            .child(
                div()
                    .mt_1()
                    .typo(Typo::Meta)
                    .text_color(p.c("muted-foreground"))
                    .child(pending.interrupt_line()),
            )
            .child(
                // `max-h-32 list-disc space-y-1 pl-5`.
                div()
                    .id("checkout-sessions")
                    .mt_2()
                    .max_h(px(128.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .typo(Typo::Meta)
                    .children(pending.active_sessions.iter().map(|s| {
                        div()
                            .flex()
                            .child(
                                div()
                                    .w(px(20.))
                                    .flex_none()
                                    .flex()
                                    .justify_center()
                                    .child("•"),
                            )
                            .child(div().min_w_0().child(s.label().to_string()))
                    })),
            )
            .when_some(pending.sessions_changed_line(), |d, line| {
                d.child(
                    div()
                        .mt_2()
                        .typo(Typo::Meta)
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(p.c("status-warning"))
                        .child(line),
                )
            })
    });
    let files = pending.changed_files_line().map(|line| {
        div()
            .typo(Typo::UiLabel)
            .text_color(p.c("muted-foreground"))
            .child(line)
    });
    let error = pending.error.clone().map(|e| {
        div()
            .typo(Typo::UiLabel)
            .text_color(p.c("status-error"))
            .child(e)
    });
    let footer = div()
        .flex()
        .justify_end()
        .gap_2()
        .child(
            Button::new("checkout-cancel", pending.cancel_label())
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Default)
                .disabled(checking)
                .on_click(cx.listener(|this, _, _, cx| this.cancel_branch_checkout(cx))),
        )
        .when_some(pending.confirm_label(), |d, label| {
            d.child(
                Button::new("checkout-confirm", label)
                    .size(ButtonSize::Default)
                    .disabled(checking)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_branch_checkout(cx))),
            )
        });
    let card = div()
        .id("checkout-dialog")
        .w_full()
        .max_w(px(448.))
        .flex()
        .flex_col()
        .gap_5()
        .p_6()
        .rounded(px(12.))
        .border_1()
        .border_color(p.c("border"))
        .bg(p.c("background"))
        .text_color(p.c("foreground"))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .child(header)
        .children(sessions)
        .children(files)
        .children(error)
        .child(footer);
    div()
        .id("checkout-backdrop")
        .absolute()
        .inset_0()
        .bg(backdrop)
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .occlude()
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !checking {
                    this.cancel_branch_checkout(cx);
                }
            }),
        )
        .child(card)
        .into_any_element()
}

/// `DraftPresetChips` (`mt-3 flex-wrap justify-center gap-2`): quiet until hovered; a click
/// puts the starter's text in front of the draft.
pub fn starters(cx: &Context<Shell>) -> AnyElement {
    let p = Ui::get(cx).palette.clone();
    let muted = p.c("muted-foreground");
    let fg = p.c("foreground");
    let hover_bg = p.c("interactive-hover");
    div()
        .mt_3()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_2()
        .children(crate::draft::STARTERS.iter().enumerate().map(|(i, s)| {
            let group: gpui_kit::SharedString = format!("starter-{i}").into();
            div()
                .id(("starter", i))
                .group(group.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .px_3()
                .py(px(6.))
                .rounded_full()
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .cursor_pointer()
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(muted)
                .hover(move |st| st.bg(hover_bg).text_color(fg))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.insert_starter(i, window, cx)),
                )
                .child(
                    div()
                        .flex_none()
                        .opacity(0.7)
                        .group_hover(group.clone(), |st| st.opacity(1.))
                        .child(
                            Icon::new(s.icon)
                                .size(14.)
                                .color(muted)
                                .group_hover_color(group, fg),
                        ),
                )
                .child(div().whitespace_nowrap().child(s.label))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_labels_cut_at_twenty_characters() {
        assert_eq!(truncate("demo-repo", 20), "demo-repo");
        assert_eq!(truncate(HOME_LABEL, 20), "Don't work in a fol…");
    }
}
