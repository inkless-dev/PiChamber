//! Viewer classification: how a path and its text open. Ported from
//! `lib/fileTypes.ts` (language ids, image/PDF/SVG/binary rules,
//! `looksLikeBinaryText`), `filesViewModel.ts` (line endings, view limit,
//! preview kinds) and `loadFileDocument.ts`, with their unit tests.
//!
//! Language ids are the highlighter ids React passes to its editor
//! (`getLanguageFromExtension`); note several map to a related grammar
//! (`jsonc` -> `json`, `vue` -> `html`).

/// `MAX_VIEW_CHARS`: text longer than this (UTF-16 code units, as JS
/// `length`) is shown truncated and cannot be edited.
pub const MAX_VIEW_CHARS: usize = 200_000;
/// Appended to a truncated draft.
pub const TRUNCATION_NOTICE: &str = "\n\n… truncated …";

/// `content.length` in JS: UTF-16 code units.
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

// ------------------------------------------------------------ line endings

/// `FileLineEnding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }
}

/// `detectFileLineEnding`: CRLF only when it strictly outnumbers bare LF.
pub fn detect_line_ending(content: &str) -> LineEnding {
    let bytes = content.as_bytes();
    let (mut crlf, mut lf) = (0usize, 0usize);
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'\n' {
            continue;
        }
        if i > 0 && bytes[i - 1] == b'\r' {
            crlf += 1;
        } else {
            lf += 1;
        }
    }
    if crlf > lf {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    }
}

/// `normalizeEditorLineEndings`: CRLF and lone CR become LF.
pub fn normalize_line_endings(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

/// `serializeEditorContent`: the bytes written back for a draft.
pub fn serialize_editor_content(content: &str, ending: LineEnding) -> String {
    let normalized = normalize_line_endings(content);
    match ending {
        LineEnding::CrLf => normalized.replace('\n', "\r\n"),
        LineEnding::Lf => normalized,
    }
}

/// The draft shown for loaded content: truncated past [`MAX_VIEW_CHARS`].
pub fn display_content(content: &str) -> String {
    if js_len(content) <= MAX_VIEW_CHARS {
        return content.to_owned();
    }
    let mut units = 0usize;
    let mut end = content.len();
    for (index, c) in content.char_indices() {
        units += c.len_utf16();
        if units > MAX_VIEW_CHARS {
            end = index;
            break;
        }
    }
    format!("{}{TRUNCATION_NOTICE}", &content[..end])
}

// ---------------------------------------------------------------- extensions

/// `path.toLowerCase().split('.').pop()`: the text after the last `.`, or
/// the whole path when it has none (so `md` itself reads as `md`).
fn last_dot_segment(path: &str) -> String {
    path.rsplit('.').next().unwrap_or("").to_lowercase()
}

/// `getFileExtension`: lowercased extension of the last path segment; empty
/// for dotfiles, trailing dots and no dot.
pub fn file_extension(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match base.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < base.len() => base[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

const IMAGE_EXTENSIONS: [&str; 9] = [
    "png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "bmp", "avif",
];

/// `isImageFile` (includes SVG).
pub fn is_image_file(path: &str) -> bool {
    IMAGE_EXTENSIONS.contains(&last_dot_segment(path).as_str())
}

/// `isPdfFile`.
pub fn is_pdf_file(path: &str) -> bool {
    last_dot_segment(path) == "pdf"
}

/// `isSvgFile`.
pub fn is_svg_file(path: &str) -> bool {
    path.to_lowercase().ends_with(".svg")
}

/// `isDrawioFile`.
pub fn is_drawio_file(path: &str) -> bool {
    matches!(last_dot_segment(path).as_str(), "drawio" | "dio")
}

/// `isMarkdownFile`.
pub fn is_markdown_file(path: &str) -> bool {
    !path.is_empty() && matches!(last_dot_segment(path).as_str(), "md" | "markdown")
}

/// `isJsonFile`.
pub fn is_json_file(path: &str) -> bool {
    !path.is_empty()
        && matches!(
            last_dot_segment(path).as_str(),
            "json" | "jsonc" | "json5" | "geojson"
        )
}

/// `isHtmlFile`.
pub fn is_html_file(path: &str) -> bool {
    !path.is_empty() && matches!(last_dot_segment(path).as_str(), "html" | "htm")
}

/// Known non-text extensions that must not be opened or saved as text.
const BINARY_EXTENSIONS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "zip", "rar", "7z",
    "gz", "tgz", "tar", "bz2", "xz", "jar", "war", "apk", "dmg", "iso", "deb", "rpm", "msi", "png",
    "jpg", "jpeg", "gif", "webp", "ico", "bmp", "avif", "mp3", "mp4", "m4a", "aac", "flac", "ogg",
    "wav", "wma", "avi", "mov", "mkv", "webm", "wmv", "ttf", "otf", "woff", "woff2", "eot", "exe",
    "dll", "so", "dylib", "bin", "class", "o", "a", "lib", "wasm", "node", "sqlite", "sqlite3",
    "db", "dat", "parquet", "feather", "pickle", "pyc", "pyo", "lockb",
];

/// `isBinaryFile`: known binary extensions (images and PDF included); SVG
/// is text.
pub fn is_binary_file(path: &str) -> bool {
    if is_svg_file(path) {
        return false;
    }
    BINARY_EXTENSIONS.contains(&file_extension(path).as_str())
}

/// `getImageMimeType` (unknown extensions answer `image/png`).
pub fn image_mime_type(path: &str) -> &'static str {
    match last_dot_segment(path).as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        _ => "image/png",
    }
}

