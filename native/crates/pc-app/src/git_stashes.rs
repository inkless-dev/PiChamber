//! The repository views' Stashes dialog (`StashesDialog`): stash the working changes under
//! an optional name, then search, apply, pop or drop saved stashes. Opened from the Git
//! header's menu. Drop asks on the row itself (React uses `window.confirm`).

use std::collections::BTreeMap;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnimationExt as _, AnyElement, AppContext as _, Context, Entity, Focusable as _,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use pc_git::GitHistoryApi as _;
use pc_git::model::GitStashEntry;
use pc_ui::text_button::{Button, Size, Variant};
use pc_ui::{Icon, IconButton, Placement, Side, Typo, TypoExt as _, Ui};

use crate::shell::Shell;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StashKind {
    Apply,
    Pop,
    Drop,
}

pub struct StashesDialog {
    folder: String,
    stashes: Vec<GitStashEntry>,
    loading: bool,
    counts: BTreeMap<String, u64>,
    message: Entity<InputState>,
    query: Entity<InputState>,
    /// `create`, or the action and ref running.
    creating: bool,
    running: Option<(StashKind, String)>,
    /// The stash whose Drop awaits confirmation.
    confirm_drop: Option<String>,
    scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
}

impl StashesDialog {
    fn busy(&self) -> bool {
        self.creating || self.running.is_some()
    }
}

impl Shell {
    pub(crate) fn open_stashes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.git_panel.folder.clone() else {
            return;
        };
        self.close_git_menu(cx);
        let message = cx.new(|cx| InputState::new(window, cx).placeholder("Stash name"));
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search stashes"));
        cx.subscribe_in(&message, window, |this, _, e: &InputEvent, _, cx| match e {
            InputEvent::PressEnter { .. } => this.create_stash(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        cx.subscribe_in(&query, window, |_, _, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                cx.notify()
            }
        })
        .detach();
        message.read(cx).focus_handle(cx).focus(window, cx);
        self.stashes = Some(StashesDialog {
            folder,
            stashes: Vec::new(),
            loading: true,
            counts: BTreeMap::new(),
            message,
            query,
            creating: false,
            running: None,
            confirm_drop: None,
            scroll: Default::default(),
        });
        self.load_stashes(cx);
    }

    pub(crate) fn close_stashes(&mut self, cx: &mut Context<Self>) {
        if self.stashes.take().is_some() {
            cx.notify();
        }
    }

