//! The new-session draft's chrome around the composer: the target row above it
//! (`DraftTargetSelectors`: folder, branch, New worktree, pending changes) and the starter
//! chips below it (`DraftPresetChips`).

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use pc_ui::{Icon, ProjectIcon, Typo, TypoExt, Ui};

use crate::shell::Shell;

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
pub fn target_row(target: Target, cx: &Context<Shell>) -> AnyElement {
    let p = Ui::get(cx).palette.clone();
    let muted = p.c("muted-foreground");
    let folder = match &target.project {
        Some((label, icon)) => div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .child(
                div().flex_none().child(
                    ProjectIcon::new(label.clone())
                        .image(icon.clone())
                        .size(14.),
                ),
            )
            .child(div().truncate().child(truncate(label, FOLDER_LABEL_MAX))),
        None => div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_none()
                    .child(Icon::new("home").size(14.).color(muted)),
            )
            .child(
                div()
                    .truncate()
                    .child(truncate(HOME_LABEL, FOLDER_LABEL_MAX)),
            ),
    };
    let left = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(select_trigger("draft-folder", folder, false, cx))
        .when_some(target.branch, |d, branch| {
            d.child(select_trigger(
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
                    .child(div().min_w_0().truncate().child(branch)),
                true,
                cx,
            ))
            .child(
                div().flex_none().child(
                    pc_ui::Button::new("draft-worktree", "New worktree")
                        .icon("git-branch")
                        .icon_size(14.)
                        .variant(pc_ui::ButtonVariant::Chip)
                        .size(pc_ui::ButtonSize::Xs),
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
