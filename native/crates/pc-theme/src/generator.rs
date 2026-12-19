//! Port of `CSSVariableGenerator.generate()` (`packages/ui/src/lib/theme/cssGenerator.ts`).
//!
//! Sections run in the same order as the TypeScript so later declarations
//! override earlier ones exactly as they do in the app's `<style>` block.

use crate::contrast::{MIN_TEXT_CONTRAST, derive_subtle, ensure_contrast};
use crate::css_fns::{
    add_transparency, adjust_hue, darken, emphasize, hex_to_rgb, kebab_case, lighten, opacity,
    remove_transparency,
};
use crate::ink::with_ink_states;
use crate::js::{get, stringify, truthy, truthy_string};
use crate::model::{Theme, default_merged};
use crate::tokens::Tokens;
use crate::typography::TYPOGRAPHY;
use serde_json::Value;

/// Derives the full token map for `theme`, as the React app does when it applies it.
pub fn derive_tokens(source: &Theme) -> Tokens {
    let theme = with_readable_secondary_text(with_ink_states(source));
    let s = &theme.colors.surface;
    let text_surfaces = [s.background.as_str(), s.muted.as_str(), s.elevated.as_str()];
    let mut t = Tokens::default();

    tailwind(&theme, &mut t);
    // Tertiary text: one readable step below muted (maxFade 0.15).
    let subtle = derive_subtle(
        &s.muted_foreground,
        &text_surfaces,
        &s.background,
        MIN_TEXT_CONTRAST,
        0.15,
    );
    t.set("subtle-foreground", subtle, true);

    primary(&theme, &mut t);
    surface(&theme, &mut t);
    interactive(&theme, &mut t);
    status(&theme, &mut t);
    pull_request(&theme, &mut t);
    syntax(&theme, &mut t);
    markdown(&theme, &mut t);
    chat(&theme, &mut t);
    tools(&theme, &mut t);
    for (name, value) in TYPOGRAPHY {
        t.set(name, *value, false);
    }
    config(&theme, &mut t);
    t
}

/// Holds secondary text to WCAG AA on every surface it is drawn on; themes
/// that already meet it keep their exact colour.
fn with_readable_secondary_text(mut theme: Theme) -> Theme {
    let s = &theme.colors.surface;
    let muted_foreground = ensure_contrast(
        &s.muted_foreground,
        &[&s.background, &s.muted, &s.elevated],
        &s.foreground,
        MIN_TEXT_CONTRAST,
    );
    theme.colors.surface.muted_foreground = muted_foreground;
    theme
}

/// `value || fallback()` for an optional string field.
fn or(value: &Option<String>, fallback: impl FnOnce() -> String) -> String {
    match value {
        Some(v) if !v.is_empty() => v.clone(),
        _ => fallback(),
    }
}

/// `section?.key || fallback()` for a raw JSON section.
fn field(section: Option<&Value>, key: &str, fallback: impl FnOnce() -> String) -> String {
    truthy_string(get(section, key)).unwrap_or_else(fallback)
}

/// A colours section, when it is truthy (the TypeScript's `if (colors.x)`).
fn section<'a>(theme: &'a Theme, key: &str) -> Option<&'a Value> {
    theme.colors.extra.get(key).filter(|v| truthy(v))
}

