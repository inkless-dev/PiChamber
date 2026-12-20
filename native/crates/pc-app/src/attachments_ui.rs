//! Composer attachments on screen (`FileAttachment.tsx`'s `AttachedFilesList` and
//! `DraftAttachmentCard`, `UploadProgressIcon`, `ComposerAttachmentControls`'s menu and
//! `ComposerDragOverlay`), and the shell side of their uploads. The list and its rules are
//! `composer_data::attachments`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::StyledImage;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use pc_ui::{Icon, Tip, Typo, TypoExt, Ui};

use crate::composer_data::attachments::{
    AttachmentData, AttachmentList, MAX_CONCURRENT_UPLOADS, NewAttachment, PendingAttachment,
    UploadState,
};
use crate::live::UploadEvent;
use crate::shell::Shell;

/// The sweep across an uploading card (`attachment-upload-sweep`, 1.6 s ease-in-out).
const SWEEP: Duration = Duration::from_millis(1600);

/// The composer's attachments and their menu.
#[derive(Default)]
pub struct Attach {
    pub list: AttachmentList,
    /// The + menu is open.
    pub menu_open: bool,
    /// Uploads on their way, by card: set to cancel.
    cancels: HashMap<u64, Arc<AtomicBool>>,
    /// When the sweep animation started.
    sweep_from: Option<std::time::Instant>,
    /// The expiry the armed timer wakes for.
    expiry_armed: Option<f64>,
    /// Image cards' previews, by card.
    previews: HashMap<u64, gpui_kit::ImageSource>,
}

/// What an image card's tooltip shows: the file itself, or the pasted bytes.
fn preview_source(a: &PendingAttachment) -> Option<gpui_kit::ImageSource> {
    if !a.mime.starts_with("image/") {
        return None;
    }
    match &a.data {
        AttachmentData::Path(path) => Some(path.clone().into()),
        AttachmentData::Bytes(bytes) => {
            let format = gpui_kit::ImageFormat::from_mime_type(&a.mime)?;
            Some(Arc::new(gpui_kit::Image::from_bytes(format, bytes.to_vec())).into())
        }
    }
}

/// `formatFileSize`.
pub fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        String::new()
    } else if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// `getFileExtension`.