/// `looksLikeBinaryText`: defense in depth for text that is really binary
/// (NUL, PDF/ZIP magic, or over 10% control or replacement characters in
/// the first 8192 UTF-16 units).
pub fn looks_like_binary_text(content: &str) -> bool {
    if content.is_empty() {
        return false;
    }
    let sample: Vec<u16> = content.encode_utf16().take(8192).collect();
    if sample.contains(&0) {
        return true;
    }
    let starts = |prefix: &str| {
        let units: Vec<u16> = prefix.encode_utf16().collect();
        sample.starts_with(&units)
    };
    if starts("%PDF") || starts("PK\u{3}\u{4}") || starts("PK\u{5}\u{6}") || starts("PK\u{7}\u{8}")
    {
        return true;
    }
    let suspicious = sample
        .iter()
        .filter(|&&c| c == 0xFFFD || c < 9 || (c > 13 && c < 32) || c == 127)
        .count();
    !sample.is_empty() && suspicious as f64 / sample.len() as f64 > 0.1
}

// ------------------------------------------------------------------ language

/// `getLanguageFromExtension`: the highlighter language id for a path, or
/// `None` for plain text. Special file names win over extensions.
pub fn language_from_path(path: &str) -> Option<&'static str> {
    let filename = path.rsplit('/').next().unwrap_or("").to_lowercase();
    let by_name = match filename.as_str() {
        "dockerfile" => "dockerfile",
        "makefile" | "gnumakefile" => "makefile",
        "cmakelists.txt" => "cmake",
        "gemfile" | "rakefile" | "podfile" | "vagrantfile" | "guardfile" | "brewfile"
        | "fastfile" | "appfile" | "matchfile" | "pluginfile" | "scanfile" | "snapfile"
        | "gemfile.lock" => "ruby",
        ".gitignore" | ".gitattributes" | ".browserslistrc" | "codeowners" | "bun.lockb" => "text",
        ".gitmodules" | ".editorconfig" | ".npmrc" => "ini",
        ".yarnrc" | "procfile" | "yarn.lock" | "pnpm-lock.yaml" | "pubspec.lock" => "yaml",
        ".prettierrc" | ".eslintrc" | ".babelrc" | "package-lock.json" | "composer.lock"
        | "packages.lock.json" | "bun.lock" => "json",
        "tsconfig.json" | "jsconfig.json" => "jsonc",
        ".env" | ".env.local" | ".env.development" | ".env.production" | ".env.test" => "bash",
        "cargo.lock" | "poetry.lock" => "toml",
        _ => "",
    };
    if !by_name.is_empty() {
        return Some(by_name);
    }
    let by_ext = match last_dot_segment(path).as_str() {
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "html" | "htm" | "xhtml" | "vue" | "svelte" | "astro" | "ejs" | "eex" | "heex" | "leex" => {
            "html"
        }
        "hbs" | "handlebars" | "mustache" => "handlebars",
        "njk" | "nunjucks" | "twig" => "twig",
        "liquid" => "liquid",
        "css" | "pcss" | "postcss" => "css",
        "scss" => "scss",
        "sass" => "sass",
        "less" => "less",
        "styl" | "stylus" => "stylus",
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" => "json",
        "yaml" | "yml" | "kubeconfig" | "ansible" => "yaml",
        "toml" => "toml",
        "xml" | "xsl" | "xslt" | "xsd" | "dtd" | "plist" | "svg" | "rss" | "atom" | "xaml"
        | "csproj" | "vbproj" | "fsproj" | "props" | "targets" | "nuspec" | "resx" => "xml",
        "ini" | "cfg" | "conf" | "config" => "ini",
        "properties" => "properties",
        "env" | "sh" | "bash" | "zsh" | "fish" | "ksh" | "csh" | "tcsh" => "bash",
        "csv" | "tsv" | "sum" | "dockerignore" | "rst" | "org" | "txt" | "text" | "rtf" => "text",
        "py" | "pyw" | "pyx" | "pxd" | "pxi" | "pyi" | "gyp" | "gypi" | "bzl" => "python",
        "rb" | "rake" | "gemspec" | "ru" | "podspec" | "thor" | "jbuilder" | "rabl" | "builder" => {
            "ruby"
        }
        "erb" => "erb",
        "php" | "phtml" | "php3" | "php4" | "php5" | "php7" | "phps" | "inc" => "php",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "scala" | "sc" => "scala",
        "groovy" | "gradle" | "gvy" | "gy" | "gsh" => "groovy",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hxx" | "hh" | "h++" | "ino" => "cpp",
        "m" | "mm" => "objectivec",
        "cs" | "csx" | "cake" => "csharp",
        "fs" | "fsx" | "fsi" => "fsharp",
        "vb" => "vbnet",
        "go" | "mod" => "go",
        "rs" => "rust",
        "swift" => "swift",
        "dart" => "dart",
        "lua" => "lua",
        "pl" | "pm" | "pod" | "t" => "perl",
        "r" | "rnw" => "r",
        "rmd" | "md" | "mdx" | "markdown" | "mdown" | "mkd" => "markdown",
        "jl" => "julia",
        "hs" | "lhs" => "haskell",
        "ex" | "exs" => "elixir",
        "erl" | "hrl" => "erlang",
        "clj" | "cljs" | "cljc" | "edn" => "clojure",
        "lisp" | "cl" | "el" => "lisp",
        "scm" | "ss" | "rkt" => "scheme",
        "ml" | "mli" => "ocaml",
        "re" | "rei" => "reason",
        "nim" | "nims" | "nimble" => "nim",
        "zig" => "zig",
        "v" | "vsh" => "v",
        "cr" => "crystal",
        "d" | "di" => "d",
        "ps1" | "psm1" | "psd1" => "powershell",
        "bat" | "cmd" => "batch",
        "sql" | "psql" | "plsql" | "mysql" | "pgsql" | "sqlite" => "sql",
        "graphql" | "gql" => "graphql",
        "sol" => "solidity",
        "asm" | "s" => "nasm",
        "nix" => "nix",
        "tf" | "tfvars" | "hcl" => "hcl",
        "pp" => "puppet",
        "tex" | "latex" | "sty" | "cls" => "latex",
        "bib" | "bst" => "bibtex",
        "adoc" | "asciidoc" => "asciidoc",
        "vim" | "vimrc" => "vim",
        "mk" => "makefile",
        "cmake" => "cmake",
        "diff" | "patch" => "diff",
        "prisma" => "prisma",
        "proto" => "protobuf",
        "thrift" => "thrift",
        "wat" | "wast" => "wasm",
        "glsl" | "vert" | "frag" | "geom" | "comp" | "shader" => "glsl",
        "hlsl" | "fx" => "hlsl",
        "cg" => "cg",
        "htaccess" => "apacheconf",
        "nginx" => "nginx",
        _ => "",
    };
    (!by_ext.is_empty()).then_some(by_ext)
}

