//! The Files surface's editor (`FilesView mode="editor-only"`): the open file's path bar and
//! its text in gpui-kit's code editor, highlighted by pc-markdown's syntect highlighter (the
//! same colours as code blocks and diffs) on a worker. Mod+S saves with the revision it was read
//! at, so a file changed on disk since is not overwritten.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use gpui_kit::component::input::{
    Editor, EditorState, HighlightStyleResolver, InputEdit, InputEvent, InputHighlighter, Rope,
    RopeExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FontStyle, FontWeight, HighlightStyle, Hsla,
    InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Task, Window, div, px,
};
use pc_files::{FilesApi as _, LineEnding, LoadPlan, Revision, TextLoad, WriteOptions};
use pc_markdown::highlight::{Span, Token};
use pc_ui::{Typo, TypoExt as _, Ui};

use crate::shell::Shell;

/// `LARGE_CONTENT_BYTES`: bigger files show plain.
const HIGHLIGHT_LIMIT: usize = 500_000;

enum Body {
    Loading,
    Error(String),
    Binary,
    Text(Entity<EditorState>),
}

pub struct OpenFile {
    pub path: String,
    body: Body,
    /// What is on disk as far as we know: the text and revision last read or saved.
    saved: String,
    revision: Revision,
    line_ending: LineEnding,
    pub(crate) dirty: bool,
    pub(crate) saving: bool,
    request: u64,
}

impl Shell {
    /// The file shown in the editor (the selected tab), if loaded or loading.
    pub(crate) fn active_file(&self) -> Option<&OpenFile> {
        self.files_panel
            .selected
            .as_ref()
            .and_then(|p| self.open_files.get(p))
    }

