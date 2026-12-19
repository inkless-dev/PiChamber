//! The composer's autocomplete popup (`ComposerAutocompletePopups`): which picker is open
//! for the editor's text and caret, its keyboard selection, and the command palette
//! (`CommandAutocomplete.tsx`, desktop variant).
//!
//! The pickers' data comes from `composer_data`; the command catalog is loaded per folder
//! by `Live::ensure_commands`; file mentions by `Live::search_mentions` after
//! [`MENTION_DEBOUNCE`], keyed by a token so only the latest query's answer is shown.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use pc_ui::{Typo, TypoExt, Ui};

use crate::composer_data::commands::{
    CatalogCommand, CommandCategory, CommandItem, build_command_list, filter_and_sort_commands,
};
use crate::composer_data::mentions::MentionRows;
use crate::composer_data::trigger::{Trigger, TriggerContext, TriggerKind, resolve_trigger};

/// `FileMentionAutocomplete`'s search debounce.
pub const MENTION_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(180);
use crate::shell::Shell;

/// `COMMAND_CATEGORY_OPTIONS`, in React's order.
const CATEGORIES: [(CommandCategory, &str); 5] = [
    (CommandCategory::All, "All"),
    (CommandCategory::System, "System"),
    (CommandCategory::Prompts, "Prompts"),
    (CommandCategory::Skills, "Skills"),
    (CommandCategory::Extensions, "Extensions"),
];

/// A key the open picker handles before the editor sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    /// Enter or Tab.
    Accept,
    Escape,
}

