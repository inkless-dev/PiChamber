//! The Pi settings snapshot and the PiChamber defaults sidecar:
//! `GET /api/pi/settings`, `PUT /api/pi/settings/pi` and
//! `PUT /api/pi/settings/defaults`. Port of `PiSettingsSnapshot` and friends
//! in `packages/ui/src/lib/pi/protocol.ts`, and of the sidecar rules in
//! `web/server/lib/pi/settings-store.js`.
//!
//! The Defaults page edits the sidecar (`pichamber`), not the UI-settings
//! document: model, thinking, thinking per model, small and walkthrough
//! models, retry limit and the extension UI mode. The server merges a patch
//! and answers the full sidecar, so [`apply_update`] only predicts it for an
//! optimistic render.

use std::collections::BTreeMap;

use pc_protocol::{ModelRef, ThinkingLevel};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const DEFAULT_RETRY_LIMIT: u32 = 3;
pub const MAX_RETRY_LIMIT: u32 = 10;

/// How extensions draw their UI. `terminal` (the default) reports Pi's TUI
/// mode so `ctx.ui.custom()` components render; `dialogs` reports RPC mode.
/// Applies to sessions started after a change.
pub const EXTENSION_UI_MODES: &[&str] = &["terminal", "dialogs"];

/// `PiSettingsSnapshot['pichamber']`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiChamberDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thinking: Option<ThinkingLevel>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub default_thinking_by_model: BTreeMap<String, ThinkingLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub small_model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walkthrough_model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_retry_limit: Option<u32>,
    /// Unset means `terminal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension_ui: Option<String>,
}

impl PiChamberDefaults {
    /// The retry limit shown when none is stored.
    pub fn retry_limit(&self) -> u32 {
        self.default_retry_limit.unwrap_or(DEFAULT_RETRY_LIMIT)
    }

    /// The effective extension UI mode.
    pub fn extension_ui_mode(&self) -> &str {
        self.extension_ui.as_deref().unwrap_or("terminal")
    }
}

/// One side of Pi's own settings (`global` or `project`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiScopeSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thinking: Option<ThinkingLevel>,
    /// `ask`, `always` or `never` (global only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_project_trust: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted: Option<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub denied: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_trust: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PiSettings {
    #[serde(default)]
    pub global: PiScopeSettings,
    #[serde(default)]
    pub project: PiScopeSettings,
}

/// `GET /api/pi/settings` (`PiSettingsSnapshot`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PiSettingsSnapshot {
    pub pi: PiSettings,
    pub pichamber: PiChamberDefaults,
    /// The daemon saved the file but active runtimes await an idle edge.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deferred: bool,
}

/// `PUT /api/pi/settings/pi` body (`PiSettingsUpdateInput`). `scope` is
/// `global` or `project`; `null` clears a value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiSettingsUpdate {
    pub scope: String,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_model: Option<Option<ModelRef>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_thinking: Option<Option<ThinkingLevel>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub trust: Option<Option<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

/// `PUT /api/pi/settings/pi` answer (`PiSettingsUpdateResponse`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PiSettingsUpdated {
    pub pi: PiSettings,
    #[serde(default, skip_serializing_if = "is_false")]
    pub deferred: bool,
}

/// `PUT /api/pi/settings/defaults` answer.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DefaultsSaved {
    pub pichamber: PiChamberDefaults,
}

/// `PiChamberDefaultsUpdateInput`. A field left `None` is not sent; `Some(None)`
/// sends `null` to clear it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultsUpdate {
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_model: Option<Option<ModelRef>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_thinking: Option<Option<ThinkingLevel>>,
    /// `Some(None)` clears the whole map; a per-key `None` deletes that model.
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_thinking_by_model: Option<Option<BTreeMap<String, Option<ThinkingLevel>>>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub small_model: Option<Option<ModelRef>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub walkthrough_model: Option<Option<ModelRef>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_retry_limit: Option<Option<u32>>,
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub extension_ui: Option<Option<String>>,
}

