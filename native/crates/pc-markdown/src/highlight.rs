//! Code-block highlighting: syntect grammars (plus two-face's extra syntaxes such as TypeScript),
//! with scopes mapped to the `--md-syntax-*` tokens by the rules of the web UI's static Shiki
//! theme `pichamber-md` (`markdownShikiThemeDefinition.ts`). Colours are resolved by the caller
//! from the active theme, so a theme switch never re-tokenizes.
//!
//! Regexes run on Oniguruma; the grammars are two-face's fancy-regex dump (see `Cargo.toml` and
//! the crate README). Long inputs are split across threads with exactly the sequential result;
//! [`Highlighter`] continues a file across calls.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// `--md-syntax-*` (see `markdownSyntaxVars.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    Foreground,
    Comment,
    String,
    Number,
    Keyword,
    Operator,
    Function,
    Type,
    Variable,
    Property,
    Inserted,
    Deleted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontStyle {
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// Byte range within the line.
    pub range: Range<usize>,
    pub token: Token,
    pub style: FontStyle,
}

/// `(selectors, token, style)` in the theme's order.
const RULES: &[(&[&str], Option<Token>, FontStyle)] = &[
    (
        &[
            "comment",
            "punctuation.definition.comment",
            "string.comment",
        ],
        Some(Token::Comment),
        ITALIC,
    ),
    (
        &["string", "punctuation.definition.string", "string.template"],
        Some(Token::String),
        PLAIN,
    ),
    (
        &[
            "constant.numeric",
            "constant.language",
            "constant.character",
            "constant",
        ],
        Some(Token::Number),
        PLAIN,
    ),
    (
        &[
            "keyword",
            "storage",
            "storage.type",
            "storage.modifier",
            "keyword.control",
        ],
        Some(Token::Keyword),
        PLAIN,
    ),
    (
        &[
            "keyword.operator",
            "punctuation.separator",
            "punctuation.terminator",
        ],
        Some(Token::Operator),
        PLAIN,
    ),
    (
        &[
            "entity.name.function",
            "support.function",
            "meta.function-call",
        ],
        Some(Token::Function),
        PLAIN,
    ),
    (
        &[
            "entity.name.type",
            "entity.name.class",
            "support.type",
            "support.class",
            "entity.other.inherited-class",
        ],
        Some(Token::Type),
        PLAIN,
    ),
    (
        &[
            "variable",
            "variable.other",
            "variable.parameter",
            "meta.definition.variable",
        ],
        Some(Token::Variable),
        PLAIN,
    ),
    (
        &[
            "variable.other.property",
            "meta.property-name",
            "support.type.property-name",
        ],
        Some(Token::Property),
        PLAIN,
    ),
    // Shell, mapped to what Shiki's shellscript grammar scopes: the command is
    // `entity.name.command` (function colour), words after it `string.unquoted.argument`, and
    // flags `constant.other.option`. Scoped to `.shell` so other languages' argument lists keep
    // their own colours.
    (&["variable.function"], Some(Token::Function), PLAIN),
    (
        &["meta.function-call.arguments.shell"],
        Some(Token::String),
        PLAIN,
    ),
    (&["variable.parameter.option"], Some(Token::Number), PLAIN),
    (
        &["entity.name.tag", "punctuation.definition.tag"],
        Some(Token::Keyword),
        PLAIN,
    ),
    (
        &["entity.other.attribute-name"],
        Some(Token::Property),
        PLAIN,
    ),
    (&["markup.bold", "punctuation.definition.bold"], None, BOLD),
    (
        &["markup.italic", "punctuation.definition.italic"],
        None,
        ITALIC,
    ),
    (&["markup.heading"], Some(Token::Keyword), BOLD),
    (
        &["markup.inserted", "punctuation.definition.inserted"],
        Some(Token::Inserted),
        PLAIN,
    ),
    (
        &["markup.deleted", "punctuation.definition.deleted"],
        Some(Token::Deleted),
        PLAIN,
    ),
    (&["invalid", "invalid.illegal"], Some(Token::Deleted), PLAIN),
];

