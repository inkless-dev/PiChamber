//! Compares the Rust derivation with the TypeScript generator's output for every
//! built-in theme. Regenerate the goldens with `bun native/tools/theme-golden/gen.mjs`.
//!
//! Values are compared as exact strings, with no colour normalisation: both
//! sides hold the effective value of each custom property (an `!important`
//! declaration beats a normal one, otherwise the later one wins; the
//! ` !important` suffix is dropped), and properties whose TypeScript value is
//! `undefined` are absent on both sides.

use pc_theme::{Theme, ThemeRegistry, Variant, derive_tokens, presets};
use std::collections::BTreeMap;
use std::path::Path;

fn golden_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

#[test]
fn every_preset_matches_the_typescript_generator() {
    let dir = golden_dir();
    let mut golden_ids: Vec<String> = std::fs::read_dir(&dir)
        .expect("tests/golden exists")
        .filter_map(|e| {
            e.ok()?
                .file_name()
                .to_str()?
                .strip_suffix(".json")
                .map(str::to_owned)
        })
        .collect();
    golden_ids.sort();
    let mut preset_ids: Vec<String> = presets().iter().map(|t| t.metadata.id.clone()).collect();
    preset_ids.sort();
    assert_eq!(
        golden_ids, preset_ids,
        "goldens and embedded presets differ; regenerate the goldens"
    );

    let mut failures = Vec::new();
    for theme in presets() {
        let id = &theme.metadata.id;
        let text = std::fs::read_to_string(dir.join(format!("{id}.json"))).unwrap();
        let expected: BTreeMap<String, String> = serde_json::from_str(&text).unwrap();
        let actual = derive_tokens(theme).to_map();
        for (name, value) in &expected {
            match actual.get(name) {
                Some(v) if v == value => {}
                Some(v) => failures.push(format!("{id}: --{name}: expected {value:?}, got {v:?}")),
                None => failures.push(format!("{id}: --{name}: missing (expected {value:?})")),
            }
        }
        for (name, value) in &actual {
            if !expected.contains_key(name) {
                failures.push(format!("{id}: --{name}: unexpected {value:?}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(presets().len(), 42);
}

const MINIMAL: &str = r##"{
  "metadata": { "id": "mine", "name": "Mine", "variant": "dark" },
  "colors": {
    "primary": { "base": "#336699", "foreground": "#ffffff" },
    "surface": { "background": "#101010", "foreground": "#e0e0e0", "muted": "#0c0c0c",
      "mutedForeground": "#555555", "elevated": "#181818", "elevatedForeground": "#e0e0e0", "subtle": "#141414" },
    "interactive": { "border": "#333333", "selection": "#ffffff20", "selectionForeground": "#ffffff",
      "focusRing": "#33669940", "hover": "#ffffff10" },
    "status": {
      "error": "#f00", "errorForeground": "#000", "errorBackground": "#ff000020", "errorBorder": "#f00",
      "warning": "#fa0", "warningForeground": "#000", "warningBackground": "#ffaa0020", "warningBorder": "#fa0",
      "success": "#0f0", "successForeground": "#000", "successBackground": "#00ff0020", "successBorder": "#0f0",
      "info": "#00f", "infoForeground": "#fff", "infoBackground": "#0000ff20", "infoBorder": "#00f"
    },
    "syntax": {
      "base": { "background": "#101010", "foreground": "#e0e0e0", "comment": "#808080", "keyword": "#c678dd",
        "string": "#98c379", "number": "#d19a66", "function": "#61afef", "variable": "#e06c75",
        "type": "#e5c07b", "operator": "#56b6c2" },
      "tokens": { "zLast": "#123456", "commentDoc": "" },
      "highlights": { "diffAdded": "#0f0", "diffRemoved": "#f00", "lineNumber": "#666" }
    }
  }
}"##;

#[test]
fn user_theme_defaults_follow_the_app() {
    let theme = pc_theme::load_theme_json(MINIMAL).unwrap();
    let tokens = derive_tokens(&theme);
    // Unreadable secondary text is lifted toward the foreground.
    assert_ne!(tokens.get("muted-foreground"), Some("#555555"));
    // No `tools` section: status backgrounds are faded to 15%.
    assert_eq!(
        tokens.get("tools-edit-added-bg"),
        Some("rgba(0, 255, 0, 0.15)")
    );
    // No `pr` section and no withPrColors: the variant default.
    assert_eq!(tokens.get("pr-merged"), Some("#8957e5"));
    // `...tokens` keeps empty strings and appends unknown keys.
    assert_eq!(tokens.get("syntax-comment-doc"), Some(""));
    assert_eq!(tokens.get("syntax-z-last"), Some("#123456"));
    // Missing optional fields produce no declaration.
    assert_eq!(tokens.get("interactive-cursor"), None);
    assert_eq!(
        tokens.resolve("tools-description"),
        tokens.get("subtle-foreground")
    );
    assert_eq!(tokens.get("primary-hover"), Some("#194c7f"));
}

#[test]
fn invalid_user_themes_are_rejected() {
    let blank = MINIMAL.replace(r##""base": "#336699""##, r##""base": "  ""##);
    assert!(Theme::from_json(&blank).is_err());
    let bad_variant = MINIMAL.replace(r#""variant": "dark""#, r#""variant": "dim""#);
    assert!(Theme::from_json(&bad_variant).is_err());
    let no_highlights = MINIMAL.replace(r##""lineNumber": "#666""##, r##""other": "#666""##);
    assert!(Theme::from_json(&no_highlights).is_err());
}

#[test]
fn registry_prefers_user_themes_and_falls_back_by_variant() {
    let mut registry = ThemeRegistry::new();
    let shadow = MINIMAL.replace(r#""id": "mine""#, r#""id": "nord-dark""#);
    assert!(registry.set_custom_json([shadow.as_str(), "{}"]).len() == 1);
    assert_eq!(registry.get("nord-dark").unwrap().metadata.name, "Mine");
    assert_eq!(
        registry.ensure("nord-dark", Variant::Light).metadata.id,
        "pichamber-light"
    );
    assert_eq!(
        registry.ensure("missing", Variant::Dark).metadata.id,
        "nord-dark"
    );
    assert_eq!(
        pc_theme::preset("app-dark").unwrap().metadata.id,
        "pichamber-dark"
    );
    assert_eq!(
        pc_theme::default_theme(Variant::Light).metadata.id,
        "pichamber-light"
    );
}
