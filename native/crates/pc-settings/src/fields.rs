//! The UI-settings field catalogue and React's per-field normalisation.
//!
//! Sources (under `packages/`):
//! - `web/server/lib/pi/ui-settings-store.js`: which keys the server stores
//!   (`PORTABLE_FIELDS` travel with `settings.json`, `LOCAL_FIELDS` stay on
//!   one host) and what it refuses.
//! - `ui/src/lib/persistence/settingsSanitizers.ts` (`sanitizeWebSettings`) and
//!   `settingsFieldSanitizers.ts`: what the client accepts from a payload.
//!
//! The server stores only allowlisted keys, so a key outside both lists never
//! reaches the document; the client keeps every key it was *sent* (see
//! `SettingsDoc` in `model.rs`) so a newer server's keys survive write-back.

use serde_json::{Map, Number, Value};

/// Settings that travel with `settings.json` between hosts.
pub const PORTABLE_FIELDS: &[&str] = &[
    "themeId",
    "useSystemTheme",
    "themeVariant",
    "lightThemeId",
    "darkThemeId",
    "splashBgLight",
    "splashFgLight",
    "splashBgDark",
    "splashFgDark",
    "showDeletionDialog",
    "nativeNotificationsEnabled",
    "notificationMode",
    "notifyOnCompletion",
    "notifyOnError",
    "notifyOnInputNeeded",
    "summarizeLastMessage",
    "summaryThreshold",
    "summaryLength",
    "maxLastMessageLength",
    "usageAutoRefresh",
    "usageRefreshIntervalMs",
    "usageDisplayMode",
    "usageShowPredValues",
    "usageDropdownProviders",
    "usageSelectedModels",
    "usageCollapsedFamilies",
    "usageExpandedFamilies",
    "usageModelGroups",
    "autoDeleteEnabled",
    "autoSaveEnabled",
    "autoDeleteAfterDays",
    "sessionRetentionAction",
    "defaultModel",
    "defaultVariant",
    "smallModelUseDefault",
    "smallModelOverride",
    "walkthroughModelOverride",
    "followUpBehavior",
    "queueModeEnabled",
    "zenModel",
    "gitProviderId",
    "gitModelId",
    "timeFormatPreference",
    "weekStartPreference",
    "sidebarViewMode",
    "sidebarAutoSettleAfterDays",
    "sessionAutoArchiveAfterDays",
    "sessionAutoDeleteAfterDays",
    "expandedEditorToolbar",
    "wrapLinesByDefault",
    "fontSize",
    "terminalFontSize",
    "editorFontSize",
    "uiFont",
    "monoFont",
    "padding",
    "cornerRadius",
    "inputBarOffset",
    "shortcutOverrides",
    "commandTriggers",
    "favoriteModels",
    "hiddenModels",
    "collapsedModelProviders",
    "recentModels",
    "recentAgents",
    "recentEfforts",
    "diffLayoutPreference",
    "showAllAgentResponses",
    "gitChangesViewMode",
    "filesViewShowGitignored",
    "messageLimit",
    "responseStyleEnabled",
    "responseStylePreset",
    "responseStyleCustomInstructions",
    "draftStarters",
    "draftStartersVisible",
    "draftStartersScheduleTaskAdded",
    "draftWallpaper",
    "draftWallpaperMotion",
    "draftWallpaperPicture",
    "draftWallpaperInSessions",
    "draftWallpaperImageVersion",
    "autoCreateWorktree",
    "globalBehaviorPrompt",
    "skillCatalogs",
    "messageStreamTransport",
];