const PLAIN: FontStyle = FontStyle {
    bold: false,
    italic: false,
};
const ITALIC: FontStyle = FontStyle {
    bold: false,
    italic: true,
};
const BOLD: FontStyle = FontStyle {
    bold: true,
    italic: false,
};

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// Load grammars off the UI thread before the first highlight.
pub fn warm_up() {
    let _ = syntaxes();
}

/// Shiki language ids and common aliases to syntect names/extensions.
fn find_syntax(lang: &str) -> Option<&'static SyntaxReference> {
    let set = syntaxes();
    let l = lang.trim().to_ascii_lowercase();
    let alias = match l.as_str() {
        "ts" | "typescript" | "mts" | "cts" => "ts",
        "tsx" => "tsx",
        "js" | "javascript" | "mjs" | "cjs" | "node" => "js",
        "jsx" => "jsx",
        "sh" | "bash" | "shell" | "zsh" | "console" | "shellsession" => "sh",
        "py" | "python" | "python3" => "py",
        "rs" | "rust" => "rs",
        "yml" | "yaml" => "yaml",
        "md" | "markdown" => "md",
        "json" | "jsonc" | "json5" => "json",
        "diff" | "patch" => "diff",
        "c++" | "cpp" => "cpp",
        "c#" | "cs" | "csharp" => "cs",
        "golang" | "go" => "go",
        "docker" | "dockerfile" => "Dockerfile",
        "html" | "xml" | "css" | "scss" | "toml" | "sql" | "java" | "kotlin" | "swift" | "rb"
        | "ruby" | "php" | "lua" | "c" | "h" | "ini" | "make" | "makefile" => l.as_str(),
        other => other,
    };
    set.find_syntax_by_token(alias)
        .or_else(|| set.find_syntax_by_extension(alias))
        .or_else(|| set.find_syntax_by_name(lang))
}

/// The token for one scope stack: the innermost scope that any rule matches wins; among the rules
/// matching that scope, the longest selector wins (TextMate specificity, simplified).
#[cfg(test)]
fn classify(stack: &ScopeStack) -> (Option<Token>, FontStyle) {
    stack
        .as_slice()
        .iter()
        .rev()
        .find_map(|scope| classify_scope(*scope))
        .unwrap_or((None, PLAIN))
}

/// The rule result for one scope, `None` when no rule matches it.
fn classify_scope(scope: Scope) -> Option<(Option<Token>, FontStyle)> {
    let name = scope.build_string();
    let mut best: Option<(usize, Option<Token>, FontStyle)> = None;
    for (selectors, token, style) in RULES {
        for sel in *selectors {
            let matches = name == *sel
                || (name.starts_with(sel) && name.as_bytes().get(sel.len()) == Some(&b'.'));
            if matches && best.is_none_or(|(len, ..)| sel.len() > len) {
                best = Some((sel.len(), *token, *style));
            }
        }
    }
    best.map(|(_, token, style)| (token, style))
}

/// Highlighted lines, shared between frames.
pub type Lines = std::sync::Arc<Vec<Vec<Span>>>;

/// Settled code blocks highlighted so far, by (language, code) hash. Bounded; oldest out first.
const CACHE_CAP: usize = 512;

#[derive(Default)]
struct Cache {
    done: std::collections::HashMap<u64, Option<Lines>>,
    order: std::collections::VecDeque<u64>,
    pending: std::collections::HashSet<u64>,
}

type Waker = Box<dyn Fn() + Send + Sync>;

fn cache() -> &'static std::sync::Mutex<Cache> {
    static CACHE: OnceLock<std::sync::Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn waker() -> &'static std::sync::Mutex<Option<Waker>> {
    static WAKER: OnceLock<std::sync::Mutex<Option<Waker>>> = OnceLock::new();
    WAKER.get_or_init(Default::default)
}