// ------------------------------------------------------------------ viewers

/// How a path opens, decided from the name alone (before any read).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// Raster image: fetched as bytes via `fs_raw`, never as text.
    Image,
    /// SVG: read as text (editable) and previewed as an image.
    Svg,
    /// PDF: fetched as bytes via `fs_raw`.
    Pdf,
    /// Known binary format: placeholder card, never read as text.
    Binary,
    /// Everything else: read as text.
    Text,
}

/// The `isImage`/`isPdf`/`isBinary` split of `loadFileDocument` and
/// `FilesView`.
pub fn classify_path(path: &str) -> PathKind {
    if is_image_file(path) {
        return if is_svg_file(path) {
            PathKind::Svg
        } else {
            PathKind::Image
        };
    }
    if is_pdf_file(path) {
        return PathKind::Pdf;
    }
    if is_binary_file(path) {
        return PathKind::Binary;
    }
    PathKind::Text
}

/// The extra preview a text file offers next to its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPreview {
    None,
    Markdown,
    Json,
    Html,
    Drawio,
    Svg,
}

/// Which preview toggle (`isMarkdown`, `isJson`, `isHtml`, `isDrawio`,
/// SVG image) a text path has.
pub fn text_preview(path: &str) -> TextPreview {
    if is_svg_file(path) {
        TextPreview::Svg
    } else if is_markdown_file(path) {
        TextPreview::Markdown
    } else if is_json_file(path) {
        TextPreview::Json
    } else if is_html_file(path) {
        TextPreview::Html
    } else if is_drawio_file(path) {
        TextPreview::Drawio
    } else {
        TextPreview::None
    }
}