fn tailwind(theme: &Theme, t: &mut Tokens) {
    let c = &theme.colors;
    let (s, i) = (&c.surface, &c.interactive);
    let mut imp = |name: &str, value: &str| t.set(name, value, true);
    imp("background", &s.background);
    imp("foreground", &s.foreground);
    imp("muted", &s.muted);
    imp("muted-foreground", &s.muted_foreground);
    imp("card", &s.elevated);
    imp("card-foreground", &s.elevated_foreground);
    imp("popover", &s.elevated);
    imp("popover-foreground", &s.elevated_foreground);
    imp("border", &i.border);
    imp("input", &i.border);
    imp("primary", &c.primary.base);
    imp("primary-foreground", &c.primary.foreground);
    imp("secondary", &s.muted);
    imp("secondary-foreground", &s.muted_foreground);
    imp("accent", &s.subtle);
    imp("accent-foreground", &s.foreground);
    imp("destructive", &c.status.error);
    imp("destructive-foreground", &c.status.error_foreground);
    imp("ring", &i.focus_ring);

    let sidebar_base_rgb = hex_to_rgb(&s.muted);
    let sidebar_accent_rgb = hex_to_rgb(&s.subtle);
    imp("sidebar-base", &s.muted);
    if let Some(rgb) = &sidebar_base_rgb {
        imp("sidebar-base-rgb", rgb);
    }
    imp("sidebar", "var(--sidebar-base)");
    imp("sidebar-foreground", &s.muted_foreground);
    imp("sidebar-primary", &c.primary.base);
    imp("sidebar-primary-foreground", &c.primary.foreground);
    imp("sidebar-accent-base", &s.subtle);
    if let Some(rgb) = &sidebar_accent_rgb {
        imp("sidebar-accent-base-rgb", rgb);
    }
    imp("sidebar-accent", "var(--sidebar-accent-base)");
    imp("sidebar-accent-foreground", &s.foreground);
    imp("sidebar-border", &i.border);
    imp("sidebar-ring", &i.focus_ring);

    let dark = theme.metadata.variant.is_dark();
    let (strong, soft) = if dark { (0.15, 0.1) } else { (0.5, 0.3) };
    let overlay = |alpha: f64| match &sidebar_base_rgb {
        Some(rgb) => format!("rgb({rgb} / {})", crate::js::number_string(alpha)),
        None => opacity(&s.muted, alpha),
    };
    imp("sidebar-overlay-strong", &overlay(strong));
    imp("sidebar-overlay-soft", &overlay(soft));

    if let Some(Value::Array(series)) = get(c.extra.get("charts"), "series") {
        for (index, color) in series.iter().enumerate() {
            t.set(&format!("chart-{}", index + 1), stringify(color), false);
        }
    }
    let loading = section(theme, "loading");
    t.set(
        "loading-spinner",
        field(loading, "spinner", || c.primary.base.clone()),
        false,
    );
    t.set(
        "loading-spinner-track",
        field(loading, "spinnerTrack", || s.muted.clone()),
        false,
    );
}

fn primary(theme: &Theme, t: &mut Tokens) {
    let p = &theme.colors.primary;
    t.set("primary-base", &p.base, false);
    t.set(
        "primary-hover",
        or(&p.hover, || darken(&p.base, 10.0)),
        false,
    );
    t.set(
        "primary-active",
        or(&p.active, || darken(&p.base, 20.0)),
        false,
    );
    let foreground = if p.foreground.is_empty() {
        "#ffffff".to_owned()
    } else {
        p.foreground.clone()
    };
    t.set("primary-foreground", foreground, false);
    t.set(
        "primary-muted",
        or(&p.muted, || opacity(&p.base, 0.5)),
        false,
    );
    t.set(
        "primary-emphasis",
        or(&p.emphasis, || lighten(&p.base, 10.0)),
        false,
    );
}

fn surface(theme: &Theme, t: &mut Tokens) {
    let s = &theme.colors.surface;
    t.set("surface-background", &s.background, false);
    t.set("surface-foreground", &s.foreground, false);
    t.set("surface-muted", &s.muted, false);
    t.set("surface-muted-foreground", &s.muted_foreground, false);
    t.set("surface-elevated", &s.elevated, false);
    t.set("surface-elevated-foreground", &s.elevated_foreground, false);
    if let Some(v) = &s.overlay {
        t.set("surface-overlay", v, false);
    }
    t.set("surface-subtle", &s.subtle, false);
}

