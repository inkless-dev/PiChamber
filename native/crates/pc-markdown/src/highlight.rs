//! Code-block highlighting: syntect grammars (plus two-face's extra syntaxes such as TypeScript),
//! with scopes mapped to the `--md-syntax-*` tokens by the rules of the web UI's static Shiki
//! theme `pichamber-md` (`markdownShikiThemeDefinition.ts`). Colours are resolved by the caller
//! from the active theme, so a theme switch never re-tokenizes.

use std::ops::Range;
use std::sync::OnceLock;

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
fn classify(stack: &ScopeStack) -> (Option<Token>, FontStyle) {
    for scope in stack.as_slice().iter().rev() {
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
        if let Some((_, token, style)) = best {
            return (token, style);
        }
    }
    (None, PLAIN)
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
/// (render plain meanwhile, as the web UI does until Shiki resolves). syntect costs about 1 ms
/// per line, so a UI thread must never highlight inline.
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
pub fn highlight(code: &str, lang: Option<&str>) -> Option<Vec<Vec<Span>>> {
    let syntax = find_syntax(lang?)?;
    let set = syntaxes();
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut out = Vec::new();
    let body = code.strip_suffix('\n').unwrap_or(code);
    for line in body.split('\n') {
        let with_nl = format!("{line}\n");
        let ops = state.parse_line(&with_nl, set).ok()?;
        let mut spans: Vec<Span> = Vec::new();
        let mut pos = 0;
        let mut push = |range: Range<usize>, stack: &ScopeStack| {
            let range = range.start.min(line.len())..range.end.min(line.len());
            if range.is_empty() {
                return;
            }
            let (token, style) = classify(stack);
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
        };
        for (at, op) in ops {
            push(pos..at, &stack);
            pos = at;
            stack.apply(&op).ok()?;
        }
        push(pos..with_nl.len(), &stack);
        out.push(spans);
    }
    Some(out)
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
}
