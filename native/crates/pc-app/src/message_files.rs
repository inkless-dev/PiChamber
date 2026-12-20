//! A sent user message's files (`UserMessageAttachments`): a trigger at the right end of the
//! message's actions row, `name (size)` or `N attachments`, that opens a popover listing them.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, anchored, deferred, div, point, px,
};
use pc_timeline::body::FileChip;
use pc_ui::{Icon, Placement, Side, Tip, Typo, TypoExt, Ui};

use crate::attachments_ui::format_size;
use crate::shell::Shell;

const GITHUB_ISSUE_LINK_MIME: &str = "application/vnd.github.issue-link";
const GITHUB_PR_LINK_MIME: &str = "application/vnd.github.pull-request-link";

/// Which message's popover is open.
#[derive(Default)]
pub struct MessageFiles {
    open: Option<String>,
    /// The outside press that last closed it, so that press landing on the trigger does not
    /// reopen it.
    closed_at: Option<Point<Pixels>>,
}

impl MessageFiles {
    pub fn open_for(&self) -> Option<&str> {
        self.open.as_deref()
    }
}

impl Shell {
    fn toggle_message_files(
        &mut self,
        key: &str,
        press: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.message_files;
        if press.is_some() && state.closed_at.take() == press {
            return;
        }
        state.open = match state.open.as_deref() {
            Some(open) if open == key => None,
            _ => Some(key.to_owned()),
        };
        cx.notify();
    }

    fn close_message_files(&mut self, press: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.message_files.open.take().is_some() {
            self.message_files.closed_at = press;
            cx.notify();
        }
    }
}

/// The files a message lists: file parts with a name, type or address.
fn shown(f: &FileChip) -> bool {
    f.filename.is_some() || f.mime.is_some() || f.url.is_some()
}

fn is_github_link(f: &FileChip) -> bool {
    matches!(
        f.mime.as_deref(),
        Some(GITHUB_ISSUE_LINK_MIME | GITHUB_PR_LINK_MIME)
    )
}

/// `resolveDisplayName`: a GitHub link's title, else the last path segment of the name or
/// address.
pub fn display_name(f: &FileChip) -> String {
    if is_github_link(f)
        && let Some(name) = f
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
    {
        return name.to_owned();
    }
    let Some(path) = f
        .filename
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(f.url.as_deref())
    else {
        return "Unnamed file".to_owned();
    };
    let normalized = path.replace('\\', "/");
    match normalized.rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_owned(),
        _ => path.to_owned(),
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map_or_else(String::new, |(_, ext)| ext.to_lowercase())
}

/// The trigger's label: `name (size)` for one file, else `N attachments`.
pub fn trigger_label(files: &[&FileChip]) -> String {
    match files {
        [one] => {
            let size = format_size(one.size.unwrap_or(0));
            if size.is_empty() {
                display_name(one)
            } else {
                format!("{} ({size})", display_name(one))
            }
        }
        _ => format!("{} attachments", files.len()),
    }
}