/// Called (from a highlight thread) when a queued highlight finishes; the UI redraws.
pub fn set_waker(wake: impl Fn() + Send + Sync + 'static) {
    *waker()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(wake));
}

fn key(code: &str, lang: Option<&str>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    lang.hash(&mut h);
    code.hash(&mut h);
    h.finish()
}

/// Non-blocking: the cached highlight, or `None` while it is computed on a background thread
/// (render plain meanwhile, as the web UI does until Shiki resolves). A 2,000-line file still
/// takes tens to hundreds of milliseconds, so a UI thread must never highlight inline.
pub fn highlight_async(code: &str, lang: Option<&str>) -> Option<Lines> {
    let lang = lang?;
    find_syntax(lang)?;
    let k = key(code, Some(lang));
    {
        let mut c = cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(done) = c.done.get(&k) {
            return done.clone();
        }
        if !c.pending.insert(k) {
            return None;
        }
    }
    let (code, lang) = (code.to_string(), lang.to_string());
    std::thread::Builder::new()
        .name("pc-highlight".into())
        .spawn(move || {
            let lines = highlight(&code, Some(&lang)).map(std::sync::Arc::new);
            {
                let mut c = cache()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                c.pending.remove(&k);
                c.done.insert(k, lines);
                c.order.push_back(k);
                while c.order.len() > CACHE_CAP {
                    if let Some(old) = c.order.pop_front() {
                        c.done.remove(&old);
                    }
                }
            }
            if let Some(wake) = waker()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
            {
                wake();
            }
        })
        .ok()?;
    None
}

/// Highlight `code` line by line. Returns one span list per line (`\n`-split; a trailing newline
/// does not add an empty line). `None` when the language is unknown: render plain.
///
/// Long inputs are split across threads (see `highlight_parallel`); the result is identical to
/// one sequential [`Highlighter`] pass.
pub fn highlight(code: &str, lang: Option<&str>) -> Option<Vec<Vec<Span>>> {
    let syntax = find_syntax(lang?)?;
    let body = code.strip_suffix('\n').unwrap_or(code);
    let lines: Vec<&str> = body.split('\n').collect();
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let chunks = threads
        .min(lines.len() / PARALLEL_MIN_CHUNK_LINES)
        .min(PARALLEL_MAX_THREADS);
    if chunks >= 2
        && let Some(out) = highlight_parallel(syntax, &lines, chunks)
    {
        return out;
    }
    let mut h = Highlighter::with_syntax(syntax);
    lines.iter().map(|line| h.try_line(line)).collect()
}

/// Highlights a file incrementally: holds the parser and scope state between calls, so feeding
/// a file in pieces gives exactly the one-shot [`highlight`] result (no chunk-boundary errors).
///
/// Not `Send` (Oniguruma's capture regions are raw C pointers): create and use it on one thread.
pub struct Highlighter {
    state: ParseState,
    stack: ScopeStack,
    /// Per-scope rule result (see [`classify_scope`]); scopes repeat constantly.
    memo: HashMap<Scope, Option<(Option<Token>, FontStyle)>>,
    /// The current line plus `\n`, reused (the grammars are loaded with newlines).
    buf: String,
    failed: bool,
}

impl Highlighter {
    /// `None` when the language is unknown (render plain).
    pub fn new(lang: &str) -> Option<Self> {
        find_syntax(lang).map(Self::with_syntax)
    }

    fn with_syntax(syntax: &SyntaxReference) -> Self {
        Self {
            state: ParseState::new(syntax),
            stack: ScopeStack::new(),
            memo: HashMap::new(),
            buf: String::new(),
            failed: false,
        }
    }