impl Key {
    /// Plain (unmodified) navigation keys only.
    pub fn from_keystroke(k: &gpui_kit::Keystroke) -> Option<Self> {
        let m = &k.modifiers;
        if m.control || m.alt || m.platform || m.shift || m.function {
            return None;
        }
        match k.key.as_str() {
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "enter" | "tab" => Some(Self::Accept),
            "escape" => Some(Self::Escape),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Autocomplete {
    /// The trigger at the caret after the last edit.
    trigger: Option<Trigger>,
    /// Escape closed the picker; the next edit may open it again.
    dismissed: bool,
    pub category: CommandCategory,
    pub selected: usize,
    pub scroll: ScrollHandle,
    /// Bumped for every new mention query; a search answers for one token.
    pub mention_token: u64,
    /// The last mention rows that landed, and the token they answer.
    pub mention_rows: Option<(u64, MentionRows)>,
}

impl Autocomplete {
    /// The editor changed: resolve the picker for the new text and caret
    /// (`updateAutocompleteState`). A new query or picker starts at the first row.
    /// Returns the mention query to search for after the debounce, with its token.
    pub fn update(&mut self, value: &str, cursor: usize) -> Option<(u64, String)> {
        let next = resolve_trigger(value, cursor, &TriggerContext::default());
        let same = matches!((&self.trigger, &next), (Some(a), Some(b)) if a.kind == b.kind && a.query == b.query);
        let mut search = None;
        if !same {
            self.selected = 0;
            self.scroll.scroll_to_item(0);
            if let Some(t) = next.as_ref().filter(|t| t.kind == TriggerKind::Mention) {
                self.mention_token += 1;
                search = Some((self.mention_token, t.query.clone()));
            }
        }
        if next.is_none() {
            self.category = CommandCategory::All;
        }
        self.trigger = next;
        self.dismissed = false;
        search
    }

    /// Mention rows for `token` landed (stale answers are dropped).
    pub fn mentions_landed(&mut self, token: u64, rows: MentionRows) {
        if token == self.mention_token {
            self.mention_rows = Some((token, rows));
        }
    }

    /// The rows to draw: the latest that landed, kept while a newer query searches so the
    /// list does not blank between keystrokes.
    pub fn mentions(&self) -> Option<&MentionRows> {
        self.mention_rows.as_ref().map(|(_, rows)| rows)
    }

    /// The open picker, if it is one this build draws.
    pub fn open(&self) -> Option<&Trigger> {
        self.trigger
            .as_ref()
            .filter(|t| !self.dismissed && t.kind != TriggerKind::Snippet)
    }

    pub fn close(&mut self) {
        self.dismissed = true;
    }

    /// `setCategory`: the list refilters and the selection starts over.
    pub fn set_category(&mut self, category: CommandCategory) {
        self.category = category;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }

    /// The palette's rows, or `None` while the catalog loads (`filterAndSortCommands`).
    pub fn commands(
        &self,
        catalog: Option<&[CatalogCommand]>,
        has_session: bool,
    ) -> Option<Vec<CommandItem>> {
        let trigger = self.open()?;
        let catalog = catalog?;
        let all = build_command_list(catalog, has_session);
        Some(filter_and_sort_commands(
            &all,
            &trigger.query,
            self.category,
        ))
    }

    /// ↑/↓ wrap around (`(prev ± 1) mod total`).
    pub fn step(&mut self, down: bool, total: usize) {
        if total == 0 {
            return;
        }
        self.selected = if down {
            (self.selected + 1) % total
        } else {
            (self.selected + total - 1) % total
        };
        // `scrollIntoView({ block: "nearest" })`
        self.scroll.scroll_to_item(self.selected);
    }
}

/// The command palette: category chips, rows, and the key hints, above the composer
/// (`absolute bottom-full left-0 w-full max-w-[520px] max-h-80 rounded-xl`).
pub fn command_palette(
    state: &Autocomplete,
    rows: Option<&[CommandItem]>,
    cx: &Context<Shell>,
) -> AnyElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let mono = ui.fonts.mono.clone();
    let chips = CATEGORIES.iter().map(|&(category, label)| {
        let pressed = state.category == category;
        // Button `variant="chip" size="xs"`.
        let (bg, fg, border, hover) = if pressed {
            if p.dark {
                (
                    Some(p.c("primary-base/16")),
                    p.c("primary-base"),
                    p.c("primary-base/20"),
                    p.c("primary-base/22"),
                )
            } else {
                let (base, back) = (p.c("primary-base"), p.c("background"));
                (
                    Some(pc_ui::popover::mix(base, back, 0.10)),
                    base,
                    p.c("primary-base/12"),
                    pc_ui::popover::mix(base, back, 0.16),
                )
            }
        } else {
            (
                None,
                p.c("foreground"),
                p.c("border/60"),
                p.c("interactive-hover"),
            )
        };
        div()
            .id(label)
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .rounded(px(7.))
            .border_1()
            .border_color(border)
            .when_some(bg, |d, bg| d.bg(bg))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .typo(Typo::Meta)
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(fg)
            .child(label)
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, cx| {
                // `onMouseDown preventDefault`: the editor keeps focus.
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.autocomplete.set_category(category);
                cx.notify();
            }))
    });
    let selection = p.c("interactive-selection");
    let selection_fg = p.c("interactive-selection-foreground");
    let hover = p.c("interactive-hover");
    let body: AnyElement = match rows {
        None => div().h(px(84.)).into_any_element(),
        Some([]) => div()
            .px_3()
            .py_4()
            .typo(Typo::UiLabel)
            .text_color(p.c("muted-foreground"))
            .child("No commands found")
            .into_any_element(),
        Some(rows) => div()
            .children(rows.iter().enumerate().map(|(index, command)| {
                let selected = index == state.selected;
                let fg = if selected {
                    selection_fg
                } else {
                    p.c("foreground")
                };
                let muted = if selected {
                    selection_fg.opacity(0.75)
                } else {
                    p.c("muted-foreground")
                };
                let faint = if selected {
                    selection_fg.opacity(0.6)
                } else {
                    p.c("subtle-foreground")
                };
                let item = command.clone();
                div()
                    .id(gpui_kit::SharedString::from(format!("cmd-{}", command.id)))
                    .flex()
                    .items_start()
                    .min_h(px(56.))
                    .px_3()
                    .py(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_color(fg)
                    .when(selected, |d| d.bg(selection))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.autocomplete.selected != index {
                            this.autocomplete.selected = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept_command(&item, window, cx)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(mono.clone())
                                            .typo(Typo::UiLabel)
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .child(format!("/{}", command.invocation)),
                                    )
                                    .child(
                                        div()
                                            .ml_auto()
                                            .flex_none()
                                            .max_w(relative(0.45))
                                            .truncate()
                                            .typo(Typo::Xs)
                                            .text_color(muted)
                                            .child(command.label()),
                                    ),
                            )
                            .when_some(command.description.clone(), |d, desc| {
                                d.child(
                                    div()
                                        .mt_1()
                                        .truncate()
                                        .text_size(px(12.))
                                        .line_height(px(20.))
                                        .text_color(muted)
                                        .child(desc),
                                )
                            })
                            .when(
                                command.is_skill && command.name != command.invocation,
                                |d| {
                                    d.child(
                                        div()
                                            .mt(px(2.))
                                            .truncate()
                                            .typo(Typo::Xs)
                                            .text_color(faint)
                                            .child(command.name.clone()),
                                    )
                                },
                            ),
                    )
            }))
            .into_any_element(),
    };
    div()
        .id("command-palette")
        .absolute()
        .bottom(relative(1.))
        .left_0()
        .w_full()
        .max_w(px(520.))
        .max_h(px(320.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(p.c("border/80"))
        .bg(p.c("surface-elevated"))
        .text_color(p.c("surface-elevated-foreground"))
        .shadow_lg()
        .occlude()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(6.))
                .border_b_1()
                .border_color(p.c("border/60"))
                .children(chips),
        )
        .child(
            div()
                .id("command-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&state.scroll)
                .px_1()
                .py(px(6.))
                .child(body),
        )
        .child(
            div()
                .flex_none()
                .border_t_1()
                .border_color(p.c("border/60"))
                .px_3()
                .py_2()
                .typo(Typo::Xs)
                .text_color(p.c("muted-foreground"))
                .child("↑↓ Navigate · Enter Select · Esc Close"),
        )
        .into_any_element()
}