/// A row's second line: `EXT · mime · size`, `FILE` when there is no extension.
pub fn meta_line(f: &FileChip) -> String {
    let name = display_name(f);
    let ext = extension(&name).to_uppercase();
    let ext = if ext.is_empty() {
        "FILE".to_owned()
    } else {
        ext
    };
    let size = format_size(f.size.unwrap_or(0));
    [
        Some(ext),
        f.mime.clone().filter(|m| !m.is_empty()),
        Some(size).filter(|s| !s.is_empty()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// The trigger, with the popover above it (`side="top" align="end" sideOffset={6}`) while open.
pub fn trigger(
    key: &str,
    all: &[&FileChip],
    open: bool,
    scale: f32,
    cx: &Context<Shell>,
) -> Option<AnyElement> {
    let files: Vec<&FileChip> = all.iter().copied().filter(|f| shown(f)).collect();
    if files.is_empty() {
        return None;
    }
    let p = &Ui::get(cx).palette;
    let count = files.len();
    let tip = if count == 1 {
        format!("Attachment: {}", display_name(files[0]))
    } else {
        format!("View {count} attachments")
    };
    let subtle = p.c("subtle-foreground");
    let fg = p.c("foreground");
    let owned = key.to_owned();
    let button = div()
        .id(SharedString::from(format!("message-files-{key}")))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .px(px(6.))
        .py_1()
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(subtle)
        .hover(move |s| s.text_color(fg))
        .cursor_pointer()
        .on_click(
            cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                let press = match event {
                    gpui_kit::ClickEvent::Mouse(m) => Some(m.down.position),
                    _ => None,
                };
                this.toggle_message_files(&owned, press, cx);
            }),
        )
        .child(
            div().flex_none().child(
                Icon::new("attachment-2")
                    .size(14.)
                    .color(p.c("muted-foreground")),
            ),
        )
        .child(
            div()
                .max_w(px(200.))
                .truncate()
                .child(trigger_label(&files)),
        )
        .child(
            div().flex_none().opacity(0.6).child(
                Icon::new(if open { "arrow-up-s" } else { "arrow-down-s" })
                    .size(14.)
                    .color(subtle),
            ),
        )
        .tip(tip, Placement::new(Side::Top, 4.));
    Some(
        div()
            .relative()
            .flex_none()
            .child(button)
            .when(open, |d| {
                d.child(
                    div().absolute().top_0().right_0().child(deferred(
                        anchored()
                            .anchor(gpui_kit::Anchor::BottomRight)
                            .offset(point(px(0.), px(-6.)))
                            .snap_to_window_with_margin(px(8.))
                            .child(pc_ui::popover::appear(
                                "message-files-popup",
                                popover(&files, scale, cx),
                            )),
                    )),
                )
            })
            .into_any_element(),
    )
}

/// The list (`changedFilesPopoverClassName`, `w-84 max-h-96 p-3 space-y-3`): `Attachments (N)`
/// over a rule, then a row per file (icon, name, `EXT · mime · size`) with rules between.
fn popover(files: &[&FileChip], scale: f32, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let fg = p.c("foreground");
    let muted = p.c("muted-foreground");
    let header = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .pb_2()
        .border_b_1()
        .border_color(p.c("border/30"))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(Icon::new("attachment-2").size(14.).color(muted))
        .child(format!("Attachments ({})", files.len()));
    let rows = files.iter().enumerate().map(|(ix, f)| {
        let name = display_name(f);
        // An image row previews in a tooltip to its left (`AttachmentPreviewTooltipContent`).
        let preview = f
            .mime
            .as_deref()
            .filter(|m| m.starts_with("image/"))
            .and(f.url.clone())
            .map(|url| {
                let ext = extension(&name).to_uppercase();
                let size = format_size(f.size.unwrap_or(0));
                let meta = [ext, size]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let name = name.clone();
                std::rc::Rc::new(move |_: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
                    match data_url_image(&url) {
                        Some(image) => {
                            crate::attachments_ui::image_tip(image.into(), &name, &meta, cx)
                        }
                        None => div().into_any_element(),
                    }
                }) as pc_ui::TipBuilder
            });
        div()
            .id(("message-file", ix))
            .when_some(preview, |d, build| {
                d.cursor_pointer()
                    .tip_custom(build, Placement::new(Side::Left, 4.))
            })
            .when(ix > 0, |d| {
                d.mt_3().pt_3().border_t_1().border_color(p.c("border/20"))
            })
            .flex()
            .items_start()
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .mt(px(2.))
                    .child(crate::file_icons::file_type_icon(
                        &name, 20., !p.dark, scale,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .typo(Typo::Micro)
                            .text_color(muted)
                            .child(meta_line(f)),
                    ),
            )
    });
    pc_ui::popover::surface(p, Some(p.c("surface-elevated")))
        .id("message-files-popover")
        .w(px(336.))
        .max_h(px(384.))
        .overflow_y_scroll()
        .p_3()
        .flex()
        .flex_col()
        .gap_3()
        .occlude()
        .text_color(p.c("surface-elevated-foreground"))
        .on_mouse_down_out(
            cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                this.close_message_files(Some(event.position), cx)
            }),
        )
        .child(header)
        .child(div().flex().flex_col().children(rows))
        .into_any_element()
}

/// A `data:<mime>;base64,` URL's image, decoded once and kept (the last few).
fn data_url_image(url: &str) -> Option<std::sync::Arc<gpui_kit::Image>> {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::Arc;
    thread_local! {
        static CACHE: RefCell<VecDeque<(u64, Arc<gpui_kit::Image>)>> = const { RefCell::new(VecDeque::new()) };
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        url.hash(&mut h);
        h.finish()
    };
    if let Some(hit) = CACHE.with(|c| {
        c.borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, i)| i.clone())
    }) {
        return Some(hit);
    }
    let (head, data) = url.strip_prefix("data:")?.split_once(',')?;
    let mime = head.strip_suffix(";base64")?;
    let format = gpui_kit::ImageFormat::from_mime_type(mime)?;
    let image = Arc::new(gpui_kit::Image::from_bytes(format, decode_base64(data)?));
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.push_back((key, image.clone()));
        if c.len() > 8 {
            c.pop_front();
        }
    });
    Some(image)
}

/// Standard base64 (padding optional, whitespace skipped).
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chip(
        filename: Option<&str>,
        mime: Option<&str>,
        url: Option<&str>,
        size: Option<u64>,
    ) -> FileChip {
        FileChip {
            filename: filename.map(str::to_owned),
            mime: mime.map(str::to_owned),
            url: url.map(str::to_owned),
            size,
        }
    }

    #[test]
    fn names_follow_resolve_display_name() {
        assert_eq!(
            display_name(&chip(Some("a/b\\notes.txt"), None, None, None)),
            "notes.txt"
        );
        assert_eq!(
            display_name(&chip(None, None, Some("file:///x/y.png"), None)),
            "y.png"
        );
        assert_eq!(
            display_name(&chip(None, Some("text/plain"), None, None)),
            "Unnamed file"
        );
        assert_eq!(
            display_name(&chip(
                Some(" Fix #3 "),
                Some(GITHUB_PR_LINK_MIME),
                Some("https://x/3"),
                None
            )),
            "Fix #3"
        );
    }

    #[test]
    fn labels_and_meta_lines() {
        let one = chip(Some("notes.txt"), Some("text/plain"), None, Some(17));
        let two = chip(Some("README"), None, None, None);
        assert_eq!(trigger_label(&[&one]), "notes.txt (17 B)");
        assert_eq!(trigger_label(&[&two]), "README");
        assert_eq!(trigger_label(&[&one, &two]), "2 attachments");
        assert_eq!(meta_line(&one), "TXT · text/plain · 17 B");
        assert_eq!(meta_line(&two), "FILE");
        assert!(!shown(&chip(None, None, None, Some(3))));
    }

    #[test]
    fn base64_decodes() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_base64("YQ==").unwrap(), b"a");
        assert!(decode_base64("a$b").is_none());
    }
}