    /// The next lines of the file, each without its `\n`.
    pub fn lines<'a>(&mut self, lines: impl IntoIterator<Item = &'a str>) -> Vec<Vec<Span>> {
        lines.into_iter().map(|line| self.line(line)).collect()
    }

    /// The next line of the file, without its `\n`. After a grammar error (where [`highlight`]
    /// returns `None`) this and every later line are plain.
    pub fn line(&mut self, line: &str) -> Vec<Span> {
        if !self.failed
            && let Some(spans) = self.try_line(line)
        {
            return spans;
        }
        if line.is_empty() {
            return Vec::new();
        }
        vec![Span {
            range: 0..line.len(),
            token: Token::Foreground,
            style: PLAIN,
        }]
    }

    /// Whether a grammar error stopped highlighting (later lines are plain).
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The next line, `None` on a grammar error (which also marks the highlighter failed).
    fn try_line(&mut self, line: &str) -> Option<Vec<Span>> {
        let spans = self.parse(line);
        self.failed |= spans.is_none();
        spans
    }

    fn parse(&mut self, line: &str) -> Option<Vec<Span>> {
        self.buf.clear();
        self.buf.push_str(line);
        self.buf.push('\n');
        let ops = self.state.parse_line(&self.buf, syntaxes()).ok()?;
        let mut spans: Vec<Span> = Vec::new();
        let mut pos = 0;
        for (at, op) in ops {
            self.push(&mut spans, pos..at, line.len());
            pos = at;
            self.stack.apply(&op).ok()?;
        }
        self.push(&mut spans, pos..self.buf.len(), line.len());
        Some(spans)
    }

    fn push(&mut self, spans: &mut Vec<Span>, range: Range<usize>, len: usize) {
        let range = range.start.min(len)..range.end.min(len);
        if range.is_empty() {
            return;
        }
        let (token, style) = self.classify();
        let token = token.unwrap_or(Token::Foreground);
        if let Some(last) = spans.last_mut()
            && last.token == token
            && last.style == style
            && last.range.end == range.start
        {
            last.range.end = range.end;
            return;
        }
        spans.push(Span {
            range,
            token,
            style,
        });
    }

    /// [`classify`] over the current stack, memoised per scope.
    fn classify(&mut self) -> (Option<Token>, FontStyle) {
        for scope in self.stack.as_slice().iter().rev() {
            let hit = *self
                .memo
                .entry(*scope)
                .or_insert_with(|| classify_scope(*scope));
            if let Some(hit) = hit {
                return hit;
            }
        }
        (None, PLAIN)
    }

    /// A `Send` stand-in for the parser state, for comparing states across threads: equal
    /// signatures mean equal states. `None` when the state holds a regex capture region (a
    /// heredoc or raw-string terminator): those never compare equal, so speculation skips them.
    fn signature(&self) -> Option<String> {
        let sig = format!("{:?}", self.state);
        (!sig.contains("captures: Some")).then_some(sig)
    }
}

/// Inputs are split into at most this many chunks.
const PARALLEL_MAX_THREADS: usize = 8;
/// Each parallel chunk has at least this many lines, so ordinary blocks stay on one thread.
const PARALLEL_MIN_CHUNK_LINES: usize = 256;

/// Lines where a speculative pass may start or meet the true state: unindented code (a top-level
/// item, attribute or comment), where a fresh parser is most likely in the true state. Only a
/// performance hint; correctness never depends on it.
fn is_seam(line: &str) -> bool {
    line.as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'#' | b'@' | b'/' | b'['))
}

/// Chunk start lines: about `lines / chunks` apart, each moved down to the next seam. A stretch
/// with no seam (one long indented body) joins the chunk before it.
fn chunk_starts(lines: &[&str], chunks: usize) -> Vec<usize> {
    let size = lines.len().div_ceil(chunks);
    let mut starts = vec![0];
    for k in 1..chunks {
        let from = (k * size).max(starts[starts.len() - 1] + PARALLEL_MIN_CHUNK_LINES / 2);
        let to = ((k + 1) * size).min(lines.len());
        if let Some(i) = (from..to).find(|&i| is_seam(lines[i])) {
            starts.push(i);
        }
    }
    starts
}

/// A speculative pass's parser state before seam lines (not before its first line, which is the
/// fresh state), keyed by line index within the chunk. Empty when the pass failed.
struct Checkpoints(HashMap<usize, (String, ScopeStack)>);