/// `truncatePathMiddle`: keep the file name and as many leading folders as fit in
/// `max_length` (at least 16) characters, eliding the rest with `…`.
pub fn truncate_path_middle(value: &str, max_length: usize) -> String {
    let max_length = max_length.max(16);
    let len = |s: &str| s.encode_utf16().count();
    if len(value) <= max_length {
        return value.to_string();
    }
    let mut segments: Vec<&str> = value.split('/').collect();
    if segments.len() <= 1 {
        return value.to_string();
    }
    let file = segments.pop().unwrap_or_default();
    if file.is_empty() {
        return value.to_string();
    }
    let budget = max_length.saturating_sub(len(file) + 2);
    if budget == 0 {
        return format!("…/{file}");
    }
    let mut prefix = String::new();
    for segment in segments.iter().filter(|s| !s.is_empty()) {
        let candidate = if prefix.is_empty() {
            segment.to_string()
        } else {
            format!("{prefix}/{segment}")
        };
        if len(&candidate) > budget {
            break;
        }
        prefix = candidate;
    }
    if prefix.is_empty() {
        prefix = segments
            .first()
            .map(|first| first.chars().take(budget).collect())
            .unwrap_or_default();
    }
    if prefix.is_empty() {
        format!("…/{file}")
    } else {
        format!("{prefix}…/{file}")
    }
}

/// `getFileIcon`: the icon and its colour token for a search hit.
fn file_icon(hit: &pc_protocol::composer::FileSearchHit, p: &pc_ui::Palette) -> pc_ui::Icon {
    let ext = hit.extension.as_deref().map(str::to_lowercase);
    let (name, color) = match ext.as_deref() {
        Some("ts" | "tsx" | "js" | "jsx") => ("code", p.c("status-info")),
        Some("json") => ("code", p.c("status-warning")),
        Some("md" | "mdx") => ("file", p.c("muted-foreground")),
        Some("png" | "jpg" | "jpeg" | "gif" | "svg") => ("file-image", p.c("status-success")),
        _ => ("file-pdf", p.c("muted-foreground")),
    };
    pc_ui::Icon::new(name).size(14.).color(color)
}