    /// The list, then its file counts.
    fn load_stashes(&mut self, cx: &mut Context<Self>) {
        let (Some(live), Some(s)) = (self.live.as_ref(), self.stashes.as_mut()) else {
            return;
        };
        s.loading = true;
        let http = live.http().clone();
        let folder = s.folder.clone();
        let task = cx.background_spawn(async move {
            let list = http
                .git_stashes(&folder)
                .map(|l| l.stashes)
                .map_err(|e| pc_git::ops::error_text(&e, "Failed to load stashes"))?;
            let refs: Vec<String> = list.iter().map(|s| s.stash_ref.clone()).collect();
            let counts = if refs.is_empty() {
                BTreeMap::new()
            } else {
                let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
                http.git_stash_file_counts(&folder, &refs)
                    .map(|c| c.counts)
                    .unwrap_or_default()
            };
            Ok::<_, String>((list, counts))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(s) = this.stashes.as_mut() else {
                    return;
                };
                s.loading = false;
                match result {
                    Ok((list, counts)) => {
                        s.stashes = list;
                        s.counts = counts;
                    }
                    Err(e) => this.toast(crate::toast::ToastKind::Error, &e, None, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// After a stash change: the list, and the Git status it touched (`onChanged`).
    fn stashes_changed(&mut self, cx: &mut Context<Self>) {
        if let (Some(live), Some(s)) = (self.live.as_mut(), self.stashes.as_ref()) {
            live.ensure_git_status(&s.folder, true);
        }
        self.load_stashes(cx);
    }

    /// `handleCreate`.
    fn create_stash(&mut self, cx: &mut Context<Self>) {
        if self.git_panel.model.entries().is_empty() {
            return;
        }
        let (Some(live), Some(s)) = (self.live.as_ref(), self.stashes.as_mut()) else {
            return;
        };
        if s.busy() {
            return;
        }
        s.creating = true;
        let message = s.message.read(cx).value().trim().to_owned();
        let http = live.http().clone();
        let folder = s.folder.clone();
        let task = cx.background_spawn(async move {
            http.git_stash_push(&folder, (!message.is_empty()).then_some(message.as_str()))
                .map(|r| r.created)
                .map_err(|e| pc_git::ops::error_text(&e, "Failed to stash changes"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                use crate::toast::ToastKind;
                match result {
                    Ok(true) => {
                        this.toast(ToastKind::Success, "Changes stashed", None, cx);
                        if let Some(s) = this.stashes.as_ref() {
                            s.message.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                    }
                    Ok(false) => this.toast(ToastKind::Info, "No local changes to stash", None, cx),
                    Err(e) => this.toast(ToastKind::Error, &e, None, cx),
                }
                if let Some(s) = this.stashes.as_mut() {
                    s.creating = false;
                }
                this.stashes_changed(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// `runStashAction` (Drop only after its confirmation).
    fn run_stash(&mut self, kind: StashKind, stash_ref: String, cx: &mut Context<Self>) {
        let (Some(live), Some(s)) = (self.live.as_ref(), self.stashes.as_mut()) else {
            return;
        };
        if s.busy() {
            return;
        }
        s.confirm_drop = None;
        s.running = Some((kind, stash_ref.clone()));
        let http = live.http().clone();
        let folder = s.folder.clone();
        let task = cx.background_spawn(async move {
            let (result, done, failed) = match kind {
                StashKind::Apply => (
                    http.git_stash_apply(&folder, &stash_ref),
                    "Stash applied",
                    "Failed to apply stash",
                ),
                StashKind::Pop => (
                    http.git_stash_pop(&folder, &stash_ref),
                    "Stash popped",
                    "Failed to pop stash",
                ),
                StashKind::Drop => (
                    http.git_stash_drop(&folder, &stash_ref),
                    "Stash dropped",
                    "Failed to drop stash",
                ),
            };
            result
                .map(|_| done)
                .map_err(|e| pc_git::ops::error_text(&e, failed))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                use crate::toast::ToastKind;
                match result {
                    Ok(text) => this.toast(ToastKind::Success, text, None, cx),
                    Err(e) => this.toast(ToastKind::Error, &e, None, cx),
                }
                if let Some(s) = this.stashes.as_mut() {
                    s.running = None;
                }
                this.stashes_changed(cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn render_stashes(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let s = self.stashes.as_ref()?;
        let p = Ui::get(cx).palette.clone();
        let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
        let max_h = f32::from(window.viewport_size().height) * 0.7;
        let busy = s.busy();
        let file_count = self.git_panel.model.entries().len();
        let has_changes = file_count > 0;
        let muted = p.c("muted-foreground");

        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .typo(Typo::Markdown)
                    .line_height(px(20.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(
                        Icon::new("archive-stack")
                            .size(20.)
                            .color(p.c("foreground")),
                    )
                    .child("Stashes"),
            )
            .child(
                div()
                    .typo(Typo::UiLabel)
                    .text_color(muted)
                    .child("Save, restore, and clean up Git stashes for this repository."),
            );

        let field = |input: &Entity<InputState>, icon: Option<&'static str>| {
            div()
                .flex_1()
                .h(px(36.))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .rounded(px(8.))
                .border_1()
                .border_color(p.c("input"))
                .bg(p.c("background"))
                .children(icon.map(|i| Icon::new(i).size(16.).color(muted)))
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(input)
                            .appearance(false)
                            .bordered(false)
                            .px_0()
                            .disabled(icon.is_none() && (busy || !has_changes)),
                    ),
                )
        };
        let create = div()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(p.c("border/60"))
            .bg(p.try_c("surface-elevated").unwrap_or(p.c("background")))
            .child(
                div().flex().gap_2().child(field(&s.message, None)).child(
                    Button::new(
                        "stash-create",
                        SharedString::from(if s.creating {
                            "Stashing...".to_owned()
                        } else {
                            format!("Stash {file_count} files")
                        }),
                    )
                    .size(Size::Sm)
                    .height(36.)
                    .icon("inbox-archive")
                    .disabled(!has_changes || busy)
                    .on_click(cx.listener(|this, _, _, cx| this.create_stash(cx))),
                ),
            )
            .child(
                div()
                    .mt_2()
                    .typo(Typo::Meta)
                    .text_color(muted)
                    .child("Untracked files are included automatically."),
            );

        let query = s.query.read(cx).value().trim().to_lowercase();
        let filtered: Vec<(usize, &GitStashEntry)> = s
            .stashes
            .iter()
            .enumerate()
            .filter(|(_, st)| {
                query.is_empty()
                    || format!("{} {} {}", st.stash_ref, st.message, st.relative_time)
                        .to_lowercase()
                        .contains(&query)
            })
            .collect();
        let empty = |text: &'static str| {
            div()
                .py_8()
                .flex()
                .justify_center()
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let mut list = div().flex().flex_col();
        if s.loading && s.stashes.is_empty() {
            list = list.child(empty("Loading..."));
        } else if filtered.is_empty() {
            list = list.child(empty(if query.is_empty() {
                "No stashes yet."
            } else {
                "No matching stashes."
            }));
        }
        for (pos, (_, st)) in filtered.iter().enumerate() {
            list = list.child(self.stash_row(s, st, pos, query.is_empty(), cx));
        }
        let (handle, smooth) = s.scroll.clone();
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(pc_ui::smooth_scroll::layer(
                pc_ui::smooth_scroll::WheelTarget::Handle(handle.clone(), smooth),
            ))
            .child(
                div()
                    .id("stashes-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .child(list),
            );

        let card = div()
            .id("stashes-dialog")
            .relative()
            .w_full()
            .max_w(px(672.))
            .max_h(px(max_h))
            .flex()
            .flex_col()
            .gap_2()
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
            .child(div().mt_2().child(create))
            .child(div().mt_2().flex().child(field(&s.query, Some("search"))))
            .child(body)
            .child(
                div().absolute().top(px(8.)).right(px(8.)).child(
                    IconButton::new("stashes-close", "close")
                        .size(28.)
                        .on_click(cx.listener(|this, _, _, cx| this.close_stashes(cx))),
                ),
            );
        Some(
            div()
                .id("stashes-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(backdrop)
                .occlude()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_stashes(cx)),
                )
                .child(card)
                .with_animation(
                    "stashes-dialog-enter",
                    gpui_kit::Animation::new(pc_ui::popover::ENTER)
                        .with_easing(|t| pc_ui::motion::curve::TW_EASE_OUT.ease(t)),
                    |d, t| d.opacity(t),
                )
                .into_any_element(),
        )
    }

    /// A stash: its name, `Latest` or `#N` · age · file count, and Apply, Pop and Drop
    /// (shown on hover, as on wide screens in React).
    fn stash_row(
        &self,
        s: &StashesDialog,
        st: &GitStashEntry,
        pos: usize,
        unfiltered: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = Ui::get(cx).palette.clone();
        let muted = p.c("muted-foreground");
        let r = st.stash_ref.clone();
        let group = SharedString::from(format!("stash-{r}"));
        let label = if pos == 0 && unfiltered {
            "Latest".to_owned()
        } else {
            format!("#{}", pos + 1)
        };
        let files = match s.counts.get(&r) {
            Some(n) => format!("{n} files"),
            None => "counting files...".into(),
        };
        let name = if st.message.is_empty() {
            "Untitled stash".to_owned()
        } else {
            st.message.clone()
        };
        let busy = s.busy();
        let confirming = s.confirm_drop.as_deref() == Some(r.as_str());
        let action = |kind: StashKind, icon: &'static str, tip: &'static str| {
            let r = r.clone();
            let running = s.running.as_ref() == Some(&(kind, r.clone()));
            let destructive = kind == StashKind::Drop;
            let mut b = IconButton::new(
                SharedString::from(format!("stash-{tip}-{r}")),
                if running { "loader-4" } else { icon },
            )
            .size(24.)
            .icon_size(16.)
            .tone(pc_ui::button::Tone::Quiet)
            .tooltip(tip, Placement::new(Side::Top, 6.));
            if destructive && !running {
                b = b.content(Icon::new(icon).size(16.).color(p.c("status-error")));
            }
            b.on_click(cx.listener(move |this, _, _, cx| {
                if kind == StashKind::Drop {
                    if let Some(s) = this.stashes.as_mut() {
                        s.confirm_drop = Some(r.clone());
                    }
                    cx.notify();
                } else {
                    this.run_stash(kind, r.clone(), cx);
                }
            }))
        };
        let actions: AnyElement = if confirming {
            let r2 = r.clone();
            let destructive = p.c("destructive");
            div()
                .flex()
                .items_center()
                .gap_1()
                .mr_2()
                .child(
                    div()
                        .typo(Typo::Meta)
                        .text_color(muted)
                        .mr_1()
                        .child(format!("Drop {r}?")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("stash-drop-yes-{r}")))
                        .flex()
                        .items_center()
                        .h(px(24.))
                        .px_2()
                        .rounded(px(7.))
                        .typo(Typo::Meta)
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .bg(destructive)
                        .text_color(gpui_kit::white())
                        .cursor_pointer()
                        .hover(move |s| s.bg(destructive.opacity(0.9)))
                        .when(busy, |d| d.opacity(0.5))
                        .child("Drop")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_stash(StashKind::Drop, r2.clone(), cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("stash-drop-no-{r}")), "Cancel")
                        .variant(Variant::Ghost)
                        .size(Size::Xs)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.stashes.as_mut() {
                                s.confirm_drop = None;
                            }
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            let show = s.running.as_ref().is_some_and(|(_, x)| *x == r);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .mr_2()
                .when(!show, |d| {
                    d.invisible().group_hover(group.clone(), |s| s.visible())
                })
                .child(action(StashKind::Apply, "inbox-unarchive", "Apply"))
                .child(action(StashKind::Pop, "inbox-unarchive-fill", "Pop"))
                .child(action(StashKind::Drop, "delete-bin", "Drop"))
                .into_any_element()
        };
        let hover = p.c("interactive-hover").opacity(0.3);
        div()
            .id(group.clone())
            .group(group)
            .flex()
            .items_center()
            .gap_2()
            .py(px(6.))
            .rounded(px(4.))
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_2()
                    .child(div().typo(Typo::UiLabel).truncate().child(name))
                    .child(
                        div()
                            .typo(Typo::Meta)
                            .truncate()
                            .text_color(muted)
                            .child(format!("{label} · {} · {files}", st.relative_time)),
                    ),
            )
            .child(actions)
            .into_any_element()
    }
}