impl Checkpoints {
    /// Whether `h` is in the state the pass had before line `i`.
    fn matches(&self, i: usize, h: &Highlighter) -> bool {
        self.0
            .get(&i)
            .is_some_and(|(sig, stack)| *stack == h.stack && h.signature().as_ref() == Some(sig))
    }
}

enum ToCoordinator {
    Speculated {
        chunk: usize,
        lines: Vec<Vec<Span>>,
        checkpoints: Arc<Checkpoints>,
    },
    /// Lines highlighted from the true state, from the start of the chunk after the sender's up
    /// to `converged` (chunk index), where the true state met that chunk's speculative state, or
    /// to the end. `None` lines: a grammar error.
    CaughtUp {
        lines: Option<Vec<Vec<Span>>>,
        converged: Option<usize>,
    },
}

/// Exact speculative split. Every chunk is highlighted in parallel from a fresh state,
/// checkpointing the state before seam lines. Chunk 0's result is true. Then the thread holding
/// the true state (chunk 0's, at first) continues into the following chunks line by line until
/// its state equals a checkpoint of the same line; the parser is deterministic in its state and
/// the line, so from there the speculative lines are what a sequential pass produces, and the
/// thread that speculated that chunk now holds the true state for the next catch-up. A chunk that
/// never converges is caught up in full, so the result always equals a sequential pass and the
/// worst case costs about one. Parser state never crosses threads (it is not `Send` with
/// Oniguruma); only signatures do. Outer `None`: no useful split or a thread could not start;
/// highlight sequentially.
fn highlight_parallel(
    syntax: &'static SyntaxReference,
    lines: &[&str],
    chunks: usize,
) -> Option<Option<Vec<Vec<Span>>>> {
    use std::sync::mpsc;
    let starts = chunk_starts(lines, chunks);
    if starts.len() < 2 {
        return None;
    }
    let parts: Vec<&[&str]> = starts
        .iter()
        .zip(starts[1..].iter().chain([&lines.len()]))
        .map(|(&a, &b)| &lines[a..b])
        .collect();
    std::thread::scope(|scope| {
        let (to_main, from_workers) = mpsc::channel::<ToCoordinator>();
        let mut commands = Vec::new();
        for chunk in 0..parts.len() {
            let (command, inbox) = mpsc::channel::<Vec<Arc<Checkpoints>>>();
            let to_main = to_main.clone();
            let parts = &parts;
            let spawned = std::thread::Builder::new()
                .name("pc-highlight".into())
                .spawn_scoped(scope, move || {
                    worker(syntax, chunk, parts, &to_main, &inbox);
                });
            if spawned.is_err() {
                // Dropping `commands` releases the started workers.
                return None;
            }
            commands.push(command);
        }
        drop(to_main);
        let mut out: Vec<Vec<Span>> = vec![Vec::new(); lines.len()];
        let mut checkpoints: Vec<Option<Arc<Checkpoints>>> = vec![None; parts.len()];
        for _ in 0..parts.len() {
            let Ok(ToCoordinator::Speculated {
                chunk,
                lines: spec,
                checkpoints: c,
            }) = from_workers.recv()
            else {
                return None;
            };
            for (slot, spans) in out[starts[chunk]..].iter_mut().zip(spec) {
                *slot = spans;
            }
            checkpoints[chunk] = Some(c);
        }
        let checkpoints: Vec<Arc<Checkpoints>> = checkpoints.into_iter().collect::<Option<_>>()?;
        let mut holder = 0;
        while holder + 1 < parts.len() {
            commands[holder]
                .send(checkpoints[holder + 1..].to_vec())
                .ok()?;
            let Ok(ToCoordinator::CaughtUp { lines, converged }) = from_workers.recv() else {
                return None;
            };
            let Some(caught_up) = lines else {
                return Some(None);
            };
            for (slot, spans) in out[starts[holder + 1]..].iter_mut().zip(caught_up) {
                *slot = spans;
            }
            match converged {
                Some(chunk) => {
                    #[cfg(test)]
                    CONVERGED.with(|c| c.set(c.get() + 1));
                    holder = chunk;
                }
                None => break,
            }
        }
        drop(commands);
        Some(Some(out))
    })
}