    /// Load `path` into its own editor unless it has one (`reload` reads it again).
    pub(crate) fn file_editor_open(
        &mut self,
        path: String,
        reload: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !reload && self.open_files.contains_key(&path) {
            return;
        }
        self.file_request += 1;
        let request = self.file_request;
        let binary = !matches!(pc_files::classify::plan_load(&path), LoadPlan::ReadText);
        self.open_files.insert(
            path.clone(),
            OpenFile {
                path: path.clone(),
                // Images and PDFs get their viewers later; for now they read as binary.
                body: if binary { Body::Binary } else { Body::Loading },
                saved: String::new(),
                revision: Revision::Unknown,
                line_ending: LineEnding::Lf,
                dirty: false,
                saving: false,
                request,
            },
        );
        if binary {
            return;
        }
        let (Some(live), Some(root)) = (self.live.as_ref(), self.files_panel.folder.clone()) else {
            return;
        };
        let http = live.http().clone();
        let key = path.clone();
        let task = cx.background_spawn(async move {
            http.fs_read(&root, &path).map(|read| {
                let load = pc_files::classify::finish_text_load(&read.content);
                (load, read.revision)
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(f) = this
                    .open_files
                    .get_mut(&key)
                    .filter(|f| f.request == request)
                else {
                    return;
                };
                match result {
                    Err(e) => f.body = Body::Error(e.message()),
                    Ok((TextLoad::Binary, _)) => f.body = Body::Binary,
                    Ok((
                        TextLoad::Text {
                            content,
                            draft,
                            line_ending,
                        },
                        revision,
                    )) => {
                        f.saved = content;
                        f.revision = revision;
                        f.line_ending = line_ending;
                        f.dirty = false;
                        let editor = new_editor(&f.path, &draft, window, cx);
                        cx.subscribe(&editor, move |this, editor, e: &InputEvent, cx| {
                            if let InputEvent::Change = e
                                && let Some(f) = this.open_files.get_mut(&key)
                            {
                                let dirty = editor.read(cx).value().as_ref() != f.saved;
                                if dirty != f.dirty {
                                    f.dirty = dirty;
                                    cx.notify();
                                }
                            }
                        })
                        .detach();
                        f.body = Body::Text(editor);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Mod+S on the active file.
    pub(crate) fn file_editor_save(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.files_panel.selected.clone() {
            self.file_save(path, false, cx);
        }
    }

    /// Write a file's draft, guarded by the revision it was read at. With `then_close`, its
    /// tab closes once the write succeeds (the unsaved-changes dialog's Save changes).
    pub(crate) fn file_save(&mut self, path: String, then_close: bool, cx: &mut Context<Self>) {
        let (Some(live), Some(root)) = (self.live.as_ref(), self.files_panel.folder.clone()) else {
            return;
        };
        let Some(f) = self.open_files.get_mut(&path) else {
            return;
        };
        let Body::Text(editor) = &f.body else {
            return;
        };
        if f.saving {
            return;
        }
        if !f.dirty {
            if then_close {
                self.files_close_now(path, cx);
            }
            return;
        }
        f.saving = true;
        let text = editor.read(cx).value().to_string();
        let content = pc_files::classify::serialize_editor_content(&text, f.line_ending);
        let options = WriteOptions::guarded(&f.revision, false);
        let (http, request) = (live.http().clone(), f.request);
        let target = path.clone();
        let task = cx.background_spawn(async move {
            http.fs_write(&root, &target, &content, &options)
                .map(|r| r.revision)
                .map_err(|e| e.message())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(f) = this
                    .open_files
                    .get_mut(&path)
                    .filter(|f| f.request == request)
                else {
                    return;
                };
                f.saving = false;
                match result {
                    Ok(revision) => {
                        f.saved = text;
                        f.revision = Revision::from_header(revision.as_deref());
                        if let Body::Text(editor) = &f.body {
                            f.dirty = editor.read(cx).value().as_ref() != f.saved;
                        }
                        let folder = this.files_panel.folder.clone();
                        if let (Some(live), Some(folder)) = (this.live.as_mut(), folder) {
                            live.ensure_git_status(&folder, true);
                        }
                        if then_close {
                            this.files_close_now(path.clone(), cx);
                        }
                    }
                    Err(message) => {
                        this.toast(crate::toast::ToastKind::Error, &message, None, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The editor area: path bar and text, or the empty state.
    pub(crate) fn file_editor_view(&self, cx: &Context<Self>) -> AnyElement {
        let ui = Ui::get(cx);
        let p = ui.palette.clone();
        let muted = p.c("muted-foreground");
        let Some(f) = self.active_file() else {
            return files_empty_state(self.files_panel.folder.as_deref(), &p);
        };
        let root = self.files_panel.folder.clone().unwrap_or_default();
        let rel = pc_files::path::to_root_relative_path(&f.path, &root);
        let folder_name = root
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or("/")
            .to_owned();
        // `FilePathBar`: the folder, then each segment, the file's own in the foreground.
        let mut crumbs = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .typo(Typo::UiLabel)
            .text_color(muted)
            .child(div().flex_none().child(folder_name));
        let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            crumbs = crumbs.child("/").child(
                div()
                    .when(last, |d| {
                        d.text_color(p.c("foreground"))
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!last, |d| d.flex_none())
                    .truncate()
                    .child(part.to_string()),
            );
        }
        if f.dirty {
            crumbs = crumbs.child(
                div()
                    .ml_1()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(p.c("foreground").opacity(0.6)),
            );
        }
        let bar = div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(p.c("border/60"))
            .child(crumbs)
            .when(f.saving, |d| {
                d.child(div().typo(Typo::Meta).text_color(muted).child("Saving..."))
            });
        let centered = |text: String| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .typo(Typo::UiLabel)
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let body = match &f.body {
            Body::Loading => centered("Loading...".into()),
            Body::Error(e) => centered(e.clone()),
            Body::Binary => centered("This file can't be shown as text.".into()),
            Body::Text(editor) => div()
                .id("file-editor")
                .flex_1()
                .min_h_0()
                .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, _, cx| {
                    let k = &e.keystroke;
                    if k.key == "s" && (k.modifiers.control || k.modifiers.platform) {
                        this.file_editor_save(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Editor::new(editor)
                        .appearance(false)
                        .bordered(false)
                        .h_full()
                        .font_family(ui.fonts.mono.clone())
                        .text_size(px(13.)),
                )
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.c("background"))
            .child(bar)
            .child(body)
            .into_any_element()
    }
}

/// `FilesEmptyState`: what the surface shows beside the tree with no file open.
fn files_empty_state(folder: Option<&str>, p: &pc_ui::Palette) -> AnyElement {
    let name = folder
        .and_then(|f| f.rsplit('/').find(|s| !s.is_empty()))
        .unwrap_or("this folder")
        .to_owned();
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .p_6()
        .child(
            div()
                .typo(Typo::UiLabel)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.c("foreground"))
                .child("No file open"),
        )
        .child(
            div()
                .typo(Typo::Meta)
                .text_color(p.c("muted-foreground"))
                .child(format!("Pick a file in {name} to view or edit it.")),
        )
        .into_any_element()
}

fn new_editor(
    path: &str,
    text: &str,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Entity<EditorState> {
    let lang = pc_diff::language_for_path(path).unwrap_or_default();
    let colors = TokenColors::new(&Ui::get(cx).palette);
    let text = text.to_owned();
    cx.new(move |cx| {
        let mut state = EditorState::new(window, cx).language(lang.clone());
        let colors = colors.clone();
        state.set_highlighter_factory(
            std::rc::Rc::new(move |lang: &str| {
                if lang.is_empty() {
                    return None;
                }
                Some(Box::new(SyntectHighlighter::new(lang, colors.clone()))
                    as Box<dyn InputHighlighter>)
            }),
            cx,
        );
        state.set_value(text, window, cx);
        state
    })
}

/// The palette's `syntax-*` colours per token.
#[derive(Clone)]
struct TokenColors(Arc<[Hsla; 12]>);

impl TokenColors {
    fn new(p: &pc_ui::Palette) -> Self {
        let c = |n: &str| p.try_c(n).unwrap_or_else(|| p.c("foreground"));
        Self(Arc::new([
            c("syntax-foreground"),
            c("syntax-comment"),
            c("syntax-string"),
            c("syntax-number"),
            c("syntax-keyword"),
            c("syntax-operator"),
            c("syntax-function"),
            c("syntax-type"),
            c("syntax-variable"),
            c("syntax-property"),
            c("status-success"),
            c("status-error"),
        ]))
    }

    fn get(&self, t: Token) -> Hsla {
        let i = match t {
            Token::Foreground => 0,
            Token::Comment => 1,
            Token::String => 2,
            Token::Number => 3,
            Token::Keyword => 4,
            Token::Operator => 5,
            Token::Function => 6,
            Token::Type => 7,
            Token::Variable => 8,
            Token::Property => 9,
            Token::Inserted => 10,
            Token::Deleted => 11,
        };
        self.0[i]
    }
}

/// An `InputHighlighter` over pc-markdown's syntect highlighter. The whole text is highlighted
/// on a worker after each change (edits wait 150 ms for the next keystroke); until it lands,
/// lines keep their previous spans.
struct SyntectHighlighter {
    lang: SharedString,
    colors: TokenColors,
    text: Rope,
    spans: Arc<Mutex<(u64, Vec<Vec<Span>>)>>,
    generation: u64,
    _task: Option<Task<()>>,
}

impl SyntectHighlighter {
    fn new(lang: &str, colors: TokenColors) -> Self {
        Self {
            lang: SharedString::from(lang.to_owned()),
            colors,
            text: Rope::new(),
            spans: Arc::new(Mutex::new((0, Vec::new()))),
            generation: 0,
            _task: None,
        }
    }
}

impl InputHighlighter for SyntectHighlighter {
    fn language(&self) -> SharedString {
        self.lang.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        self.text = text.clone();
        self.generation += 1;
        let generation = self.generation;
        let source = text.to_string();
        if source.len() > HIGHLIGHT_LIMIT {
            *self.spans.lock().unwrap() = (generation, Vec::new());
            return;
        }
        let lang = self.lang.to_string();
        let slot = self.spans.clone();
        let wait = edit.is_some();
        let executor = cx.background_executor().clone();
        self._task = Some(cx.spawn(async move |state, cx| {
            if wait {
                executor.timer(std::time::Duration::from_millis(150)).await;
            }
            let lines = executor
                .spawn(async move {
                    let mut h = pc_markdown::highlight::Highlighter::new(&lang)?;
                    Some(h.lines(source.split('\n')))
                })
                .await;
            if let Some(lines) = lines {
                *slot.lock().unwrap() = (generation, lines);
                let _ = state.update(cx, |_, cx| cx.notify());
            }
        }));
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let spans = self.spans.lock().unwrap();
        let text = &self.text;
        let end = range.end.min(text.len());
        let mut out = Vec::new();
        let mut at = range.start;
        if at >= end {
            return vec![(range.clone(), HighlightStyle::default())];
        }
        let first = text.offset_to_point(at).row;
        let last = text.offset_to_point(end.saturating_sub(1)).row;
        for row in first..=last {
            let start = text.line_start_offset(row);
            let line_end = text.line_end_offset(row);
            for s in spans.1.get(row).map(Vec::as_slice).unwrap_or(&[]) {
                let a = (start + s.range.start).min(line_end).max(at);
                let b = (start + s.range.end).min(line_end).min(end);
                if b <= a {
                    continue;
                }
                if a > at {
                    out.push((at..a, HighlightStyle::default()));
                }
                let style = HighlightStyle {
                    color: Some(self.colors.get(s.token)),
                    font_weight: s.style.bold.then_some(FontWeight::BOLD),
                    font_style: s.style.italic.then_some(FontStyle::Italic),
                    ..Default::default()
                };
                out.push((a..b, style));
                at = b;
            }
        }
        if at < range.end {
            out.push((at..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<gpui_kit::component::input::FoldRange> {
        Vec::new()
    }
}
