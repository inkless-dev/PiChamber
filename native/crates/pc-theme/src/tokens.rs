//! The derived CSS custom-property map.

use crate::color::Rgba;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
struct Decl {
    value: String,
    important: bool,
}

/// Every custom property `CSSVariableGenerator.generate()` emits for a theme,
/// keyed by name without the leading `--`, holding the value one CSS rule block
/// resolves to: an `!important` declaration beats a normal one, otherwise the
/// later one wins. Values are the exact strings the app writes (colours stay in
/// whatever notation the theme or derivation produced; `var(...)` and
/// non-colour values such as font stacks and line heights are kept as is).
/// Declarations whose TypeScript value would be `undefined` are absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tokens {
    vars: BTreeMap<String, Decl>,
}

fn key(name: &str) -> &str {
    name.strip_prefix("--").unwrap_or(name)
}

impl Tokens {
    pub(crate) fn set(&mut self, name: &str, value: impl Into<String>, important: bool) {
        let value = value.into();
        match self.vars.get_mut(name) {
            Some(existing) if existing.important && !important => {}
            Some(existing) => *existing = Decl { value, important },
            None => {
                self.vars.insert(name.to_owned(), Decl { value, important });
            }
        }
    }

    /// The raw value of `name` (with or without the leading `--`).
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(key(name)).map(|d| d.value.as_str())
    }

    /// Like [`Tokens::get`], but follows `var(--other)` / `var(--other, fallback)`
    /// references (up to 8 levels).
    pub fn resolve(&self, name: &str) -> Option<&str> {
        let mut value = self.get(name)?;
        for _ in 0..8 {
            let Some(inner) = value
                .trim()
                .strip_prefix("var(")
                .and_then(|v| v.strip_suffix(')'))
            else {
                return Some(value);
            };
            let (reference, fallback) = match inner.split_once(',') {
                Some((r, f)) => (r.trim(), Some(f.trim())),
                None => (inner.trim(), None),
            };
            value = match (self.get(reference), fallback) {
                (Some(v), _) => v,
                (None, Some(f)) => f,
                (None, None) => return None,
            };
        }
        None
    }

    /// The resolved value of `name` parsed as a colour; `None` when absent or
    /// not a colour a browser would accept through `parseColor`'s formats.
    pub fn color(&self, name: &str) -> Option<Rgba> {
        Rgba::parse(self.resolve(name)?)
    }

    /// All `(name, value)` pairs, sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars
            .iter()
            .map(|(k, d)| (k.as_str(), d.value.as_str()))
    }

    pub fn len(&self) -> usize {
        self.vars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }

    /// The map as plain strings, e.g. for comparison or serialisation.
    pub fn to_map(&self) -> BTreeMap<String, String> {
        self.iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn important_beats_later_normal() {
        let mut t = Tokens::default();
        t.set("a", "1", true);
        t.set("a", "2", false);
        assert_eq!(t.get("--a"), Some("1"));
        t.set("b", "1", false);
        t.set("b", "2", false);
        assert_eq!(t.get("b"), Some("2"));
    }

    #[test]
    fn resolves_var_references() {
        let mut t = Tokens::default();
        t.set("base", "#112233", false);
        t.set("alias", "var(--base)", false);
        t.set("fallback", "var(--missing, #ffffff)", false);
        assert_eq!(t.resolve("alias"), Some("#112233"));
        assert_eq!(t.color("fallback").unwrap().to_hex(), "#ffffff");
        assert_eq!(t.color("alias").unwrap().to_hex(), "#112233");
    }
}
