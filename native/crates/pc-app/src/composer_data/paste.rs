//! Paste helpers from `attachmentCitations.ts` and `composer/text.ts`: names for pasted images,
//! the `[name]` citations that go into the text, and URL-over-selection links.

use std::collections::HashSet;

const GENERIC_IMAGE_BASENAMES: [&str; 10] = [
    "image",
    "screenshot",
    "screen-shot",
    "clipboard",
    "pasted-image",
    "pastedimage",
    "untitled",
    "unknown",
    "file",
    "blob",
];

/// A pasted image: its name (if the source gave one) and type.
pub struct ImageCandidate<'a> {
    pub name: &'a str,
    pub mime: &'a str,
}

fn key(filename: &str) -> String {
    filename.trim().to_lowercase()
}

fn mime_extension(mime: &str) -> &'static str {
    match mime.trim().to_lowercase().as_str() {
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/gif" => "gif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/svg+xml" => "svg",
        "image/tiff" => "tiff",
        "image/webp" => "webp",
        _ => "png",
    }
}

/// `sanitizeFilename`: the last path segment, unsafe characters as `-`, whitespace and dash
/// runs collapsed.
fn sanitize(name: &str) -> String {
    let normalized = name.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or("");
    let mapped: String = base
        .chars()
        .map(|c| {
            if (c as u32) < 32 || "<>:\"/\\|?*[]".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let mut out = String::with_capacity(mapped.len());
    let mut prev: Option<char> = None;
    for c in mapped.chars() {
        let c = if c.is_whitespace() { ' ' } else { c };
        if (c == ' ' && prev == Some(' ')) || (c == '-' && prev == Some('-')) {
            continue;
        }
        out.push(c);
        prev = Some(c);
    }
    out.trim().to_owned()
}

/// `splitImageFilename`: a base and an extension, the type's extension when the name has none.
fn split(name: &str, mime: &str) -> (String, String) {
    let clean = sanitize(name);
    if let Some(dot) = clean.rfind('.')
        && dot > 0
        && dot < clean.len() - 1
    {
        let ext = clean[dot + 1..].to_lowercase();
        if ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            let base = clean[..dot].trim();
            return (if base.is_empty() { "image" } else { base }.to_owned(), ext);
        }
    }
    let base = clean.trim();
    (
        if base.is_empty() { "image" } else { base }.to_owned(),
        mime_extension(mime).to_owned(),
    )
}

/// `isGenericImageFilename`: `image.png`, `Screenshot.png`, `image-3.png`, `blob (2).png`-like
/// names that say nothing.
fn is_generic(base: &str) -> bool {
    let mut normalized = String::new();
    for c in base.trim().to_lowercase().chars() {
        let c = if c.is_whitespace() || c == '_' {
            '-'
        } else {
            c
        };
        if c == '-' && normalized.ends_with('-') {
            continue;
        }
        normalized.push(c);
    }
    let normalized = normalized.trim_matches('-');
    if GENERIC_IMAGE_BASENAMES.contains(&normalized) {
        return true;
    }
    // `-(N)` copy counters.
    if let Some(open) = normalized.rfind("-(")
        && normalized.ends_with(')')
    {
        let digits = &normalized[open + 2..normalized.len() - 1];
        if !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
            && GENERIC_IMAGE_BASENAMES.contains(&&normalized[..open])
        {
            return true;
        }
    }
    if let Some((stem, n)) = normalized.split_once('-') {
        return ["image", "file", "unknown", "untitled", "blob"].contains(&stem)
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit());
    }
    false
}

fn unique(base: &str, ext: &str, used: &HashSet<String>) -> String {
    let first = format!("{base}.{ext}");
    if !used.contains(&key(&first)) {
        return first;
    }
    (2..)
        .map(|i| format!("{base}-{i}.{ext}"))
        .find(|c| !used.contains(&key(c)))
        .unwrap_or(first)
}

fn generated(ext: &str, used: &HashSet<String>) -> String {
    (1..)
        .map(|i| (i, format!("image-{i}.{ext}")))
        .find(|(i, c)| {
            let prefix = format!("image-{i}.");
            !used.iter().any(|u| u.starts_with(&prefix)) && !used.contains(&key(c))
        })
        .map(|(_, c)| c)
        .unwrap_or_default()
}