#[cfg(test)]
thread_local! {
    /// Chunks whose speculative lines were taken, on this (the coordinating) thread.
    static CONVERGED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One chunk's thread: speculate over `parts[chunk]`, report, then catch up into later chunks
/// when told this thread holds the true state.
fn worker(
    syntax: &SyntaxReference,
    chunk: usize,
    parts: &[&[&str]],
    to_main: &std::sync::mpsc::Sender<ToCoordinator>,
    inbox: &std::sync::mpsc::Receiver<Vec<Arc<Checkpoints>>>,
) {
    let part = parts[chunk];
    let mut h = Highlighter::with_syntax(syntax);
    let mut lines = Vec::with_capacity(part.len());
    let mut checkpoints = HashMap::new();
    for (i, line) in part.iter().enumerate() {
        if chunk > 0
            && i > 0
            && is_seam(line)
            && let Some(sig) = h.signature()
        {
            checkpoints.insert(i, (sig, h.stack.clone()));
        }
        lines.push(h.try_line(line));
        if h.failed {
            break;
        }
    }
    if h.failed {
        // Never converge into a chunk whose speculation stopped early. If this is chunk 0 (the
        // true pass), its catch-up below reports the error.
        checkpoints.clear();
    }
    let lines: Vec<Vec<Span>> = lines.into_iter().map(Option::unwrap_or_default).collect();
    let sent = to_main.send(ToCoordinator::Speculated {
        chunk,
        lines,
        checkpoints: Arc::new(Checkpoints(checkpoints)),
    });
    if sent.is_err() {
        return;
    }
    let Ok(later) = inbox.recv() else {
        return;
    };
    let mut caught_up = Some(Vec::new());
    let mut converged = None;
    'chunks: for (offset, (part, cp)) in parts[chunk + 1..].iter().zip(&later).enumerate() {
        for (i, line) in part.iter().enumerate() {
            if h.failed {
                caught_up = None;
                break 'chunks;
            }
            if cp.matches(i, &h) {
                converged = Some(chunk + 1 + offset);
                break 'chunks;
            }
            let spans = h.try_line(line);
            if let (Some(out), Some(spans)) = (&mut caught_up, spans) {
                out.push(spans);
            }
        }
    }
    if h.failed {
        caught_up = None;
    }
    let _ = to_main.send(ToCoordinator::CaughtUp {
        lines: caught_up,
        converged,
    });
}