fn interactive(theme: &Theme, t: &mut Tokens) {
    let i = &theme.colors.interactive;
    let entries: [(&str, Option<&String>); 10] = [
        ("interactive-border", Some(&i.border)),
        ("interactive-border-hover", i.border_hover.as_ref()),
        ("interactive-border-focus", i.border_focus.as_ref()),
        ("interactive-selection", Some(&i.selection)),
        (
            "interactive-selection-foreground",
            Some(&i.selection_foreground),
        ),
        ("interactive-focus", i.focus.as_ref()),
        ("interactive-focus-ring", Some(&i.focus_ring)),
        ("interactive-cursor", i.cursor.as_ref()),
        ("interactive-hover", Some(&i.hover)),
        ("interactive-active", i.active.as_ref()),
    ];
    for (name, value) in entries {
        if let Some(v) = value {
            t.set(name, v, false);
        }
    }
}

fn status(theme: &Theme, t: &mut Tokens) {
    let s = &theme.colors.status;
    let groups = [
        (
            "error",
            [
                &s.error,
                &s.error_foreground,
                &s.error_background,
                &s.error_border,
            ],
        ),
        (
            "warning",
            [
                &s.warning,
                &s.warning_foreground,
                &s.warning_background,
                &s.warning_border,
            ],
        ),
        (
            "success",
            [
                &s.success,
                &s.success_foreground,
                &s.success_background,
                &s.success_border,
            ],
        ),
        (
            "info",
            [
                &s.info,
                &s.info_foreground,
                &s.info_background,
                &s.info_border,
            ],
        ),
    ];
    for (kind, [base, fg, bg, border]) in groups {
        t.set(&format!("status-{kind}"), base, false);
        t.set(&format!("status-{kind}-foreground"), fg, false);
        t.set(&format!("status-{kind}-background"), bg, false);
        t.set(&format!("status-{kind}-border"), border, false);
    }
}

fn pull_request(theme: &Theme, t: &mut Tokens) {
    let c = &theme.colors;
    let pr = c.extra.get("pr");
    t.set(
        "pr-open",
        field(pr, "open", || c.status.success.clone()),
        false,
    );
    t.set(
        "pr-draft",
        field(pr, "draft", || c.surface.muted_foreground.clone()),
        false,
    );
    t.set(
        "pr-blocked",
        field(pr, "blocked", || c.status.warning.clone()),
        false,
    );
    let merged = field(pr, "merged", || {
        default_merged(theme.metadata.variant).to_owned()
    });
    t.set("pr-merged", merged, false);
    t.set(
        "pr-closed",
        field(pr, "closed", || c.status.error.clone()),
        false,
    );
}