/// `canEdit` of `FilesView`: writable, inside the workspace, not binary or
/// image, and not over the view limit. `content_len` is the loaded
/// content's [`js_len`].
pub fn can_edit(
    path: &str,
    detected_binary: bool,
    content_len: usize,
    outside_workspace: bool,
) -> bool {
    !outside_workspace
        && !detected_binary
        && !is_binary_file(path)
        && !is_image_file(path)
        && content_len <= MAX_VIEW_CHARS
}

/// What to do for a path before reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadPlan {
    /// Fetch bytes via `fs_raw` and decode as an image.
    Image,
    /// Fetch bytes via `fs_raw` (or hand the path to a PDF viewer).
    Pdf,
    /// Show the binary placeholder without reading.
    Binary,
    /// Read text with `fs_read`, then [`finish_text_load`].
    ReadText,
}

/// The pre-read half of `loadFileDocument`. SVG is read as text.
pub fn plan_load(path: &str) -> LoadPlan {
    match classify_path(path) {
        PathKind::Image => LoadPlan::Image,
        PathKind::Pdf => LoadPlan::Pdf,
        PathKind::Binary => LoadPlan::Binary,
        PathKind::Svg | PathKind::Text => LoadPlan::ReadText,
    }
}

/// The post-read half of `loadFileDocument`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextLoad {
    /// Content sniffing says binary: placeholder, `detected_from_content`.
    Binary,
    Text {
        /// Complete, line endings normalized to LF.
        content: String,
        /// What the editor shows (truncated past [`MAX_VIEW_CHARS`]).
        draft: String,
        /// The file's own ending, restored on save.
        line_ending: LineEnding,
    },
}