/// Scope helper for tests.
#[allow(dead_code)]
fn scope(s: &str) -> Scope {
    Scope::new(s).expect("scope")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(code: &str, lang: &str) -> Vec<(String, Token)> {
        let lines = highlight(code, Some(lang)).expect("known language");
        code.split('\n')
            .zip(lines)
            .flat_map(|(line, spans)| {
                spans
                    .into_iter()
                    .map(|s| (line[s.range].to_string(), s.token))
                    .collect::<Vec<_>>()
            })
            .filter(|(t, _)| !t.trim().is_empty())
            .collect()
    }

    #[test]
    fn typescript_matches_the_reference_colours() {
        // From the dark reference capture: keywords and the function name in the keyword/
        // function colour, `Promise`/`T` as types, `5` as a number.
        let t = tokens(
            "export async function withBackoff<T>(fn: () => Promise<T>, { retries = 5 }) {}",
            "ts",
        );
        let find = |s: &str| t.iter().find(|(x, _)| x == s).map(|(_, k)| *k);
        assert_eq!(find("export"), Some(Token::Keyword));
        assert_eq!(find("async"), Some(Token::Keyword));
        assert_eq!(find("function"), Some(Token::Keyword));
        assert_eq!(find("withBackoff"), Some(Token::Function));
        assert_eq!(find("Promise"), Some(Token::Type));
        assert_eq!(find("5"), Some(Token::Number));
    }

    #[test]
    fn comments_are_italic_and_unknown_languages_are_plain() {
        let lines = highlight("// note\nx = 1", Some("js")).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0][0].token, Token::Comment);
        assert!(lines[0][0].style.italic);
        assert!(highlight("x", Some("no-such-lang")).is_none());
        assert!(highlight("x", None).is_none());
    }

    #[test]
    fn shell_commands_arguments_and_options() {
        let line = &highlight("bun test billing --watch\n", Some("bash")).expect("bash")[0];
        let at = |text: &str| {
            let i = "bun test billing --watch".find(text).expect("text");
            line.iter().find(|s| s.range.contains(&i)).map(|s| s.token)
        };
        assert_eq!(at("bun"), Some(Token::Function));
        assert_eq!(at("billing"), Some(Token::String));
        assert_eq!(at("watch"), Some(Token::Number));
    }

    #[test]
    fn classify_prefers_innermost_and_longest() {
        let mut stack = ScopeStack::new();
        stack.push(scope("source.ts"));
        stack.push(scope("keyword.operator.arithmetic.ts"));
        assert_eq!(classify(&stack).0, Some(Token::Operator));
    }

    #[test]
    fn grammar_set_is_the_fancy_dump_on_oniguruma() {
        // The engine is Oniguruma, but the grammars are two-face's fancy-regex dump (see
        // Cargo.toml): the onig dump's Babel grammar would take over `.js`.
        assert!(
            syntaxes()
                .find_syntax_by_name("JavaScript (Babel)")
                .is_none()
        );
        assert_eq!(
            find_syntax("js").map(|s| s.name.as_str()),
            Some("JavaScript")
        );
    }

    fn sequential(code: &str, lang: &str) -> Vec<Vec<Span>> {
        Highlighter::new(lang)
            .expect("known")
            .lines(code.strip_suffix('\n').unwrap_or(code).split('\n'))
    }

    #[test]
    fn parallel_split_converges_and_matches_sequential() {
        // Top-level items: the speculative chunks meet the true state and are taken.
        let item = "/// Doc.\npub fn f(x: u32) -> u32 {\n    let s = \"a\";\n    x + 1\n}\n\n";
        let code = item.repeat(400);
        let before = CONVERGED.with(std::cell::Cell::get);
        let parallel = highlight_parallel(
            find_syntax("rust").unwrap(),
            &code.lines().collect::<Vec<_>>(),
            4,
        )
        .expect("split")
        .expect("highlighted");
        assert!(
            CONVERGED.with(std::cell::Cell::get) > before,
            "no chunk converged"
        );
        assert_eq!(parallel, sequential(&code, "rust"));
    }

    #[test]
    fn parallel_split_never_converging_inside_a_comment_matches_sequential() {
        // One block comment spans every seam to the end: no speculative chunk is right, all are
        // caught up.
        let code = format!("/*\n{}*/\n", "fn not_code() {}\n".repeat(2_000));
        let before = CONVERGED.with(std::cell::Cell::get);
        let parallel = highlight_parallel(
            find_syntax("rust").unwrap(),
            &code.lines().collect::<Vec<_>>(),
            4,
        )
        .expect("split")
        .expect("highlighted");
        assert_eq!(CONVERGED.with(std::cell::Cell::get), before);
        assert_eq!(parallel, sequential(&code, "rust"));
        assert_eq!(parallel[1][0].token, Token::Comment);
    }

    #[test]
    fn chunk_starts_land_on_unindented_lines() {
        let mut lines = vec!["fn a() {"];
        lines.extend(std::iter::repeat_n("    body();", 1_000));
        lines.push("}");
        lines.push("fn b() {}");
        lines.extend(std::iter::repeat_n("    more();", 1_000));
        let starts = chunk_starts(&lines, 4);
        assert_eq!(starts, vec![0, 1_002]);
        assert!(starts.iter().all(|&i| i == 0 || is_seam(lines[i])));
    }
}