fn extension(filename: &str) -> String {
    match filename.rsplit_once('.') {
        Some((_, ext)) => ext.to_lowercase(),
        None => String::new(),
    }
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

impl Shell {
    /// Add files from paths (the picker or a drop): each is read on a worker.
    pub(crate) fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .iter()
                        .map(|p| NewAttachment::from_path(p).map_err(|e| (p.clone(), e)))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                for r in read {
                    match r {
                        Ok(new) => this.attach(new, cx),
                        Err((path, e)) => {
                            log::warn!("attach {}: {e}", path.display());
                            this.toast(
                                crate::toast::ToastKind::Error,
                                "Failed to attach file",
                                None,
                                cx,
                            );
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// `addAttachedFile`: a card, uploaded as soon as a slot is free.
    pub(crate) fn attach(&mut self, new: NewAttachment, cx: &mut Context<Self>) {
        self.attachments.list.add(new);
        self.start_uploads(cx);
        cx.notify();
    }

    /// `useComposerPaste`: a URL over a selection becomes `[selection](url)`; clipboard images
    /// are attached under distinct names with `[name]` citations inserted at the caret (after
    /// any text that came with them); text over 16,000 UTF-16 units becomes `pasted-text.txt`.
    /// `true` consumes the paste; `false` lets the editor insert the text.
    pub(crate) fn on_paste(
        &mut self,
        item: &gpui_kit::ClipboardItem,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::composer_data::paste;
        if self.session_in_use() {
            return false;
        }
        let text = item.text().unwrap_or_default();
        let oversized = crate::composer_data::attachments::oversized_paste_attachment(&text);
        let (value, sel) = {
            let state = self.composer.read(cx);
            (state.value().to_string(), state.selected_range())
        };
        if !self.input_mode().is_shell() && oversized.is_none() && sel.end > sel.start {
            let url = text.trim();
            let selected = value.get(sel.clone()).unwrap_or_default();
            if paste::should_wrap_as_link(url, selected) {
                let link = format!("[{selected}]({url})");
                self.composer
                    .update(cx, |state, cx| state.replace(link, window, cx));
                self.composer_changed(window, cx);
                return true;
            }
        }
        let images: Vec<&gpui_kit::Image> = item
            .entries()
            .iter()
            .filter_map(|e| match e {
                gpui_kit::ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            let Some(file) = oversized else {
                return false;
            };
            self.attach(file, cx);
            return true;
        }
        // Clipboard images carry no name; the browser calls them `image.png`.
        let names: Vec<String> = images
            .iter()
            .map(|i| format!("image.{}", i.format.extension()))
            .collect();
        let candidates: Vec<paste::ImageCandidate<'_>> = images
            .iter()
            .zip(&names)
            .map(|(i, name)| paste::ImageCandidate {
                name,
                mime: i.format.mime_type(),
            })
            .collect();
        let existing: Vec<&str> = self
            .attachments
            .list
            .items()
            .iter()
            .map(|a| a.filename.as_str())
            .collect();
        let assigned = paste::assign_image_filenames(&candidates, &existing);
        let pasted = if oversized.is_some() {
            ""
        } else {
            text.as_str()
        };
        let insertion = paste::with_inline_boundaries(
            &paste::image_paste_insertion(pasted, &paste::citation_text(&assigned)),
            value.get(..sel.start).unwrap_or_default(),
            value.get(sel.end..).unwrap_or_default(),
        );
        self.composer
            .update(cx, |state, cx| state.replace(insertion, window, cx));
        self.composer_changed(window, cx);
        if let Some(file) = oversized {
            self.attach(file, cx);
        }
        for (image, name) in images.iter().zip(assigned) {
            self.attach(
                NewAttachment::from_bytes(&name, image.format.mime_type(), image.bytes.clone()),
                cx,
            );
        }
        true
    }

    /// Open the system file picker (`handlePickLocalFiles`).
    pub(crate) fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        self.attachments.menu_open = false;
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let paths = match picked.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(e)) => {
                    log::warn!("file picker: {e:#}");
                    return;
                }
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| this.attach_paths(paths, cx));
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn remove_attachment(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(cancel) = self.attachments.cancels.remove(&id) {
            cancel.store(true, Ordering::Relaxed);
        }
        self.attachments.list.remove(id);
        self.start_uploads(cx);
        cx.notify();
    }

    pub(crate) fn retry_attachment(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.attachments.list.retry(id) {
            self.start_uploads(cx);
        }
        cx.notify();
    }

    /// Start queued uploads while fewer than three run.
    fn start_uploads(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let active = self.attachments.cancels.len().min(MAX_CONCURRENT_UPLOADS);
        for job in self.attachments.list.start_uploads(active) {
            let cancel = Arc::new(AtomicBool::new(false));
            self.attachments.cancels.insert(job.id, Arc::clone(&cancel));
            live.upload(job, cancel);
        }
        if self.uploading() {
            self.attachments
                .sweep_from
                .get_or_insert_with(std::time::Instant::now);
            cx.notify();
        }
    }

    fn uploading(&self) -> bool {
        self.attachments.list.items().iter().any(|a| {
            matches!(
                a.state,
                UploadState::Pending | UploadState::Uploading { .. }
            )
        })
    }

    /// Apply upload progress and results that arrived.
    pub(crate) fn on_uploads(
        &mut self,
        events: Vec<(u64, u32, UploadEvent)>,
        cx: &mut Context<Self>,
    ) {
        if events.is_empty() {
            return;
        }
        for (id, generation, event) in events {
            let list = &mut self.attachments.list;
            match event {
                UploadEvent::Progress { sent, total } => {
                    list.set_progress(id, generation, sent, total);
                }
                UploadEvent::Done(result) => {
                    self.attachments.cancels.remove(&id);
                    match result {
                        Ok(uploaded) => {
                            list.finish(id, generation, &uploaded);
                        }
                        Err(e) => {
                            log::warn!("upload {id}: {e}");
                            list.fail(id, generation, &e);
                        }
                    }
                }
            }
        }
        self.start_uploads(cx);
        cx.notify();
    }

    /// Cards whose ready upload expired turn into failures (`AttachedFilesList`'s timer).
    pub(crate) fn expire_attachments(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        if !self.attachments.list.expire(now).is_empty() {
            cx.notify();
        }
        let next = self.attachments.list.next_expiry();
        if next == self.attachments.expiry_armed {
            return;
        }
        self.attachments.expiry_armed = next;
        if let Some(at) = next {
            let wait = Duration::from_millis((at - now).max(0.0) as u64 + 1);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.attachments.expiry_armed = None;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The attachments' gate on sending (`attachmentGateMessage`): `None` when they allow it.
    pub(crate) fn attachments_block_send(&self) -> bool {
        self.attachments.list.send_blocked(now_ms()).is_some()
    }

    /// The strip above the editor, if there are cards.
    pub(crate) fn attachment_strip(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let items = self.attachments.list.items();
        if items.is_empty() {
            self.attachments.sweep_from = None;
            return None;
        }
        let sweep = if self.uploading() {
            let from = *self
                .attachments
                .sweep_from
                .get_or_insert_with(std::time::Instant::now);
            window.request_animation_frame();
            let t = (from.elapsed().as_secs_f32() / SWEEP.as_secs_f32()).fract();
            // `ease-in-out`.
            Some(pc_ui::motion::CubicBezier::new(0.42, 0.0, 0.58, 1.0).ease(t))
        } else {
            self.attachments.sweep_from = None;
            None
        };
        // Fixed column count (`grid-cols-2 sm:grid-cols-3`): a lone card takes one column.
        let cols = if window.viewport_size().width >= px(640.) {
            3
        } else {
            2
        };
        let previews = &mut self.attachments.previews;
        previews.retain(|id, _| items.iter().any(|a| a.id == *id));
        for a in items {
            if !previews.contains_key(&a.id)
                && let Some(source) = preview_source(a)
            {
                previews.insert(a.id, source);
            }
        }
        let cards: Vec<AnyElement> = items
            .iter()
            .map(|a| card(a, previews.get(&a.id).cloned(), sweep, window, cx))
            .collect();
        let mut rows = Vec::new();
        let mut it = cards.into_iter().peekable();
        while it.peek().is_some() {
            let mut row = div().flex().w_full().gap_2();
            for _ in 0..cols {
                row = match it.next() {
                    Some(c) => row.child(div().flex_1().min_w_0().child(c)),
                    None => row.child(div().flex_1()),
                };
            }
            rows.push(row);
        }
        Some(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap_2()
                .px_3()
                .pt_3()
                .pb(px(6.))
                .children(rows)
                .into_any_element(),
        )
    }
}

/// `DraftAttachmentCard`.
fn card(
    a: &PendingAttachment,
    preview: Option<gpui_kit::ImageSource>,
    sweep: Option<f32>,
    window: &gpui_kit::Window,
    cx: &Context<Shell>,
) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let now = now_ms();
    let expired = matches!(a.state, UploadState::Ready { expires_at, .. } if expires_at <= now);
    let error = match &a.state {
        UploadState::Failed { error } => Some(error.clone()),
        _ if expired => Some("Upload expired.".to_string()),
        _ => None,
    };
    let uploading = matches!(
        a.state,
        UploadState::Pending | UploadState::Uploading { .. }
    );
    let progress = match a.state {
        UploadState::Uploading { progress } => progress,
        _ => None,
    };
    let ext = extension(&a.filename);
    let meta = [ext.to_uppercase(), format_size(a.size)]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
    let scale = window.scale_factor();
    let light = !p.dark;
    let icon = match progress.filter(|_| uploading) {
        // `UploadProgressIcon`: dim when empty, full at 100% (React also desaturates it; GPUI
        // images have no saturation filter).
        Some(pct) => div()
            .flex_none()
            .opacity(0.35 + 0.65 * f32::from(pct) / 100.0)
            .child(crate::file_icons::file_type_icon(
                &a.filename,
                24.,
                light,
                scale,
            ))
            .into_any_element(),
        None => crate::file_icons::file_type_icon(&a.filename, 24., light, scale),
    };
    let id = a.id;
    let group: gpui_kit::SharedString = format!("attachment-{id}").into();
    let action = |name: &'static str, key: String| {
        div()
            .id(gpui_kit::SharedString::from(key))
            .absolute()
            .top(px(4.))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(p.c("surface-elevated").opacity(0.9))
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .hover(|s| s.bg(p.c("interactive-hover")))
            .cursor_pointer()
            .child(Icon::new(name).size(14.).color(p.c("foreground")))
    };
    // `AttachmentPreviewTooltipContent`: the error; an image with its name and `EXT · size`;
    // else `name (size)`.
    let size = format_size(a.size);
    let tip_text = error.clone().unwrap_or_else(|| {
        if size.is_empty() {
            a.filename.clone()
        } else {
            format!("{} ({size})", a.filename)
        }
    });
    let image_tip = preview.filter(|_| error.is_none()).map(|source| {
        let (name, meta) = (a.filename.clone(), meta.clone());
        std::rc::Rc::new(move |_: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            image_tip(source.clone(), &name, &meta, cx)
        }) as pc_ui::TipBuilder
    });
    div()
        .id(gpui_kit::SharedString::from(format!(
            "attachment-card-{id}"
        )))
        .group(group.clone())
        .relative()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .map(|d| match &error {
            Some(_) => d
                .border_color(p.c("status-error").opacity(0.5))
                .bg(p.c("status-error-background").opacity(0.4)),
            None => d.border_color(p.c("border/60")).bg(p.c("surface-elevated")),
        })
        .child(
            div()
                .id(gpui_kit::SharedString::from(format!(
                    "attachment-body-{id}"
                )))
                .flex()
                .min_h(px(56.))
                .items_center()
                .gap(px(10.))
                .px_3()
                .py_2()
                .pr(px(if error.is_some() { 56. } else { 32. }))
                .child(icon)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .truncate()
                                .typo(Typo::UiLabel)
                                .text_color(p.c("foreground"))
                                .child(a.filename.clone()),
                        )
                        .child(
                            div()
                                .typo(Typo::Meta)
                                .text_color(p.c("muted-foreground"))
                                .child(meta),
                        ),
                )
                .map(|d| {
                    let at = pc_ui::Placement::new(pc_ui::Side::Top, 4.);
                    match image_tip {
                        Some(build) => d.tip_custom(build, at),
                        None => d.tip(tip_text, at),
                    }
                }),
        )
        .when_some(sweep, |d, t| {
            // A third of the card's width sweeping from -120% to 320% of itself.
            let left = -1.2 + 4.4 * t;
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(left / 3.0))
                    .w(relative(1.0 / 3.0))
                    .bg(gpui_kit::linear_gradient(
                        90.,
                        gpui_kit::linear_color_stop(p.c("foreground").opacity(0.), 0.),
                        gpui_kit::linear_color_stop(p.c("foreground").opacity(0.1), 0.5),
                    )),
            )
        })
        .child(
            action("close", format!("attachment-remove-{id}"))
                .right(px(4.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.remove_attachment(id, cx)
                })),
        )
        .when(error.is_some(), |d| {
            d.child(
                action("refresh", format!("attachment-retry-{id}"))
                    .right(px(32.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.retry_attachment(id, cx)
                    })),
            )
        })
        .into_any_element()
}