/// `assignImageAttachmentFilenames`: a distinct name per pasted image, `image-N.ext` for
/// generic names, avoiding the names already attached.
pub fn assign_image_filenames(files: &[ImageCandidate<'_>], existing: &[&str]) -> Vec<String> {
    let mut used: HashSet<String> = existing.iter().map(|f| key(f)).collect();
    files
        .iter()
        .map(|f| {
            let (base, ext) = split(f.name, f.mime);
            let name = if is_generic(&base) {
                generated(&ext, &used)
            } else {
                unique(&base, &ext, &used)
            };
            used.insert(key(&name));
            name
        })
        .collect()
}

/// `buildAttachmentCitationText`: `[a.png] [b.png]`.
pub fn citation_text(filenames: &[String]) -> String {
    filenames
        .iter()
        .map(|f| format!("[{f}]"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `buildImagePasteInsertion`: the pasted text, then the citations after a space.
pub fn image_paste_insertion(pasted: &str, citations: &str) -> String {
    if pasted.is_empty() {
        return citations.to_owned();
    }
    let sep = if pasted.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    format!("{pasted}{sep}{citations}")
}

/// `withInlineInsertionBoundaries`: spaces around an insertion where it would touch words.
pub fn with_inline_boundaries(content: &str, before: &str, after: &str) -> String {
    if content.is_empty() {
        return String::new();
    }
    let lead = !before.is_empty()
        && !before.ends_with(char::is_whitespace)
        && !content.starts_with(char::is_whitespace)
        && !before.ends_with(['(', '[', '{']);
    let trail = !after.is_empty()
        && !content.ends_with(char::is_whitespace)
        && !after.starts_with(char::is_whitespace)
        && !after.starts_with([']', ')', '}', '.', ',', ';', ':', '!', '?']);
    format!(
        "{}{content}{}",
        if lead { " " } else { "" },
        if trail { " " } else { "" }
    )
}

/// `shouldWrapSelectionAsLink`: an `http(s)://` or `mailto:` URL pasted over a selection that
/// is not already a link.
pub fn should_wrap_as_link(url: &str, selected: &str) -> bool {
    let lower = url.to_lowercase();
    let scheme = ["https://", "http://", "mailto:"]
        .into_iter()
        .find(|s| lower.starts_with(s));
    scheme.is_some_and(|s| url.len() > s.len())
        && !url.contains(char::is_whitespace)
        && !selected.trim().is_empty()
        && !selected.contains("](")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img<'a>(name: &'a str, mime: &'a str) -> ImageCandidate<'a> {
        ImageCandidate { name, mime }
    }

    #[test]
    fn generic_names_become_numbered_images() {
        let names = assign_image_filenames(
            &[
                img("image.png", "image/png"),
                img("", "image/jpeg"),
                img("blob", "image/webp"),
            ],
            &["image-1.png"],
        );
        assert_eq!(names, ["image-2.png", "image-3.jpg", "image-4.webp"]);
        assert!(is_generic("Screenshot"));
        assert!(is_generic("image_7"));
        assert!(is_generic("clipboard-(2)"));
        assert!(!is_generic("diagram"));
    }

    #[test]
    fn named_images_keep_their_names_and_avoid_clashes() {
        let names = assign_image_filenames(
            &[
                img("C:\\shots\\Login page.PNG", "image/png"),
                img("login page.png", ""),
            ],
            &[],
        );
        assert_eq!(names, ["Login page.png", "login page-2.png"]);
        assert_eq!(sanitize("a/b/we[ir]d:  name.png"), "we-ir-d- name.png");
    }

    #[test]
    fn citations_and_boundaries() {
        let cites = citation_text(&["a.png".into(), "b.png".into()]);
        assert_eq!(cites, "[a.png] [b.png]");
        assert_eq!(image_paste_insertion("", &cites), cites);
        assert_eq!(image_paste_insertion("look", "[a.png]"), "look [a.png]");
        assert_eq!(image_paste_insertion("look\n", "[a.png]"), "look\n[a.png]");
        assert_eq!(with_inline_boundaries("[a.png]", "see", "now"), " [a.png] ");
        assert_eq!(with_inline_boundaries("[a.png]", "see (", ")."), "[a.png]");
        assert_eq!(with_inline_boundaries("[a.png]", "", ""), "[a.png]");
    }

    #[test]
    fn links_wrap_only_real_urls_over_text() {
        assert!(should_wrap_as_link("https://x.dev/a", "docs"));
        assert!(should_wrap_as_link("MAILTO:a@b.c", "mail"));
        assert!(!should_wrap_as_link("https://", "docs"));
        assert!(!should_wrap_as_link("ftp://x", "docs"));
        assert!(!should_wrap_as_link("https://x y", "docs"));
        assert!(!should_wrap_as_link("https://x", "  "));
        assert!(!should_wrap_as_link("https://x", "[a](b)"));
    }
}