fn syntax(theme: &Theme, t: &mut Tokens) {
    let syntax = &theme.colors.syntax;
    let b = &syntax.base;
    t.set("syntax-background", &b.background, false);
    t.set("syntax-foreground", &b.foreground, false);
    t.set("syntax-comment", &b.comment, false);
    t.set("syntax-keyword", &b.keyword, false);
    t.set("syntax-string", &b.string, false);
    t.set("syntax-number", &b.number, false);
    t.set("syntax-function", &b.function, false);
    t.set("syntax-variable", &b.variable, false);
    t.set("syntax-type", &b.type_, false);
    t.set("syntax-operator", &b.operator, false);

    let fg = &b.foreground;
    let mut tokens: Vec<(String, String)> = [
        ("commentDoc", lighten(&b.comment, 10.0)),
        ("stringEscape", darken(&b.string, 20.0)),
        ("stringInterpolation", b.variable.clone()),
        ("stringRegex", adjust_hue(&b.string, 15.0)),
        ("keywordControl", b.keyword.clone()),
        ("keywordOperator", b.operator.clone()),
        ("keywordImport", lighten(&b.keyword, 10.0)),
        ("keywordReturn", emphasize(&b.keyword)),
        ("functionCall", lighten(&b.function, 5.0)),
        ("functionBuiltin", darken(&b.function, 10.0)),
        ("method", b.function.clone()),
        ("methodCall", lighten(&b.function, 5.0)),
        ("variableBuiltin", emphasize(&b.variable)),
        ("variableProperty", lighten(&b.variable, 10.0)),
        ("variableReadonly", b.number.clone()),
        ("parameter", b.variable.clone()),
        ("typePrimitive", darken(&b.type_, 10.0)),
        ("typeInterface", b.type_.clone()),
        ("className", emphasize(&b.type_)),
        ("enum", b.type_.clone()),
        ("boolean", b.number.clone()),
        ("null", opacity(&b.number, 0.7)),
        ("constant", b.number.clone()),
        ("punctuation", opacity(fg, 0.7)),
        ("delimiter", opacity(fg, 0.8)),
        ("bracket", fg.clone()),
        ("tag", b.keyword.clone()),
        ("tagAttribute", b.variable.clone()),
        ("tagAttributeValue", b.string.clone()),
        ("tagBracket", opacity(fg, 0.8)),
        ("decorator", b.function.clone()),
        ("annotation", b.function.clone()),
        ("namespace", opacity(&b.type_, 0.8)),
        ("module", opacity(&b.type_, 0.8)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    // `...tokens`: every theme entry wins, even an empty string; new keys append.
    for (key, value) in syntax.tokens.iter() {
        let value = stringify(value);
        match tokens.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => tokens.push((key.to_owned(), value)),
        }
    }
    for (key, value) in tokens {
        t.set(&format!("syntax-{}", kebab_case(&key)), value, false);
    }
}

fn markdown(theme: &Theme, t: &mut Tokens) {
    let c = &theme.colors;
    let md = section(theme, "markdown");
    let primary = &c.primary.base;
    let fg = &c.surface.foreground;
    let chat_background = field(c.extra.get("chat"), "background", || {
        c.surface.background.clone()
    });
    let f = |key: &str, fallback: &dyn Fn() -> String| field(md, key, fallback);
    t.set(
        "markdown-heading1",
        f("heading1", &|| primary.clone()),
        false,
    );
    t.set(
        "markdown-heading2",
        f("heading2", &|| opacity(primary, 0.9)),
        false,
    );
    t.set(
        "markdown-heading3",
        f("heading3", &|| opacity(primary, 0.8)),
        false,
    );
    t.set("markdown-heading4", f("heading4", &|| fg.clone()), false);
    t.set("markdown-link", f("link", &|| primary.clone()), false);
    let link_hover = f("linkHover", &|| {
        or(&c.primary.hover, || darken(primary, 10.0))
    });
    t.set("markdown-link-hover", link_hover, false);
    t.set(
        "markdown-inline-code",
        f("inlineCode", &|| c.syntax.base.string.clone()),
        false,
    );
    t.set(
        "markdown-inline-code-bg",
        f("inlineCodeBackground", &|| chat_background.clone()),
        false,
    );
    t.set(
        "markdown-blockquote",
        f("blockquote", &|| c.surface.muted_foreground.clone()),
        false,
    );
    t.set(
        "markdown-blockquote-border",
        f("blockquoteBorder", &|| c.interactive.border.clone()),
        false,
    );
    t.set(
        "markdown-list-marker",
        f("listMarker", &|| opacity(primary, 0.6)),
        false,
    );
    t.set("markdown-bold", f("bold", &|| fg.clone()), false);
    t.set("markdown-italic", f("italic", &|| opacity(fg, 0.9)), false);
    t.set(
        "markdown-strikethrough",
        f("strikethrough", &|| c.surface.muted_foreground.clone()),
        false,
    );
    t.set(
        "markdown-hr",
        f("hr", &|| c.interactive.border.clone()),
        false,
    );
}

fn chat(theme: &Theme, t: &mut Tokens) {
    let c = &theme.colors;
    let s = &c.surface;
    let chat = section(theme, "chat");
    let f = |key: &str, fallback: &String| field(chat, key, || fallback.clone());
    t.set("chat-background", f("background", &s.background), false);
    t.set("chat-user-message", f("userMessage", &s.foreground), false);
    t.set(
        "chat-user-message-bg",
        f("userMessageBackground", &s.elevated),
        false,
    );
    t.set(
        "chat-assistant-message",
        f("assistantMessage", &s.foreground),
        false,
    );
    t.set(
        "chat-assistant-message-bg",
        f("assistantMessageBackground", &s.muted),
        false,
    );
    t.set("chat-timestamp", f("timestamp", &s.muted_foreground), false);
    t.set("chat-divider", f("divider", &c.interactive.border), false);
    t.set("chat-typing", f("typing", &s.muted_foreground), false);
}

fn tools(theme: &Theme, t: &mut Tokens) {
    let c = &theme.colors;
    let (s, st) = (&c.surface, &c.status);
    let tools = section(theme, "tools");
    let f = |key: &str, fallback: &dyn Fn() -> String| field(tools, key, fallback);
    t.set(
        "tools-background",
        f("background", &|| opacity(&s.muted, 0.2)),
        false,
    );
    t.set(
        "tools-border",
        f("border", &|| opacity(&c.interactive.border, 0.3)),
        false,
    );
    t.set(
        "tools-header-hover",
        f("headerHover", &|| opacity(&s.muted, 0.3)),
        false,
    );
    t.set(
        "tools-icon",
        f("icon", &|| s.muted_foreground.clone()),
        false,
    );
    t.set("tools-title", f("title", &|| s.foreground.clone()), false);
    t.set(
        "tools-description",
        f("description", &|| "var(--subtle-foreground)".to_owned()),
        false,
    );

    // With no `tools` section the app fades the status backgrounds to 15%;
    // with one, they are used as given.
    let background = |bg: &String| match tools {
        Some(_) => bg.clone(),
        None => add_transparency(&remove_transparency(bg), 0.15),
    };
    let edit = get(tools, "edit").filter(|v| truthy(v));
    let e = |key: &str, fallback: String| field(edit, key, || fallback);
    t.set("tools-edit-added", e("added", st.success.clone()), false);
    t.set(
        "tools-edit-added-bg",
        e("addedBackground", background(&st.success_background)),
        false,
    );
    t.set("tools-edit-removed", e("removed", st.error.clone()), false);
    t.set(
        "tools-edit-removed-bg",
        e("removedBackground", background(&st.error_background)),
        false,
    );
    t.set("tools-edit-modified", e("modified", st.info.clone()), false);
    t.set(
        "tools-edit-modified-bg",
        e("modifiedBackground", background(&st.info_background)),
        false,
    );
    let line_number = e("lineNumber", opacity(&s.muted_foreground, 0.6));
    t.set("tools-edit-line-number", line_number, false);
}

fn config(theme: &Theme, t: &mut Tokens) {
    let Some(config) = theme.config.as_ref().filter(|v| truthy(v)) else {
        return;
    };
    let fonts = get(Some(config), "fonts").filter(|v| truthy(v));
    if let Some(sans) = truthy_string(get(fonts, "sans")) {
        t.set("font-sans", &sans, false);
        t.set("font-family-sans", sans, false);
    }
    if let Some(mono) = truthy_string(get(fonts, "mono")) {
        t.set("font-mono", &mono, false);
        t.set("font-family-mono", mono, false);
    }
    if let Some(heading) = truthy_string(get(fonts, "heading")) {
        t.set("font-heading", heading, false);
    }
    let transitions = get(Some(config), "transitions").filter(|v| truthy(v));
    for speed in ["fast", "normal", "slow"] {
        if let Some(value) = truthy_string(get(transitions, speed)) {
            t.set(&format!("transition-{speed}"), value, false);
        }
    }
}
