//! The theme JSON schema (port of `packages/ui/src/types/theme.ts`), loaded
//! with the same tolerance as the React app.
//!
//! Fields that `isValidTheme` (`contexts/theme-validation.ts`) requires are
//! plain `String`s and are checked to be non-empty after trimming. Fields the
//! TypeScript type declares but nothing validates are `Option<String>`; a
//! non-string JSON value there is treated as absent. Sections the derivation
//! only probes (`pr`, `chat`, `markdown`, `tools`, `loading`, `charts`, ...)
//! stay raw JSON in [`Colors::extra`] so their JS truthiness is preserved.

use anyhow::{Result, bail};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    Light,
    Dark,
}

impl Variant {
    pub fn is_dark(self) -> bool {
        self == Variant::Dark
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Theme {
    pub metadata: Metadata,
    pub colors: Colors,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Metadata {
    pub id: String,
    pub name: String,
    pub variant: Variant,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub author: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub version: Option<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Colors {
    pub primary: PrimaryColors,
    pub surface: SurfaceColors,
    pub interactive: InteractiveColors,
    pub status: StatusColors,
    pub syntax: SyntaxColors,
    /// Every other section (`pr`, `chat`, `markdown`, `tools`, `loading`, `charts`,
    /// `header`, `buttons`, ...), kept as raw JSON.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrimaryColors {
    pub base: String,
    pub foreground: String,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub hover: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub active: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub muted: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub emphasis: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceColors {
    pub background: String,
    pub foreground: String,
    pub muted: String,
    pub muted_foreground: String,
    pub elevated: String,
    pub elevated_foreground: String,
    pub subtle: String,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub overlay: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveColors {
    pub border: String,
    pub selection: String,
    pub selection_foreground: String,
    pub focus_ring: String,
    pub hover: String,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub border_hover: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub border_focus: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub focus: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub active: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusColors {
    pub error: String,
    pub error_foreground: String,
    pub error_background: String,
    pub error_border: String,
    pub warning: String,
    pub warning_foreground: String,
    pub warning_background: String,
    pub warning_border: String,
    pub success: String,
    pub success_foreground: String,
    pub success_background: String,
    pub success_border: String,
    pub info: String,
    pub info_foreground: String,
    pub info_background: String,
    pub info_border: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyntaxColors {
    pub base: SyntaxBase,
    /// Token overrides in document order (the order matters: `generateSyntaxTokens`
    /// spreads them over the defaults). A non-object value counts as empty.
    #[serde(default)]
    pub tokens: OrderedMap,
    #[serde(default)]
    pub highlights: OrderedMap,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub languages: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyntaxBase {
    pub background: String,
    pub foreground: String,
    pub comment: String,
    pub keyword: String,
    pub string: String,
    pub number: String,
    pub function: String,
    pub variable: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub operator: String,
}

/// A JSON object that keeps its key order (later duplicate keys replace the
/// value in place, as `JSON.parse` does).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrderedMap(pub Vec<(String, Value)>);

impl OrderedMap {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// A string entry, if present and a string.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }
}

impl<'de> Deserialize<'de> for OrderedMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderedVisitor;
        impl<'de> Visitor<'de> for OrderedVisitor {
            type Value = OrderedMap;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedMap, A::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    match out.iter_mut().find(|(key, _)| *key == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(OrderedMap(out))
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<OrderedMap, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(OrderedMap::default())
            }
            fn visit_unit<E>(self) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
            fn visit_none<E>(self) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
            fn visit_bool<E>(self, _: bool) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
            fn visit_i64<E>(self, _: i64) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
            fn visit_u64<E>(self, _: u64) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
            fn visit_f64<E>(self, _: f64) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
            fn visit_str<E>(self, _: &str) -> Result<OrderedMap, E> {
                Ok(OrderedMap::default())
            }
        }
        deserializer.deserialize_any(OrderedVisitor)
    }
}

impl Serialize for OrderedMap {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

fn lenient<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}

fn lenient_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    })
}

impl Theme {
    /// Parses and validates a theme JSON document the way the React app accepts
    /// custom themes (`isValidTheme`). Like the app, it does not fill in `pr`
    /// colours; call [`Theme::with_pr_colors`] for that (built-in presets have it applied).
    pub fn from_json(json: &str) -> Result<Theme> {
        let theme: Theme = serde_json::from_str(json)?;
        theme.validate()?;
        Ok(theme)
    }

    /// The non-empty checks of `isValidTheme` that typing alone does not cover.
    pub fn validate(&self) -> Result<()> {
        let c = &self.colors;
        let (p, s, i, st, b) = (
            &c.primary,
            &c.surface,
            &c.interactive,
            &c.status,
            &c.syntax.base,
        );
        let highlight = |key: &str| c.syntax.highlights.get_str(key).unwrap_or("");
        let required: [(&str, &str); 45] = [
            ("metadata.id", &self.metadata.id),
            ("metadata.name", &self.metadata.name),
            ("primary.base", &p.base),
            ("primary.foreground", &p.foreground),
            ("surface.background", &s.background),
            ("surface.foreground", &s.foreground),
            ("surface.muted", &s.muted),
            ("surface.mutedForeground", &s.muted_foreground),
            ("surface.elevated", &s.elevated),
            ("surface.elevatedForeground", &s.elevated_foreground),
            ("surface.subtle", &s.subtle),
            ("interactive.border", &i.border),
            ("interactive.selection", &i.selection),
            ("interactive.selectionForeground", &i.selection_foreground),
            ("interactive.focusRing", &i.focus_ring),
            ("interactive.hover", &i.hover),
            ("status.error", &st.error),
            ("status.errorForeground", &st.error_foreground),
            ("status.errorBackground", &st.error_background),
            ("status.errorBorder", &st.error_border),
            ("status.warning", &st.warning),
            ("status.warningForeground", &st.warning_foreground),
            ("status.warningBackground", &st.warning_background),
            ("status.warningBorder", &st.warning_border),
            ("status.success", &st.success),
            ("status.successForeground", &st.success_foreground),
            ("status.successBackground", &st.success_background),
            ("status.successBorder", &st.success_border),
            ("status.info", &st.info),
            ("status.infoForeground", &st.info_foreground),
            ("status.infoBackground", &st.info_background),
            ("status.infoBorder", &st.info_border),
            ("syntax.base.background", &b.background),
            ("syntax.base.foreground", &b.foreground),
            ("syntax.base.keyword", &b.keyword),
            ("syntax.base.string", &b.string),
            ("syntax.base.number", &b.number),
            ("syntax.base.function", &b.function),
            ("syntax.base.variable", &b.variable),
            ("syntax.base.type", &b.type_),
            ("syntax.base.comment", &b.comment),
            ("syntax.base.operator", &b.operator),
            ("syntax.highlights.diffAdded", highlight("diffAdded")),
            ("syntax.highlights.diffRemoved", highlight("diffRemoved")),
            ("syntax.highlights.lineNumber", highlight("lineNumber")),
        ];
        for (path, value) in required {
            if crate::js::trim(value).is_empty() {
                bail!("theme is missing a non-empty `{path}`");
            }
        }
        Ok(())
    }

    /// Port of `withPrColors` (`themes/prColors.ts`): fills `colors.pr` when the
    /// theme has none.
    pub fn with_pr_colors(mut self) -> Theme {
        if self.colors.extra.get("pr").is_some_and(crate::js::truthy) {
            return self;
        }
        let c = &self.colors;
        let tokens = &c.syntax.tokens;
        let merged = [
            tokens.get("className"),
            tokens.get("enum"),
            tokens.get("variableGlobal"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain([c.syntax.base.keyword.as_str()])
        .find(|v| !crate::js::trim(v).is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| default_merged(self.metadata.variant).to_owned());
        let pr = serde_json::json!({
            "open": c.status.success,
            "draft": c.surface.muted_foreground,
            "blocked": c.status.warning,
            "merged": merged,
            "closed": c.status.error,
        });
        self.colors.extra.insert("pr".to_owned(), pr);
        self
    }
}

pub(crate) fn default_merged(variant: Variant) -> &'static str {
    if variant.is_dark() {
        "#8957e5"
    } else {
        "#8250df"
    }
}