/// `AttachmentPreviewTooltipContent` with an image (`p-1.5 max-w-[260px] rounded-xl
/// bg-popover/95 border shadow-lg`): the image at most 192 px tall, then the name and meta.
pub fn image_tip(
    source: gpui_kit::ImageSource,
    name: &str,
    meta: &str,
    cx: &gpui_kit::App,
) -> AnyElement {
    let p = &Ui::get(cx).palette;
    div()
        .p(px(6.))
        .max_w(px(260.))
        .overflow_hidden()
        .rounded(px(12.))
        .bg(p.c("popover").opacity(0.95))
        .border_1()
        .border_color(p.c("border"))
        .shadow_lg()
        .child(
            div().flex().justify_center().child(
                gpui_kit::img(source)
                    .max_h(px(192.))
                    .max_w(px(260. - 12. - 2.))
                    .rounded(px(8.))
                    .object_fit(gpui_kit::ObjectFit::Contain),
            ),
        )
        .child(
            div()
                .mt_1()
                .px_1()
                .py(px(2.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(p.c("foreground"))
                        .child(name.to_owned()),
                )
                .when(!meta.is_empty(), |d| {
                    d.child(
                        div()
                            .typo(Typo::Micro)
                            .text_color(p.c("muted-foreground"))
                            .child(meta.to_owned()),
                    )
                }),
        )
        .into_any_element()
}

/// The + menu (`ComposerAttachmentControls`' dropdown: `align="start"`, 4 px below the
/// button, flipped above when there is no room): Attach files.
pub fn menu(
    anchor: gpui_kit::Bounds<gpui_kit::Pixels>,
    viewport_height: gpui_kit::Pixels,
    cx: &Context<Shell>,
) -> AnyElement {
    use gpui_kit::{anchored, deferred, point};
    let p = &Ui::get(cx).palette;
    let item = div()
        .id("attach-files")
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.))
        .px_2()
        .py_1()
        .cursor_pointer()
        .typo(Typo::UiLabel)
        .text_color(p.c("surface-elevated-foreground"))
        .hover(|s| s.bg(p.c("interactive-hover")))
        .child(
            Icon::new("attachment-2")
                .size(14.)
                .color(p.c("muted-foreground")),
        )
        .child("Attach files")
        .on_click(cx.listener(|this, _, _, cx| this.pick_attachments(cx)));
    let surface = pc_ui::popover::surface(p, None)
        .id("attach-menu")
        .p_1()
        .min_w(px(128.))
        .occlude()
        .child(item);
    let scrim = deferred(
        div()
            .id("attach-menu-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.attachments.menu_open = false;
                    cx.notify();
                }),
            ),
    )
    .with_priority(1);
    // One item: `p-1` around a 28 px row, plus the border.
    const HEIGHT: f32 = 4. + 28. + 4. + 2.;
    let below = anchor.bottom() + px(4. + HEIGHT + 8.) <= viewport_height;
    let (y, side) = if below {
        (anchor.bottom() + px(4.), gpui_kit::Anchor::TopLeft)
    } else {
        (anchor.top() - px(4.), gpui_kit::Anchor::BottomLeft)
    };
    let popover = deferred(
        anchored()
            .position(point(anchor.left().round(), y.round()))
            .anchor(side)
            .child(pc_ui::popover::appear("attachment-popup", surface)),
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

/// `ComposerDragOverlay`: shown over the card while files are dragged over it.
pub fn drop_overlay(radius: f32, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    div()
        .absolute()
        .top(px(-1.))
        .left(px(-1.))
        .right(px(-1.))
        .bottom(px(-1.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .border_1()
        .border_color(p.c("border/80"))
        .bg(p.c("surface-elevated").opacity(0.9))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new("attachment-2").size(18.).color(p.c("foreground"))),
                )
                .child(
                    div()
                        .mt_2()
                        .typo(Typo::UiLabel)
                        .text_color(p.c("muted-foreground"))
                        .child("Drop files here to attach"),
                ),
        )
        .into_any_element()
}