/// Classify and normalize text that was read.
pub fn finish_text_load(raw: &str) -> TextLoad {
    if looks_like_binary_text(raw) {
        return TextLoad::Binary;
    }
    let content = normalize_line_endings(raw);
    let draft = display_content(&content);
    TextLoad::Text {
        content,
        draft,
        line_ending: detect_line_ending(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_binary_extensions() {
        assert!(is_binary_file("/repo/docs/report.pdf"));
        assert!(is_binary_file("/repo/sheet.XLSX"));
        assert!(is_binary_file("archive.zip"));
        assert!(is_binary_file("photo.png"));
        assert!(is_binary_file("notes.docx"));
        assert!(is_pdf_file("report.pdf"));
        assert!(is_image_file("photo.png"));
    }

    #[test]
    fn keeps_text_and_svg_editable() {
        assert!(!is_binary_file("/repo/README.md"));
        assert!(!is_binary_file("/repo/src/main.ts"));
        assert!(!is_binary_file("/repo/icon.svg"));
        assert!(is_svg_file("/repo/icon.svg"));
        assert!(!is_binary_file("/repo/.env"));
    }

    #[test]
    fn file_extension_ignores_leading_dots_and_separators() {
        assert_eq!(file_extension("/a/b/c.PDF"), "pdf");
        assert_eq!(file_extension(".gitignore"), "");
        assert_eq!(file_extension("Makefile"), "");
        assert_eq!(file_extension("a\\b\\c.Txt"), "txt");
        assert_eq!(file_extension("trailing."), "");
    }

    #[test]
    fn binary_text_sniffing() {
        assert!(looks_like_binary_text("hello\0world"));
        assert!(looks_like_binary_text("%PDF-1.7\nstream\n..."));
        assert!(looks_like_binary_text(&format!(
            "PK\u{3}\u{4}{}",
            "x".repeat(20)
        )));
        assert!(looks_like_binary_text(&format!(
            "{}{}",
            "\u{FFFD}".repeat(40),
            "a".repeat(40)
        )));
        assert!(!looks_like_binary_text("plain text file\nwith newlines\n"));
        assert!(!looks_like_binary_text(""));
        // Tabs, CR and form feeds are not suspicious.
        assert!(!looks_like_binary_text("a\tb\r\nc\u{c}d"));
    }

    #[test]
    fn line_endings_round_trip() {
        assert_eq!(detect_line_ending("one\r\ntwo\r\n"), LineEnding::CrLf);
        assert_eq!(detect_line_ending("one\ntwo\r\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending(""), LineEnding::Lf);
        assert_eq!(
            serialize_editor_content("one\ntwo\n", LineEnding::CrLf),
            "one\r\ntwo\r\n"
        );
        assert_eq!(
            serialize_editor_content("one\r\ntwo\r\n", LineEnding::CrLf),
            "one\r\ntwo\r\n"
        );
        assert_eq!(
            serialize_editor_content("one\ntwo\n", LineEnding::Lf),
            "one\ntwo\n"
        );
        assert_eq!(normalize_line_endings("a\rb\r\nc"), "a\nb\nc");
    }

    #[test]
    fn load_plan_never_reads_binary_assets() {
        assert_eq!(plan_load("/tmp/image.png"), LoadPlan::Image);
        assert_eq!(plan_load("/tmp/report.pdf"), LoadPlan::Pdf);
        assert_eq!(plan_load("/tmp/archive.zip"), LoadPlan::Binary);
        assert_eq!(plan_load("/tmp/icon.svg"), LoadPlan::ReadText);
        assert_eq!(plan_load("/tmp/readme.md"), LoadPlan::ReadText);
        assert_eq!(classify_path("/tmp/icon.svg"), PathKind::Svg);
    }

    #[test]
    fn finish_text_load_normalizes_and_retains_ending() {
        assert_eq!(
            finish_text_load("one\r\ntwo\r\n"),
            TextLoad::Text {
                content: "one\ntwo\n".into(),
                draft: "one\ntwo\n".into(),
                line_ending: LineEnding::CrLf,
            }
        );
        assert_eq!(finish_text_load("prefix\0suffix"), TextLoad::Binary);
    }

    #[test]
    fn truncates_the_draft_but_keeps_complete_content() {
        let raw = "x".repeat(MAX_VIEW_CHARS + 1);
        let TextLoad::Text { content, draft, .. } = finish_text_load(&raw) else {
            panic!("expected text");
        };
        assert_eq!(content.len(), MAX_VIEW_CHARS + 1);
        assert_eq!(
            draft,
            format!("{}{}", "x".repeat(MAX_VIEW_CHARS), TRUNCATION_NOTICE)
        );
        assert_eq!(display_content("short"), "short");
        // Counts UTF-16 units, never splits a character.
        let astral = "😀".repeat(MAX_VIEW_CHARS / 2 + 1);
        let shown = display_content(&astral);
        assert!(shown.ends_with(TRUNCATION_NOTICE));
        assert_eq!(shown.matches('😀').count(), MAX_VIEW_CHARS / 2);
    }

    #[test]
    fn edit_and_preview_rules() {
        assert!(can_edit("/r/a.ts", false, 10, false));
        assert!(!can_edit("/r/a.ts", true, 10, false));
        assert!(!can_edit("/r/a.zip", false, 10, false));
        assert!(
            !can_edit("/r/a.svg", false, 10, false),
            "svg stays on the preview path"
        );
        assert!(!can_edit("/r/a.ts", false, MAX_VIEW_CHARS + 1, false));
        assert!(!can_edit("/r/a.ts", false, 10, true));
        assert_eq!(text_preview("/r/README.md"), TextPreview::Markdown);
        assert_eq!(text_preview("/r/a.geojson"), TextPreview::Json);
        assert_eq!(text_preview("/r/a.HTM"), TextPreview::Html);
        assert_eq!(text_preview("/r/a.drawio"), TextPreview::Drawio);
        assert_eq!(text_preview("/r/a.svg"), TextPreview::Svg);
        assert_eq!(text_preview("/r/a.rs"), TextPreview::None);
    }

    #[test]
    fn mime_types() {
        assert_eq!(image_mime_type("a.JPG"), "image/jpeg");
        assert_eq!(image_mime_type("a.svg"), "image/svg+xml");
        assert_eq!(image_mime_type("a.unknown"), "image/png");
    }

    #[test]
    fn languages() {
        assert_eq!(language_from_path("/r/src/main.rs"), Some("rust"));
        assert_eq!(language_from_path("/r/a.tsx"), Some("tsx"));
        assert_eq!(language_from_path("/r/a.JSON"), Some("json"));
        assert_eq!(language_from_path("/r/Dockerfile"), Some("dockerfile"));
        assert_eq!(language_from_path("/r/tsconfig.json"), Some("jsonc"));
        assert_eq!(language_from_path("/r/Cargo.lock"), Some("toml"));
        assert_eq!(language_from_path("/r/.env"), Some("bash"));
        assert_eq!(language_from_path("/r/a.sh"), Some("bash"));
        assert_eq!(language_from_path("/r/a.vue"), Some("html"));
        assert_eq!(language_from_path("/r/README"), None);
        assert_eq!(language_from_path("/r/a.unknownext"), None);
    }
}