/// Settings that describe one host or device; the server keeps them in
/// `runtime-state.json`.
pub const LOCAL_FIELDS: &[&str] = &[
    "lastDirectory",
    "homeDirectory",
    "projects",
    "activeProjectId",
    "sandboxDefaults",
    "securityScopedBookmarks",
    "pinnedDirectories",
    "openInAppId",
    "terminalShell",
    "terminalLoginShells",
    "desktopLanAccessEnabled",
    "desktopKeepAwakeEnabled",
    "desktopProcessPerformanceRecordingEnabled",
    "desktopMinimizeToTrayEnabled",
    "desktopCloseToTrayEnabled",
    "desktopMacMenuBarEnabled",
    "desktopUpdateChannel",
    "serverUpdateChannel",
    "desktopWindowState",
    "desktopLocalPort",
    "desktopInstallId",
    "desktopHosts",
    "desktopDefaultHostId",
    "desktopInitialHostChoiceCompleted",
    "pwaAppName",
    "pwaOrientation",
    "mobileKeyboardMode",
    "tunnelProvider",
    "tunnelMode",
    "tunnelBootstrapTtlMs",
    "tunnelSessionTtlMs",
    "managedLocalTunnelConfigPath",
    "managedRemoteTunnelHostname",
    "managedRemoteTunnelPresets",
    "managedRemoteTunnelSelectedPresetId",
    "managedRemoteTunnelToken",
    "managedRemoteTunnelPresetTokens",
    "hasManagedRemoteTunnelToken",
    "desktopUiPassword",
    "desktopLocalClientToken",
];

/// Keys the server accepts; anything else is dropped by `PUT`.
pub fn is_known_field(key: &str) -> bool {
    PORTABLE_FIELDS.contains(&key) || LOCAL_FIELDS.contains(&key)
}

/// Whether the server keeps `key` in the host-local file.
pub fn is_local_field(key: &str) -> bool {
    LOCAL_FIELDS.contains(&key)
}

/// Declares a string enum with `parse`, `as_str`, `ALL` and a `Default`.
macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident { $($var:ident = $text:literal),+ $(,)? } default $default:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($var),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$var => $text),+ }
            }

            pub fn parse(value: &str) -> Option<Self> {
                match value { $($text => Some($name::$var),)+ _ => None }
            }

            pub fn from_value(value: &Value) -> Option<Self> {
                value.as_str().and_then(Self::parse)
            }

            pub fn to_value(self) -> Value {
                Value::String(self.as_str().to_owned())
            }
        }

        impl Default for $name {
            fn default() -> Self { $name::$default }
        }
    };
}

str_enum!(
    /// `lib/sidebarViewMode.ts`.
    SidebarViewMode { Workspace = "workspace", Folder = "folder", Timeline = "timeline", Threads = "threads" }
    default Workspace
);
str_enum!(
    /// `timeFormatPreference`.
    TimeFormat { Auto = "auto", Hour12 = "12h", Hour24 = "24h" } default Auto
);
str_enum!(
    /// `weekStartPreference`.
    WeekStart { Auto = "auto", Sunday = "sunday", Monday = "monday" } default Auto
);
str_enum!(
    /// `diffLayoutPreference`.
    DiffLayout { Dynamic = "dynamic", Inline = "inline", SideBySide = "side-by-side" } default Inline
);
str_enum!(
    /// `gitChangesViewMode`.
    ChangesViewMode { Flat = "flat", Tree = "tree" } default Flat
);
str_enum!(
    /// `notificationMode`.
    NotificationMode { Always = "always", HiddenOnly = "hidden-only" } default HiddenOnly
);
str_enum!(
    /// `followUpBehavior` (`stores/messageQueueStore.ts`).
    FollowUpBehavior { Steer = "steer", Queue = "queue" } default Queue
);
str_enum!(
    /// `sessionRetentionAction`.
    RetentionAction { Archive = "archive", Delete = "delete" } default Archive
);
str_enum!(
    /// `lib/wallpaper.ts`.
    Wallpaper {
        None = "none", Dither = "dither", Ascii = "ascii", Halftone = "halftone",
        Strands = "strands", Grain = "grain"
    } default None
);
str_enum!(
    /// `mobileKeyboardMode`.
    MobileKeyboardMode { Native = "native", ResizeContent = "resize-content" } default ResizeContent
);
str_enum!(
    /// `messageStreamTransport`.
    StreamTransport { Auto = "auto", Ws = "ws", Sse = "sse" } default Auto
);
str_enum!(
    /// `usageDisplayMode`.
    UsageDisplayMode { Usage = "usage", Remaining = "remaining" } default Usage
);