/// Serde for `Option<Option<T>>`: absent / `null` / value.
mod double_option {
    use super::*;

    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            None => serializer.serialize_none(),
            Some(inner) => inner.serialize(serializer),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(deserializer).map(Some)
    }
}

/// Why an update is refused before sending (the server answers 400
/// `PI_SETTINGS_INVALID` for each).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DefaultsError {
    #[error("a model reference needs a provider and a model")]
    InvalidModel,
    #[error("the retry limit must be a whole number from 0 to {MAX_RETRY_LIMIT}")]
    InvalidRetryLimit,
    #[error("the extension UI mode must be terminal or dialogs")]
    InvalidExtensionUi,
    #[error("a thinking level is not valid for this model key")]
    InvalidThinking,
}

fn check_model(model: &ModelRef) -> Result<ModelRef, DefaultsError> {
    let (provider, id) = (model.provider_id.trim(), model.model_id.trim());
    if provider.is_empty() || id.is_empty() || provider.len() > 256 || id.len() > 512 {
        return Err(DefaultsError::InvalidModel);
    }
    Ok(ModelRef {
        provider_id: provider.to_owned(),
        model_id: id.to_owned(),
    })
}

/// `parseThinkingModelKey`: `provider/model`, both trimmed and non-empty.
pub fn thinking_model_key(key: &str) -> Option<String> {
    if key.is_empty() || key.len() > 768 {
        return None;
    }
    let separator = key.find('/')?;
    if separator == 0 || separator >= key.len() - 1 {
        return None;
    }
    let (provider, model) = (key[..separator].trim(), key[separator + 1..].trim());
    if provider.is_empty() || model.is_empty() || provider.len() > 256 || model.len() > 512 {
        return None;
    }
    Some(format!("{provider}/{model}"))
}

/// The key of a model in `defaultThinkingByModel`.
pub fn thinking_key_of(model: &ModelRef) -> String {
    format!("{}/{}", model.provider_id, model.model_id)
}

fn valid_level(level: &ThinkingLevel) -> bool {
    !matches!(level, ThinkingLevel::Other(_))
}

/// Validates `update` as the server's `normalize` would.
pub fn validate_update(update: &DefaultsUpdate) -> Result<(), DefaultsError> {
    for model in [
        &update.default_model,
        &update.small_model,
        &update.walkthrough_model,
    ]
    .into_iter()
    .flatten()
    .flatten()
    {
        check_model(model)?;
    }
    if let Some(Some(level)) = &update.default_thinking
        && !valid_level(level)
    {
        return Err(DefaultsError::InvalidThinking);
    }
    if let Some(Some(limit)) = update.default_retry_limit
        && limit > MAX_RETRY_LIMIT
    {
        return Err(DefaultsError::InvalidRetryLimit);
    }
    if let Some(Some(mode)) = &update.extension_ui
        && !EXTENSION_UI_MODES.contains(&mode.as_str())
    {
        return Err(DefaultsError::InvalidExtensionUi);
    }
    if let Some(Some(map)) = &update.default_thinking_by_model {
        for (key, level) in map {
            if thinking_model_key(key).is_none() {
                return Err(DefaultsError::InvalidThinking);
            }
            if let Some(level) = level
                && !valid_level(level)
            {
                return Err(DefaultsError::InvalidThinking);
            }
        }
    }
    Ok(())
}