/// The file mention picker (`FileMentionAutocomplete`): folders, recent files and files,
/// separated by rules, above the composer (`max-w-[640px] max-h-64 border-2 mb-2`).
pub fn mention_picker(state: &Autocomplete, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let selection = p.c("interactive-selection");
    let rows = state.mentions();
    let row = |index: usize, icon: pc_ui::Icon, label: String| {
        let selected = index == state.selected;
        div()
            .id(("mention", index))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .typo(Typo::UiLabel)
            .text_color(p.c("foreground"))
            .when(selected, |d| d.bg(selection))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.autocomplete.selected != index {
                    this.autocomplete.selected = index;
                    cx.notify();
                }
            }))
            .on_click(
                cx.listener(move |this, _, window, cx| this.accept_mention(index, window, cx)),
            )
            .child(icon)
            .child(div().flex_1().min_w_0().truncate().child(label))
    };
    let rule = || div().my_1().border_t_1().border_color(p.c("border/60"));
    let mut children: Vec<AnyElement> = Vec::new();
    match rows {
        Some(r) if !r.is_empty() => {
            let label = |h: &pc_protocol::composer::FileSearchHit| {
                let path = if h.relative_path.is_empty() {
                    h.name.clone()
                } else {
                    h.relative_path.clone()
                };
                truncate_path_middle(&path, 60)
            };
            let mut index = 0;
            for d in &r.directories {
                let icon = pc_ui::Icon::new("folder-3-fill")
                    .size(14.)
                    .color(p.c("primary/60"));
                children.push(row(index, icon, label(d)).into_any_element());
                index += 1;
            }
            if !r.directories.is_empty() && !(r.recent.is_empty() && r.files.is_empty()) {
                children.push(rule().into_any_element());
            }
            for f in &r.recent {
                children.push(row(index, file_icon(f, p), label(f)).into_any_element());
                index += 1;
            }
            if !r.recent.is_empty() && !r.files.is_empty() {
                children.push(rule().into_any_element());
            }
            for f in &r.files {
                children.push(row(index, file_icon(f, p), label(f)).into_any_element());
                index += 1;
            }
        }
        Some(_) => children.push(
            div()
                .px_3()
                .py_2()
                .typo(Typo::UiLabel)
                .text_color(p.c("muted-foreground"))
                .child("No matches found")
                .into_any_element(),
        ),
        // The first search is still out (`py-4` around the spinner in React).
        None => children.push(div().h(px(48.)).into_any_element()),
    }
    div()
        .id("mention-picker")
        .absolute()
        .bottom(relative(1.))
        .mb_2()
        .left_0()
        .w_full()
        .max_w(px(640.))
        .max_h(px(256.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(12.))
        .border_2()
        .border_color(p.c("border/60"))
        .bg(p.c("background"))
        .occlude()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            div()
                .id("mention-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&state.scroll)
                .child(div().pb_2().children(children)),
        )
        .child(
            div()
                .flex_none()
                .border_t_1()
                .border_color(p.c("border"))
                .px_3()
                .pt_1()
                .pb(px(6.))
                .typo(Typo::Meta)
                .text_color(p.c("muted-foreground"))
                .child("↑↓ navigate • Enter select • Esc close"),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_for_a_leading_slash_and_resets_the_selection() {
        let mut a = Autocomplete::default();
        a.update("/", 1);
        assert!(a.open().is_some());
        a.step(true, 3);
        assert_eq!(a.selected, 1);
        a.update("/r", 2);
        assert_eq!(a.selected, 0, "a new query starts at the first row");
        a.update("hello /r", 8);
        assert!(a.open().is_none(), "a slash mid-text opens nothing");
    }

    #[test]
    fn escape_closes_until_the_next_edit() {
        let mut a = Autocomplete::default();
        a.update("/", 1);
        a.close();
        assert!(a.open().is_none());
        a.update("/c", 2);
        assert!(a.open().is_some());
    }

    #[test]
    fn mention_queries_get_fresh_tokens_and_stale_rows_are_dropped() {
        let mut a = Autocomplete::default();
        let (first, q) = a.update("see @re", 7).expect("search");
        assert_eq!(q, "re");
        let (second, _) = a.update("see @rea", 8).expect("search");
        assert!(second > first);
        a.mentions_landed(first, MentionRows::default());
        assert!(a.mentions().is_none(), "an older query's rows are dropped");
        a.mentions_landed(second, MentionRows::default());
        assert!(a.mentions().is_some());
    }

    #[test]
    fn truncates_paths_like_react() {
        assert_eq!(truncate_path_middle("src/a.ts", 60), "src/a.ts");
        let long =
            "packages/ui/src/components/chat/composer/state/useComposerAutocompleteHandlers.ts";
        assert_eq!(
            truncate_path_middle(long, 60),
            "packages/ui/src…/useComposerAutocompleteHandlers.ts"
        );
    }

    #[test]
    fn steps_wrap_both_ways() {
        let mut a = Autocomplete::default();
        a.step(false, 3);
        assert_eq!(a.selected, 2);
        a.step(true, 3);
        assert_eq!(a.selected, 0);
    }
}