/// Font ids of `lib/fontOptions.ts`.
pub const UI_FONTS: &[&str] = &[
    "inter",
    "geist-sans",
    "atkinson-hyperlegible",
    "source-sans-3",
    "roboto",
    "noto-sans",
    "dm-sans",
    "manrope",
    "system",
];
pub const MONO_FONTS: &[&str] = &[
    "jetbrains-mono",
    "fira-code",
    "geist-mono",
    "commit-mono",
    "source-code-pro",
    "cascadia-code",
    "roboto-mono",
    "iosevka",
    "system-mono",
];
pub const DEFAULT_UI_FONT: &str = "system";
pub const DEFAULT_MONO_FONT: &str = "system-mono";

/// `lib/terminalShell.ts`.
pub const TERMINAL_SHELLS: &[&str] = &[
    "auto",
    "bash",
    "zsh",
    "sh",
    "fish",
    "pwsh",
    "powershell",
    "cmd",
    "dash",
    "ksh",
    "nu",
];

/// A number as JSON the way `JSON.stringify` writes it (`1`, not `1.0`).
pub fn num(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        Value::Number(Number::from(value as i64))
    } else {
        Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// `Math.round`: halves go toward positive infinity.
pub fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

pub(crate) fn finite(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}

fn non_empty_str(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

/// `sanitizeStringArray`: strings, non-empty, de-duplicated in order.
pub fn sanitize_string_array(value: &Value) -> Option<Vec<String>> {
    let list = value.as_array()?;
    let mut out: Vec<String> = Vec::new();
    for entry in list {
        if let Some(s) = non_empty_str(entry)
            && !out.iter().any(|seen| seen == s)
        {
            out.push(s.to_owned());
        }
    }
    Some(out)
}

/// `sanitizeShortcutOverrides`: trimmed non-empty keys and combos.
pub fn sanitize_shortcut_overrides(value: &Value) -> Option<Map<String, Value>> {
    let object = value.as_object()?;
    let mut out = Map::new();
    for (key, combo) in object {
        let key = key.trim();
        let combo = combo.as_str().map(str::trim).unwrap_or("");
        if key.is_empty() || combo.is_empty() {
            continue;
        }
        out.insert(key.to_owned(), Value::String(combo.to_owned()));
    }
    Some(out)
}

/// `sanitizeModelRefs`: `{ providerID, modelID }` pairs (note the capital
/// `ID`: these lists predate the Pi rename), trimmed, unique, capped.
pub fn sanitize_model_refs(value: &Value, limit: usize) -> Option<Vec<Value>> {
    let list = value.as_array()?;
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for entry in list {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let provider = object
            .get("providerID")
            .and_then(Value::as_str)
            .map_or("", str::trim);
        let model = object
            .get("modelID")
            .and_then(Value::as_str)
            .map_or("", str::trim);
        if provider.is_empty() || model.is_empty() {
            continue;
        }
        let key = format!("{provider}/{model}");
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let mut item = Map::new();
        item.insert("providerID".into(), Value::String(provider.to_owned()));
        item.insert("modelID".into(), Value::String(model.to_owned()));
        out.push(Value::Object(item));
        if out.len() >= limit {
            break;
        }
    }
    Some(out)
}

/// `sanitizeRecentEfforts`: per-key lists capped at 5; `None` when empty.
pub fn sanitize_recent_efforts(value: &Value) -> Option<Map<String, Value>> {
    let object = value.as_object()?;
    let mut out = Map::new();
    for (key, variants) in object {
        if key.is_empty() {
            continue;
        }
        let Some(list) = sanitize_string_array(variants) else {
            continue;
        };
        if !list.is_empty() {
            out.insert(
                key.clone(),
                Value::Array(list.into_iter().take(5).map(Value::String).collect()),
            );
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `sanitizeSkillCatalogs` (legacy): `{ id, label, source, subpath? }`.
pub fn sanitize_skill_catalogs(value: &Value) -> Option<Vec<Value>> {
    let list = value.as_array()?;
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for entry in list {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map_or("", str::trim)
                .to_owned()
        };
        let (id, label, source, subpath) =
            (text("id"), text("label"), text("source"), text("subpath"));
        if id.is_empty() || label.is_empty() || source.is_empty() || seen.contains(&id) {
            continue;
        }
        seen.push(id.clone());
        let mut item = Map::new();
        item.insert("id".into(), Value::String(id));
        item.insert("label".into(), Value::String(label));
        item.insert("source".into(), Value::String(source));
        if !subpath.is_empty() {
            item.insert("subpath".into(), Value::String(subpath));
        }
        out.push(Value::Object(item));
    }
    Some(out)
}

/// `normalizeIconBackground`: `#rgb` or `#rrggbb`, lowercased.
pub fn normalize_icon_background(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    let digits = text.strip_prefix('#')?;
    let hex = digits.chars().all(|c| c.is_ascii_hexdigit());
    ((digits.len() == 3 || digits.len() == 6) && hex).then(|| text.to_ascii_lowercase())
}

/// `isSessionRetentionDaysSetting`: whole days 0..=365.
pub fn is_retention_days(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|n| n.fract() == 0.0 && (0.0..=f64::from(MAX_RETENTION_DAYS)).contains(&n))
}

pub const MAX_RETENTION_DAYS: u32 = 365;

fn string_list_map(value: &Value) -> Option<Map<String, Value>> {
    let object = value.as_object()?;
    let mut out = Map::new();
    for (key, list) in object {
        if let Some(items) = list.as_array() {
            let strings = items
                .iter()
                .filter(|e| e.is_string())
                .cloned()
                .collect::<Vec<_>>();
            out.insert(key.clone(), Value::Array(strings));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `sanitizeWebSettings`, one field. `None` means React drops the field (an
/// invalid value, or a key the client does not read). Valid values come back
/// normalised (clamped, trimmed, lower-cased) exactly as React stores them.
pub fn sanitize_field(key: &str, value: &Value) -> Option<Value> {
    use crate::model::{sanitize_command_triggers, sanitize_projects};
    let some_string = |v: &Value| non_empty_str(v).map(|s| Value::String(s.to_owned()));
    let boolean = |v: &Value| v.as_bool().map(Value::Bool);
    let number = |v: &Value| finite(v).map(num);
    let in_list = |v: &Value, list: &[&str]| {
        v.as_str()
            .filter(|s| list.contains(s))
            .map(|s| Value::String(s.to_owned()))
    };
    match key {
        "themeId"
        | "lightThemeId"
        | "darkThemeId"
        | "lastDirectory"
        | "homeDirectory"
        | "activeProjectId"
        | "defaultModel"
        | "defaultVariant"
        | "smallModelOverride"
        | "walkthroughModelOverride"
        | "openInAppId" => some_string(value),
        "useSystemTheme"
        | "desktopLanAccessEnabled"
        | "desktopKeepAwakeEnabled"
        | "desktopProcessPerformanceRecordingEnabled"
        | "desktopMinimizeToTrayEnabled"
        | "desktopMacMenuBarEnabled"
        | "draftStartersVisible"
        | "draftWallpaperMotion"
        | "draftWallpaperPicture"
        | "draftWallpaperInSessions"
        | "draftStartersScheduleTaskAdded"
        | "autoDeleteEnabled"
        | "autoSaveEnabled"
        | "smallModelUseDefault"
        | "autoCreateWorktree"
        | "showDeletionDialog"
        | "nativeNotificationsEnabled"
        | "notifyOnCompletion"
        | "notifyOnError"
        | "notifyOnInputNeeded"
        | "summarizeLastMessage"
        | "usageAutoRefresh"
        | "usageShowPredValues"
        | "expandedEditorToolbar"
        | "wrapLinesByDefault"
        | "showAllAgentResponses"
        | "filesViewShowGitignored" => boolean(value),
        "themeVariant" => in_list(value, &["light", "dark"]),
        "desktopUpdateChannel" | "serverUpdateChannel" => in_list(value, &["stable", "rc"]),
        "projects" => sanitize_projects(value)
            .map(|list| Value::Array(list.iter().map(crate::model::Project::to_value).collect())),
        "securityScopedBookmarks" => value.as_array().map(|list| {
            Value::Array(
                list.iter()
                    .filter(|e| non_empty_str(e).is_some())
                    .cloned()
                    .collect(),
            )
        }),
        "pinnedDirectories" => sanitize_string_array(value)
            .map(|list| Value::Array(list.into_iter().map(Value::String).collect())),
        "draftStarters" => value.is_array().then(|| value.clone()),
        "draftWallpaper" => Wallpaper::from_value(value).map(Wallpaper::to_value),
        // null is a saved "no picture", so it is kept.
        "draftWallpaperImageVersion" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                value
                    .as_str()
                    .filter(|s| is_image_version(s))
                    .map(|s| Value::String(s.to_owned()))
            }
        }
        "autoDeleteAfterDays"
        | "usageRefreshIntervalMs"
        | "tunnelSessionTtlMs"
        | "fontSize"
        | "terminalFontSize"
        | "editorFontSize"
        | "padding"
        | "cornerRadius"
        | "inputBarOffset" => number(value),
        "sessionRetentionAction" => {
            RetentionAction::from_value(value).map(RetentionAction::to_value)
        }
        "tunnelProvider" => value
            .as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .map(Value::String),
        // Stored "quick" modes from older versions are dropped.
        "tunnelMode" => value
            .as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s == "managed-remote" || s == "managed-local")
            .map(Value::String),
        "tunnelBootstrapTtlMs" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                number(value)
            }
        }
        "managedLocalTunnelConfigPath" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                value.as_str().map(|s| {
                    let t = s.trim();
                    if t.is_empty() {
                        Value::Null
                    } else {
                        Value::String(t.to_owned())
                    }
                })
            }
        }
        "managedRemoteTunnelHostname" => value.as_str().map(|s| Value::String(s.trim().to_owned())),
        "managedRemoteTunnelToken" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                value.as_str().map(|s| Value::String(s.trim().to_owned()))
            }
        }
        "followUpBehavior" => FollowUpBehavior::from_value(value).map(FollowUpBehavior::to_value),
        "notificationMode" => NotificationMode::from_value(value).map(NotificationMode::to_value),
        "summaryThreshold" => finite(value).map(|n| num(js_round(n).max(0.0))),
        "summaryLength" | "maxLastMessageLength" => {
            finite(value).map(|n| num(js_round(n).max(10.0)))
        }
        "usageDisplayMode" => UsageDisplayMode::from_value(value).map(UsageDisplayMode::to_value),
        "usageDropdownProviders" => value.as_array().map(|list| {
            Value::Array(
                list.iter()
                    .filter(|e| non_empty_str(e).is_some())
                    .cloned()
                    .collect(),
            )
        }),
        "usageSelectedModels" | "usageCollapsedFamilies" | "usageExpandedFamilies" => {
            string_list_map(value).map(Value::Object)
        }
        "usageModelGroups" => value
            .as_object()
            .filter(|o| !o.is_empty())
            .map(|o| Value::Object(o.clone())),
        "timeFormatPreference" => TimeFormat::from_value(value).map(TimeFormat::to_value),
        "weekStartPreference" => WeekStart::from_value(value).map(WeekStart::to_value),
        "sidebarViewMode" => SidebarViewMode::from_value(value).map(SidebarViewMode::to_value),
        // Retired: the server reads it once to migrate to auto-archive.
        "sidebarAutoSettleAfterDays" => value
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (0.0..=90.0).contains(n))
            .map(num),
        "sessionAutoArchiveAfterDays" | "sessionAutoDeleteAfterDays" => {
            is_retention_days(value).then(|| value.clone())
        }
        "terminalShell" => in_list(value, TERMINAL_SHELLS),
        "terminalLoginShells" => value.as_array().map(|list| {
            let mut out: Vec<Value> = Vec::new();
            for e in list {
                if e.as_str().is_some_and(|s| TERMINAL_SHELLS.contains(&s)) && !out.contains(e) {
                    out.push(e.clone());
                }
            }
            Value::Array(out)
        }),
        "uiFont" => in_list(value, UI_FONTS),
        "monoFont" => in_list(value, MONO_FONTS),
        "pwaAppName" => value.as_str().map(|s| Value::String(normalize_pwa_name(s))),
        "mobileKeyboardMode" => {
            MobileKeyboardMode::from_value(value).map(MobileKeyboardMode::to_value)
        }
        "shortcutOverrides" => sanitize_shortcut_overrides(value).map(Value::Object),
        "commandTriggers" => sanitize_command_triggers(value).map(|list| {
            Value::Array(
                list.iter()
                    .map(crate::model::CommandTrigger::to_value)
                    .collect(),
            )
        }),
        "favoriteModels" => sanitize_model_refs(value, 50).map(Value::Array),
        // Hiding every model of a large catalogue must not push other
        // providers' entries past the cap; the server's 2 MB limit is the bound.
        "hiddenModels" => sanitize_model_refs(value, 10_000).map(Value::Array),
        "recentModels" => sanitize_model_refs(value, 10).map(Value::Array),
        "collapsedModelProviders" => sanitize_string_array(value)
            .map(|list| Value::Array(list.into_iter().map(Value::String).collect())),
        "recentAgents" => sanitize_string_array(value)
            .map(|list| Value::Array(list.into_iter().take(10).map(Value::String).collect())),
        "recentEfforts" => sanitize_recent_efforts(value).map(Value::Object),
        "diffLayoutPreference" => DiffLayout::from_value(value).map(DiffLayout::to_value),
        "gitChangesViewMode" => ChangesViewMode::from_value(value).map(ChangesViewMode::to_value),
        "skillCatalogs" => sanitize_skill_catalogs(value).map(Value::Array),
        "zenModel" | "gitProviderId" | "gitModelId" => some_string(value),
        "messageStreamTransport" => {
            StreamTransport::from_value(value).map(StreamTransport::to_value)
        }
        _ => None,
    }
}