/// Predicts the sidecar after `update`, like `createPiSettingsStore().update`:
/// a fallback thinking level with a default model folds into the per-model
/// map, `null` clears, and per-key `null` deletes that model's level.
pub fn apply_update(
    current: &PiChamberDefaults,
    update: &DefaultsUpdate,
) -> Result<PiChamberDefaults, DefaultsError> {
    validate_update(update)?;
    let mut next = current.clone();
    if let Some(model) = &update.default_model {
        next.default_model = model.as_ref().map(check_model).transpose()?;
    }
    if let Some(model) = &update.small_model {
        next.small_model = model.as_ref().map(check_model).transpose()?;
    }
    if let Some(model) = &update.walkthrough_model {
        next.walkthrough_model = model.as_ref().map(check_model).transpose()?;
    }
    if let Some(level) = &update.default_thinking {
        next.default_thinking = level.clone();
    }
    if let Some(limit) = update.default_retry_limit {
        next.default_retry_limit = limit;
    }
    if let Some(mode) = &update.extension_ui {
        next.extension_ui = mode.clone();
    }
    if let Some(patch) = &update.default_thinking_by_model {
        match patch {
            None => next.default_thinking_by_model.clear(),
            Some(map) => {
                for (key, level) in map {
                    let key = thinking_model_key(key).ok_or(DefaultsError::InvalidThinking)?;
                    match level {
                        None => {
                            next.default_thinking_by_model.remove(&key);
                        }
                        Some(level) => {
                            next.default_thinking_by_model.insert(key, level.clone());
                        }
                    }
                }
            }
        }
    }
    // A fallback level with a default model is stored for that model.
    if let (Some(level), Some(model)) = (next.default_thinking.clone(), next.default_model.clone())
    {
        next.default_thinking_by_model
            .entry(thinking_key_of(&model))
            .or_insert(level);
        next.default_thinking = None;
    }
    Ok(next)
}

