//! Packs `packages/ui/src/assets/icons/file-types/sprite.svg` for `file_icons`.
//!
//! The sprite holds one `<symbol>` per icon id (the ids in `fileTypeIconIds.ts`). Most `_light`
//! symbols are only a `<use>` of the dark one, so this resolves those and emits each distinct
//! icon once as a standalone SVG document in one blob, plus a sorted `(id, offset, len)` index.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

const SPRITE: &str = "../../../packages/ui/src/assets/icons/file-types/sprite.svg";

struct Symbol<'a> {
    view_box: &'a str,
    body: &'a str,
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={SPRITE}");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let sprite = fs::read_to_string(manifest.join(SPRITE))
        .unwrap_or_else(|e| panic!("reading the file-type sprite at {SPRITE}: {e}"));
    let symbols = parse_symbols(&sprite);

    let mut blob = String::new();
    // (view box, resolved body) -> (offset, len), so aliases share one document.
    let mut docs: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    let mut index: Vec<(&str, usize, usize)> = Vec::new();
    for (id, symbol) in &symbols {
        let body = resolve_body(&symbols, id);
        let key = (symbol.view_box.to_string(), body.to_string());
        let range = *docs.entry(key).or_insert_with(|| {
            let start = blob.len();
            let _ = write!(
                blob,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"{}\">{}</svg>",
                symbol.view_box,
                body.trim()
            );
            (start, blob.len() - start)
        });
        index.push((id, range.0, range.1));
    }
    index.sort_unstable_by_key(|(id, _, _)| *id);

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out.join("file_type_icons.bin"), blob).expect("writing the icon blob");
    fs::write(out.join("file_type_icons_index.rs"), index_source(&index))
        .expect("writing the icon index");
}

fn index_source(index: &[(&str, usize, usize)]) -> String {
    let mut src = String::from(
        "static BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/file_type_icons.bin\"));\n\
         /// `(id, offset, len)` into `BLOB`, sorted by id.\n\
         static INDEX: &[(&str, u32, u32)] = &[\n",
    );
    for (id, offset, len) in index {
        let _ = writeln!(src, "    ({id:?}, {offset}, {len}),");
    }
    src.push_str("];\n");
    src
}

/// Every `<symbol id=".." viewBox="..">body</symbol>`, by id.
fn parse_symbols(sprite: &str) -> BTreeMap<&str, Symbol<'_>> {
    let mut symbols = BTreeMap::new();
    let mut rest = sprite;
    while let Some(start) = rest.find("<symbol ") {
        let tag_end = rest[start..].find('>').expect("unterminated <symbol>") + start;
        let tag = &rest[start..tag_end];
        let body_end = rest[tag_end..]
            .find("</symbol>")
            .expect("unclosed <symbol>")
            + tag_end;
        let id = attr(tag, "id").expect("symbol without id");
        let view_box = attr(tag, "viewBox").expect("symbol without viewBox");
        let body = &rest[tag_end + 1..body_end];
        symbols.insert(id, Symbol { view_box, body });
        rest = &rest[body_end + "</symbol>".len()..];
    }
    symbols
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}=\"");
    let from = tag.find(&needle)? + needle.len();
    let len = tag[from..].find('"')?;
    Some(&tag[from..from + len])
}

/// A symbol's body, following `<use href="#other" />`-only symbols (the `_light` aliases).
fn resolve_body<'a>(symbols: &BTreeMap<&str, Symbol<'a>>, id: &str) -> &'a str {
    let mut current = id;
    for _ in 0..8 {
        let body = symbols[current].body;
        match alias_target(body) {
            Some(target) if symbols.contains_key(target) => current = target,
            _ => return body,
        }
    }
    panic!("alias chain too long at {id}");
}

fn alias_target(body: &str) -> Option<&str> {
    let rest = body.trim().strip_prefix("<use href=\"#")?;
    let (target, tail) = rest.split_once('"')?;
    (tail.trim() == "/>").then_some(target)
}