/// `isWallpaperImageVersion`: 16 lowercase hex digits.
pub fn is_image_version(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `normalizePwaName` (`lib/pwaKeys.ts`) keeps a short single-line name.
fn normalize_pwa_name(value: &str) -> String {
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(64).collect()
}

/// `sanitizeWebSettings`: the fields of `raw` React would keep, normalised.
/// Keys React does not read (or whose value is invalid) are absent.
pub fn sanitize_document(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in raw {
        if let Some(clean) = sanitize_field(key, value) {
            out.insert(key.clone(), clean);
        }
    }
    // `queueModeEnabled` is read only when `followUpBehavior` is invalid.
    if !out.contains_key("followUpBehavior")
        && let Some(legacy) = raw.get("queueModeEnabled").and_then(Value::as_bool)
    {
        let behavior = if legacy {
            FollowUpBehavior::Queue
        } else {
            FollowUpBehavior::Steer
        };
        out.insert("followUpBehavior".into(), behavior.to_value());
    }
    out
}

/// `normalizeFollowUpBehavior`: `immediate` was removed and means `steer`.
pub fn normalize_follow_up(
    value: Option<&Value>,
    legacy_queue_mode: Option<bool>,
) -> FollowUpBehavior {
    if value.and_then(Value::as_str) == Some("immediate") {
        return FollowUpBehavior::Steer;
    }
    if let Some(parsed) = value.and_then(FollowUpBehavior::from_value) {
        return parsed;
    }
    match legacy_queue_mode {
        Some(false) => FollowUpBehavior::Steer,
        _ => FollowUpBehavior::Queue,
    }
}