/// The thinking level to use for `model`: its own entry, else the fallback.
pub fn thinking_for(defaults: &PiChamberDefaults, model: &ModelRef) -> Option<ThinkingLevel> {
    defaults
        .default_thinking_by_model
        .get(&thinking_key_of(model))
        .or(defaults.default_thinking.as_ref())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(p: &str, m: &str) -> ModelRef {
        ModelRef {
            provider_id: p.into(),
            model_id: m.into(),
        }
    }

    #[test]
    fn snapshot_decodes_the_server_shape() {
        let snapshot: PiSettingsSnapshot = serde_json::from_str(
            r#"{"pi":{"global":{"defaultProvider":"a","defaultThinking":"high","defaultProjectTrust":"ask"},
                "project":{"trusted":false,"requiresTrust":true}},
              "pichamber":{"version":1,"defaultModel":{"providerId":"a","modelId":"m"},
                "defaultThinkingByModel":{"a/m":"low"},"defaultRetryLimit":5,"extensionUi":"dialogs"}}"#,
        )
        .unwrap();
        assert_eq!(snapshot.pichamber.default_model, Some(model("a", "m")));
        assert_eq!(snapshot.pichamber.retry_limit(), 5);
        assert_eq!(snapshot.pichamber.extension_ui_mode(), "dialogs");
        assert!(snapshot.pi.project.requires_trust);
        assert_eq!(PiChamberDefaults::default().retry_limit(), 3);
        assert_eq!(PiChamberDefaults::default().extension_ui_mode(), "terminal");
    }

    #[test]
    fn update_serialises_absent_null_and_values() {
        let update = DefaultsUpdate {
            default_model: Some(None),
            default_retry_limit: Some(Some(4)),
            default_thinking_by_model: Some(Some(BTreeMap::from([
                ("a/m".to_owned(), Some(ThinkingLevel::High)),
                ("a/n".to_owned(), None),
            ]))),
            ..Default::default()
        };
        let json: serde_json::Value = serde_json::to_value(&update).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "defaultModel": null,
                "defaultThinkingByModel": { "a/m": "high", "a/n": null },
                "defaultRetryLimit": 4
            })
        );
        let back: DefaultsUpdate = serde_json::from_value(json).unwrap();
        assert_eq!(back, update);
    }

    #[test]
    fn validation_matches_the_server() {
        let bad_model = DefaultsUpdate {
            default_model: Some(Some(model(" ", "m"))),
            ..Default::default()
        };
        assert_eq!(
            validate_update(&bad_model),
            Err(DefaultsError::InvalidModel)
        );
        let bad_retry = DefaultsUpdate {
            default_retry_limit: Some(Some(11)),
            ..Default::default()
        };
        assert_eq!(
            validate_update(&bad_retry),
            Err(DefaultsError::InvalidRetryLimit)
        );
        let bad_ui = DefaultsUpdate {
            extension_ui: Some(Some("tui".into())),
            ..Default::default()
        };
        assert_eq!(
            validate_update(&bad_ui),
            Err(DefaultsError::InvalidExtensionUi)
        );
        let bad_level = DefaultsUpdate {
            default_thinking: Some(Some(ThinkingLevel::Other("ultra".into()))),
            ..Default::default()
        };
        assert_eq!(
            validate_update(&bad_level),
            Err(DefaultsError::InvalidThinking)
        );
        let bad_key = DefaultsUpdate {
            default_thinking_by_model: Some(Some(BTreeMap::from([("nomodel".to_owned(), None)]))),
            ..Default::default()
        };
        assert_eq!(
            validate_update(&bad_key),
            Err(DefaultsError::InvalidThinking)
        );
        assert_eq!(validate_update(&DefaultsUpdate::default()), Ok(()));
    }

    #[test]
    fn thinking_keys_need_provider_and_model() {
        assert_eq!(thinking_model_key("a/m"), Some("a/m".into()));
        assert_eq!(thinking_model_key(" a / m/x "), Some("a/m/x".into()));
        assert_eq!(thinking_model_key("/m"), None);
        assert_eq!(thinking_model_key("a/"), None);
        assert_eq!(thinking_model_key("a"), None);
        assert_eq!(thinking_model_key(""), None);
    }

    #[test]
    fn a_fallback_level_with_a_default_model_moves_into_the_map() {
        let update = DefaultsUpdate {
            default_model: Some(Some(model("a", "m"))),
            default_thinking: Some(Some(ThinkingLevel::High)),
            ..Default::default()
        };
        let next = apply_update(&PiChamberDefaults::default(), &update).unwrap();
        assert_eq!(next.default_thinking, None);
        assert_eq!(
            next.default_thinking_by_model.get("a/m"),
            Some(&ThinkingLevel::High)
        );
        assert_eq!(
            thinking_for(&next, &model("a", "m")),
            Some(ThinkingLevel::High)
        );
        assert_eq!(thinking_for(&next, &model("a", "other")), None);
    }

    #[test]
    fn per_model_levels_merge_delete_and_clear() {
        let start = PiChamberDefaults {
            default_thinking_by_model: BTreeMap::from([
                ("a/m".to_owned(), ThinkingLevel::Low),
                ("a/n".to_owned(), ThinkingLevel::High),
            ]),
            ..Default::default()
        };
        let merge = DefaultsUpdate {
            default_thinking_by_model: Some(Some(BTreeMap::from([
                ("a/m".to_owned(), None),
                ("b/x".to_owned(), Some(ThinkingLevel::Medium)),
            ]))),
            ..Default::default()
        };
        let next = apply_update(&start, &merge).unwrap();
        assert_eq!(
            next.default_thinking_by_model,
            BTreeMap::from([
                ("a/n".to_owned(), ThinkingLevel::High),
                ("b/x".to_owned(), ThinkingLevel::Medium)
            ])
        );
        let clear = DefaultsUpdate {
            default_thinking_by_model: Some(None),
            ..Default::default()
        };
        assert!(
            apply_update(&next, &clear)
                .unwrap()
                .default_thinking_by_model
                .is_empty()
        );
        // Clearing the fallback and the model leaves other fields alone.
        let cleared = DefaultsUpdate {
            default_model: Some(None),
            ..Default::default()
        };
        assert_eq!(
            apply_update(&start, &cleared)
                .unwrap()
                .default_thinking_by_model
                .len(),
            2
        );
    }
}
