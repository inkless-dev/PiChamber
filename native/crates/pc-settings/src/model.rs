//! The settings document and its typed sections.
//!
//! [`SettingsDoc`] wraps the server's allowlisted record
//! (`GET`/`PUT /api/pi/ui-settings`) and keeps *every* key it was sent, so a
//! newer server's or web UI's settings are never dropped. Edits are
//! [`Patch`]es (only the keys that changed, like React's
//! `updateDesktopSettings`); the server merges them key by key, so a key this
//! client does not know is never overwritten by a write-back.
//!
//! Typed sections read the document through React's normalisation
//! (`sanitizeWebSettings` then the store setters' clamps) and fall back to the
//! store defaults of `stores/useUIStore.ts` when a key is absent:
//!
//! | Section | React source |
//! |---|---|
//! | [`Appearance`] | `PiChamberVisualSettings.tsx`, `appearanceAutoSave.ts`, `useUIStore.ts` |
//! | [`UiDefaults`] | `DefaultsSettings.tsx`, `stores/config/defaults.ts` |
//! | [`Behaviour`] | `messageQueueStore.ts`, `SessionRetentionSettings.tsx`, `CommandTriggersSettings.tsx` |
//! | [`Notifications`] | `NotificationSettings.tsx` |
//! | [`Shortcuts`] | `KeyboardShortcutsSettings.tsx` (rules in `shortcuts.rs`) |
//! | [`GitSettings`] | `GitSettings.tsx` |
//! | [`ProjectsSettings`] | `stores/useProjectsStore.ts`, `settingsFieldSanitizers.ts` |

use std::collections::BTreeMap;

use pc_protocol::server::UiSettings;
use serde_json::{Map, Value};

use crate::fields::*;

/// The server refuses a document or patch above this many bytes.
pub const MAX_SETTINGS_BYTES: usize = 2 * 1024 * 1024;

/// A section of the settings UI; used to report what an edit or a read changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    Appearance,
    Defaults,
    Behaviour,
    Notifications,
    Shortcuts,
    Git,
    Projects,
    /// Keys no section above reads (tunnels, desktop shell, unknown keys).
    Other,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Appearance,
        Section::Defaults,
        Section::Behaviour,
        Section::Notifications,
        Section::Shortcuts,
        Section::Git,
        Section::Projects,
        Section::Other,
    ];

    /// Which section renders `key`.
    pub fn of_key(key: &str) -> Section {
        match key {
            "themeId"
            | "useSystemTheme"
            | "themeVariant"
            | "lightThemeId"
            | "darkThemeId"
            | "splashBgLight"
            | "splashFgLight"
            | "splashBgDark"
            | "splashFgDark"
            | "fontSize"
            | "terminalFontSize"
            | "editorFontSize"
            | "uiFont"
            | "monoFont"
            | "padding"
            | "cornerRadius"
            | "inputBarOffset"
            | "sidebarViewMode"
            | "timeFormatPreference"
            | "weekStartPreference"
            | "wrapLinesByDefault"
            | "expandedEditorToolbar"
            | "draftStarters"
            | "draftStartersVisible"
            | "draftStartersScheduleTaskAdded"
            | "draftWallpaper"
            | "draftWallpaperMotion"
            | "draftWallpaperPicture"
            | "draftWallpaperInSessions"
            | "draftWallpaperImageVersion"
            | "terminalShell"
            | "terminalLoginShells"
            | "mobileKeyboardMode"
            | "pwaAppName"
            | "pwaOrientation"
            | "diffLayoutPreference" => Section::Appearance,
            "defaultModel"
            | "defaultVariant"
            | "smallModelUseDefault"
            | "smallModelOverride"
            | "walkthroughModelOverride"
            | "zenModel"
            | "autoCreateWorktree"
            | "messageStreamTransport"
            | "favoriteModels"
            | "hiddenModels"
            | "collapsedModelProviders"
            | "recentModels"
            | "recentAgents"
            | "recentEfforts"
            | "globalBehaviorPrompt"
            | "responseStyleEnabled"
            | "responseStylePreset"
            | "responseStyleCustomInstructions" => Section::Defaults,
            "followUpBehavior"
            | "queueModeEnabled"
            | "showDeletionDialog"
            | "autoDeleteEnabled"
            | "autoSaveEnabled"
            | "autoDeleteAfterDays"
            | "sessionRetentionAction"
            | "sessionAutoArchiveAfterDays"
            | "sessionAutoDeleteAfterDays"
            | "sidebarAutoSettleAfterDays"
            | "showAllAgentResponses"
            | "filesViewShowGitignored"
            | "messageLimit"
            | "commandTriggers"
            | "skillCatalogs" => Section::Behaviour,
            "nativeNotificationsEnabled"
            | "notificationMode"
            | "notifyOnCompletion"
            | "notifyOnError"
            | "notifyOnInputNeeded"
            | "summarizeLastMessage"
            | "summaryThreshold"
            | "summaryLength"
            | "maxLastMessageLength"
            | "usageAutoRefresh"
            | "usageRefreshIntervalMs"
            | "usageDisplayMode"
            | "usageShowPredValues"
            | "usageDropdownProviders"
            | "usageSelectedModels"
            | "usageCollapsedFamilies"
            | "usageExpandedFamilies"
            | "usageModelGroups" => Section::Notifications,
            "shortcutOverrides" => Section::Shortcuts,
            "gitChangesViewMode" | "gitProviderId" | "gitModelId" => Section::Git,
            "projects"
            | "activeProjectId"
            | "lastDirectory"
            | "homeDirectory"
            | "pinnedDirectories"
            | "openInAppId"
            | "sandboxDefaults"
            | "securityScopedBookmarks" => Section::Projects,
            _ => Section::Other,
        }
    }

    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// The sections an operation changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectionSet(u8);

impl SectionSet {
    pub fn insert(&mut self, section: Section) {
        self.0 |= section.bit();
    }

    pub fn contains(self, section: Section) -> bool {
        self.0 & section.bit() != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn union(&mut self, other: SectionSet) {
        self.0 |= other.0;
    }

    pub fn iter(self) -> impl Iterator<Item = Section> {
        Section::ALL.into_iter().filter(move |s| self.contains(*s))
    }
}

/// Why a [`Patch`] cannot be sent. The server answers 400 `Invalid UI
/// settings` for each of these; checking first saves the round trip.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    #[error("`{0}` is not a valid setting value")]
    InvalidValue(String),
    #[error("settings contain a forbidden key or nest too deeply")]
    Forbidden,
    #[error("settings are larger than 2 MB")]
    TooLarge,
}

/// The keys of a change. A value of `null` is stored as `null` (React's
/// "no picture"); a key cannot be removed through the API.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Patch(Map<String, Value>);

impl Patch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.0.insert(key.to_owned(), value);
        self
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.0.insert(key.to_owned(), value);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.0.iter()
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.0.remove(key)
    }

    /// Later keys win: `self` is the older patch.
    pub fn merge(&mut self, newer: Patch) {
        for (key, value) in newer.0 {
            self.0.insert(key, value);
        }
    }

    pub fn to_ui_settings(&self) -> UiSettings {
        UiSettings(self.0.clone())
    }

    pub fn as_map(&self) -> &Map<String, Value> {
        &self.0
    }

    /// The server's `write()` checks (`ui-settings-store.js`).
    pub fn validate(&self) -> Result<(), PatchError> {
        fn forbidden(value: &Value, depth: usize) -> bool {
            if depth > 64 {
                return true;
            }
            match value {
                Value::Array(list) => list.iter().any(|v| forbidden(v, depth + 1)),
                Value::Object(map) => map.iter().any(|(k, v)| {
                    matches!(k.as_str(), "__proto__" | "prototype" | "constructor")
                        || forbidden(v, depth + 1)
                }),
                _ => false,
            }
        }
        if self.0.values().any(|v| forbidden(v, 0)) {
            return Err(PatchError::Forbidden);
        }
        for key in ["desktopUpdateChannel", "serverUpdateChannel"] {
            if let Some(v) = self.0.get(key)
                && !matches!(v.as_str(), Some("stable" | "rc"))
            {
                return Err(PatchError::InvalidValue(key.to_owned()));
            }
        }
        for key in ["sessionAutoArchiveAfterDays", "sessionAutoDeleteAfterDays"] {
            if let Some(v) = self.0.get(key)
                && !is_retention_days(v)
            {
                return Err(PatchError::InvalidValue(key.to_owned()));
            }
        }
        if serde_json::to_vec(&self.0).map_or(0, |b| b.len()) > MAX_SETTINGS_BYTES {
            return Err(PatchError::TooLarge);
        }
        Ok(())
    }
}

/// The settings record: every key the server sent, normalised on read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SettingsDoc {
    raw: Map<String, Value>,
}

impl SettingsDoc {
    pub fn from_map(raw: Map<String, Value>) -> Self {
        Self { raw }
    }

    pub fn from_ui_settings(settings: &UiSettings) -> Self {
        Self::from_map(settings.0.clone())
    }

    pub fn raw(&self) -> &Map<String, Value> {
        &self.raw
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.raw.get(key)
    }

    /// Keys outside the allowlist (a newer server's). They stay in the record
    /// and are never touched by a patch that does not name them.
    pub fn unknown_keys(&self) -> Vec<&str> {
        self.raw
            .keys()
            .map(String::as_str)
            .filter(|k| !is_known_field(k))
            .collect()
    }

    /// Applies an optimistic or confirmed patch.
    pub fn apply(&mut self, patch: &Patch) {
        for (key, value) in patch.iter() {
            self.raw.insert(key.clone(), value.clone());
        }
    }

    /// Sets `key` back to a previous value (`None` removes it).
    pub fn restore(&mut self, key: &str, previous: Option<Value>) {
        match previous {
            Some(value) => {
                self.raw.insert(key.to_owned(), value);
            }
            None => {
                self.raw.remove(key);
            }
        }
    }

    /// React's `sanitizeWebSettings` view of the record.
    pub fn sanitized(&self) -> Map<String, Value> {
        sanitize_document(&self.raw)
    }

    /// The sections whose keys differ between `self` and `other` (compared
    /// raw, so a changed unknown key reports [`Section::Other`]).
    pub fn changed_sections(&self, other: &SettingsDoc) -> SectionSet {
        let mut set = SectionSet::default();
        for (key, value) in &self.raw {
            if other.raw.get(key) != Some(value) {
                set.insert(Section::of_key(key));
            }
        }
        for key in other.raw.keys() {
            if !self.raw.contains_key(key) {
                set.insert(Section::of_key(key));
            }
        }
        set
    }

    pub fn appearance(&self) -> Appearance {
        Appearance::from_doc(self)
    }

    pub fn defaults(&self) -> UiDefaults {
        UiDefaults::from_doc(self)
    }

    pub fn behaviour(&self) -> Behaviour {
        Behaviour::from_doc(self)
    }

    pub fn notifications(&self) -> Notifications {
        Notifications::from_doc(self)
    }

    pub fn shortcuts(&self) -> Shortcuts {
        Shortcuts::from_doc(self)
    }

    pub fn git(&self) -> GitSettings {
        GitSettings::from_doc(self)
    }

    pub fn projects(&self) -> ProjectsSettings {
        ProjectsSettings::from_doc(self)
    }
}

// --- readers -------------------------------------------------------------

struct Reader {
    clean: Map<String, Value>,
}

impl Reader {
    fn new(doc: &SettingsDoc) -> Self {
        Self {
            clean: doc.sanitized(),
        }
    }

    fn bool(&self, key: &str, default: bool) -> bool {
        self.clean
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    fn f64(&self, key: &str, default: f64) -> f64 {
        self.clean
            .get(key)
            .and_then(Value::as_f64)
            .unwrap_or(default)
    }

    fn string(&self, key: &str) -> Option<String> {
        self.clean
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn string_or(&self, key: &str, default: &str) -> String {
        self.string(key).unwrap_or_else(|| default.to_owned())
    }

    fn enum_of<T: Default>(&self, key: &str, parse: fn(&Value) -> Option<T>) -> T {
        self.clean.get(key).and_then(parse).unwrap_or_default()
    }
}

/// `Math.max(lo, Math.min(hi, v))`.
fn clamp(value: f64, lo: f64, hi: f64) -> f64 {
    value.min(hi).max(lo)
}

pub const FONT_SIZE_RANGE: (f64, f64) = (50.0, 200.0);
pub const PADDING_RANGE: (f64, f64) = (50.0, 200.0);
pub const TERMINAL_FONT_RANGE: (f64, f64) = (9.0, 52.0);
pub const EDITOR_FONT_RANGE: (f64, f64) = (9.0, 32.0);
pub const RETENTION_DAYS_RANGE: (f64, f64) = (1.0, 365.0);

/// Appearance, density and layout preferences.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    pub use_system_theme: bool,
    pub theme_id: Option<String>,
    pub theme_variant: Option<String>,
    pub light_theme_id: String,
    pub dark_theme_id: String,
    /// Percent, 50..=200.
    pub font_size: f64,
    pub terminal_font_size: f64,
    pub editor_font_size: f64,
    pub ui_font: String,
    pub mono_font: String,
    /// Spacing percent, 50..=200.
    pub padding: f64,
    pub corner_radius: f64,
    pub input_bar_offset: f64,
    pub sidebar_view_mode: SidebarViewMode,
    pub time_format: TimeFormat,
    pub week_start: WeekStart,
    pub wrap_lines_by_default: bool,
    pub expanded_editor_toolbar: bool,
    pub draft_starters_visible: bool,
    pub draft_wallpaper: Wallpaper,
    pub draft_wallpaper_motion: bool,
    pub draft_wallpaper_picture: bool,
    pub draft_wallpaper_in_sessions: bool,
    /// 16 hex digits naming the uploaded picture; `None` is "no picture".
    pub draft_wallpaper_image_version: Option<String>,
    pub terminal_shell: String,
    pub terminal_login_shells: Vec<String>,
    pub mobile_keyboard_mode: MobileKeyboardMode,
    pub diff_layout: DiffLayout,
}

impl Appearance {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        let r = Reader::new(doc);
        let (fs, pd) = (FONT_SIZE_RANGE, PADDING_RANGE);
        Self {
            use_system_theme: r.bool("useSystemTheme", true),
            theme_id: r.string("themeId"),
            theme_variant: r.string("themeVariant"),
            light_theme_id: r.string_or("lightThemeId", pc_theme::DEFAULT_LIGHT_THEME_ID),
            dark_theme_id: r.string_or("darkThemeId", pc_theme::DEFAULT_DARK_THEME_ID),
            font_size: clamp(r.f64("fontSize", 100.0), fs.0, fs.1),
            terminal_font_size: clamp(
                js_round(r.f64("terminalFontSize", 14.0)),
                TERMINAL_FONT_RANGE.0,
                TERMINAL_FONT_RANGE.1,
            ),
            editor_font_size: clamp(
                js_round(r.f64("editorFontSize", 13.0)),
                EDITOR_FONT_RANGE.0,
                EDITOR_FONT_RANGE.1,
            ),
            ui_font: r.string_or("uiFont", DEFAULT_UI_FONT),
            mono_font: r.string_or("monoFont", DEFAULT_MONO_FONT),
            padding: clamp(r.f64("padding", 100.0), pd.0, pd.1),
            corner_radius: r.f64("cornerRadius", 18.0),
            input_bar_offset: r.f64("inputBarOffset", 0.0),
            sidebar_view_mode: r.enum_of("sidebarViewMode", SidebarViewMode::from_value),
            time_format: r.enum_of("timeFormatPreference", TimeFormat::from_value),
            week_start: r.enum_of("weekStartPreference", WeekStart::from_value),
            wrap_lines_by_default: r.bool("wrapLinesByDefault", true),
            expanded_editor_toolbar: r.bool("expandedEditorToolbar", false),
            draft_starters_visible: r.bool("draftStartersVisible", true),
            draft_wallpaper: r.enum_of("draftWallpaper", Wallpaper::from_value),
            draft_wallpaper_motion: r.bool("draftWallpaperMotion", true),
            draft_wallpaper_picture: r.bool("draftWallpaperPicture", false),
            draft_wallpaper_in_sessions: r.bool("draftWallpaperInSessions", false),
            draft_wallpaper_image_version: r.string("draftWallpaperImageVersion"),
            terminal_shell: r.string_or("terminalShell", "auto"),
            terminal_login_shells: r
                .clean
                .get("terminalLoginShells")
                .and_then(Value::as_array)
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            mobile_keyboard_mode: r.enum_of("mobileKeyboardMode", MobileKeyboardMode::from_value),
            diff_layout: r.enum_of("diffLayoutPreference", DiffLayout::from_value),
        }
    }

    /// `setFontSize`: clamped to 50..=200.
    pub fn font_size_patch(percent: f64) -> Patch {
        Patch::new().with(
            "fontSize",
            num(clamp(percent, FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1)),
        )
    }

    /// `setPadding`: clamped to 50..=200.
    pub fn padding_patch(percent: f64) -> Patch {
        Patch::new().with(
            "padding",
            num(clamp(percent, PADDING_RANGE.0, PADDING_RANGE.1)),
        )
    }

    /// `setTerminalFontSize`: rounded, then 9..=52.
    pub fn terminal_font_size_patch(size: f64) -> Patch {
        let size = clamp(js_round(size), TERMINAL_FONT_RANGE.0, TERMINAL_FONT_RANGE.1);
        Patch::new().with("terminalFontSize", num(size))
    }

    /// `setEditorFontSize`: rounded, then 9..=32.
    pub fn editor_font_size_patch(size: f64) -> Patch {
        let size = clamp(js_round(size), EDITOR_FONT_RANGE.0, EDITOR_FONT_RANGE.1);
        Patch::new().with("editorFontSize", num(size))
    }

    /// Theme choice. `None` for the system pair leaves the ids untouched.
    pub fn theme_patch(use_system: bool, light: Option<&str>, dark: Option<&str>) -> Patch {
        let mut patch = Patch::new().with("useSystemTheme", Value::Bool(use_system));
        if let Some(id) = light.filter(|s| !s.is_empty()) {
            patch.set("lightThemeId", Value::String(id.to_owned()));
        }
        if let Some(id) = dark.filter(|s| !s.is_empty()) {
            patch.set("darkThemeId", Value::String(id.to_owned()));
        }
        patch
    }

    pub fn enum_patch(key: &str, value: &'static str) -> Patch {
        Patch::new().with(key, Value::String(value.to_owned()))
    }
}

/// New-session defaults stored in the UI settings. The model and thinking
/// defaults the Defaults page edits live in the sidecar (`defaults.rs`).
#[derive(Debug, Clone, PartialEq)]
pub struct UiDefaults {
    /// `provider/model`, trimmed; empty is absent.
    pub default_model: Option<String>,
    pub default_variant: Option<String>,
    pub zen_model: Option<String>,
    pub auto_create_worktree: Option<bool>,
    pub message_stream_transport: Option<StreamTransport>,
    pub small_model_use_default: Option<bool>,
    pub small_model_override: Option<String>,
    pub walkthrough_model_override: Option<String>,
    pub favorite_models: Vec<ModelPair>,
    pub hidden_models: Vec<ModelPair>,
    pub recent_models: Vec<ModelPair>,
    pub collapsed_model_providers: Vec<String>,
    pub recent_agents: Vec<String>,
    pub recent_efforts: BTreeMap<String, Vec<String>>,
}

/// A `{ providerID, modelID }` entry of the favourite, hidden and recent lists.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelPair {
    pub provider_id: String,
    pub model_id: String,
}

impl ModelPair {
    pub fn to_value(&self) -> Value {
        serde_json::json!({ "providerID": self.provider_id, "modelID": self.model_id })
    }

    fn list(value: Option<&Value>) -> Vec<ModelPair> {
        value
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|v| {
                        Some(ModelPair {
                            provider_id: v.get("providerID")?.as_str()?.to_owned(),
                            model_id: v.get("modelID")?.as_str()?.to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

impl UiDefaults {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        let r = Reader::new(doc);
        // `parseSettingsDefaults` trims the model strings.
        let trimmed = |key: &str| {
            doc.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Self {
            default_model: trimmed("defaultModel"),
            default_variant: trimmed("defaultVariant"),
            zen_model: trimmed("zenModel"),
            auto_create_worktree: r.clean.get("autoCreateWorktree").and_then(Value::as_bool),
            message_stream_transport: r
                .clean
                .get("messageStreamTransport")
                .and_then(StreamTransport::from_value),
            small_model_use_default: r.clean.get("smallModelUseDefault").and_then(Value::as_bool),
            small_model_override: r.string("smallModelOverride"),
            walkthrough_model_override: r.string("walkthroughModelOverride"),
            favorite_models: ModelPair::list(r.clean.get("favoriteModels")),
            hidden_models: ModelPair::list(r.clean.get("hiddenModels")),
            recent_models: ModelPair::list(r.clean.get("recentModels")),
            collapsed_model_providers: string_list(r.clean.get("collapsedModelProviders")),
            recent_agents: string_list(r.clean.get("recentAgents")),
            recent_efforts: r
                .clean
                .get("recentEfforts")
                .and_then(Value::as_object)
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| (k.clone(), string_list(Some(v))))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// A user-authored quick action (`lib/pi/command-triggers.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandTrigger {
    pub id: String,
    pub label: String,
    /// Registered command name without the leading `/`.
    pub command: String,
    pub args: Option<String>,
    /// A normalised combo (`shortcuts::normalize_combo`), never unassigned.
    pub combo: Option<String>,
}

pub const MAX_COMMAND_TRIGGERS: usize = 12;

impl CommandTrigger {
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("id".into(), self.id.clone().into());
        map.insert("label".into(), self.label.clone().into());
        map.insert("command".into(), self.command.clone().into());
        if let Some(args) = &self.args {
            map.insert("args".into(), args.clone().into());
        }
        if let Some(combo) = &self.combo {
            map.insert("combo".into(), combo.clone().into());
        }
        Value::Object(map)
    }

    /// `triggerPromptText`: the slash command the trigger sends.
    pub fn prompt_text(&self) -> String {
        build_command_prompt_text(&self.command, self.args.as_deref())
    }
}

/// Characters, not UTF-16 units (a documented simplification).
fn bounded(value: Option<&Value>, max: usize) -> Option<String> {
    let text = value?.as_str().filter(|s| !s.is_empty())?;
    Some(text.chars().take(max).collect())
}

/// `sanitizeCommandTriggers`.
pub fn sanitize_command_triggers(value: &Value) -> Option<Vec<CommandTrigger>> {
    let list = value.as_array()?;
    let mut triggers: Vec<CommandTrigger> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in list.iter().take(MAX_COMMAND_TRIGGERS) {
        let Some(object) = raw.as_object() else {
            continue;
        };
        let (Some(label), Some(command)) = (
            bounded(object.get("label"), 64),
            bounded(object.get("command"), 128),
        ) else {
            continue;
        };
        // Triggers run through the prompt path like typed text, so path
        // separators would be ambiguous or hostile.
        if command.contains('/') || command.starts_with('.') {
            continue;
        }
        let mut id = bounded(object.get("id"), 64);
        if id.as_ref().is_none_or(|i| seen.contains(i)) {
            id = Some(format!("trigger-{}-{}", triggers.len() + 1, command));
        }
        let id = id.unwrap_or_default();
        seen.push(id.clone());
        let args = bounded(object.get("args"), 2_000);
        let combo = object
            .get("combo")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(crate::shortcuts::normalize_combo)
            .filter(|c| c != crate::shortcuts::UNASSIGNED_SHORTCUT);
        triggers.push(CommandTrigger {
            id,
            label,
            command,
            args,
            combo,
        });
    }
    (!triggers.is_empty()).then_some(triggers)
}

/// `normalizeCommandArgs`: control characters become spaces, trimmed, 2000 max.
pub fn normalize_command_args(args: Option<&str>) -> String {
    let cleaned: String = args
        .unwrap_or("")
        .chars()
        .map(|c| {
            if (c as u32) < 32 || c as u32 == 127 {
                ' '
            } else {
                c
            }
        })
        .collect();
    cleaned.trim().chars().take(2_000).collect()
}

/// `buildCommandPromptText`.
pub fn build_command_prompt_text(command: &str, args: Option<&str>) -> String {
    let args = normalize_command_args(args);
    if args.is_empty() {
        format!("/{command}")
    } else {
        format!("/{command} {args}")
    }
}

/// Chat, queue and session-retention behaviour.
#[derive(Debug, Clone, PartialEq)]
pub struct Behaviour {
    pub follow_up: FollowUpBehavior,
    pub show_deletion_dialog: bool,
    pub auto_save_enabled: bool,
    pub auto_delete_enabled: bool,
    /// Legacy "delete after N days", clamped 1..=365.
    pub auto_delete_after_days: f64,
    pub session_retention_action: RetentionAction,
    /// Whole days, `0` is off.
    pub session_auto_archive_days: u32,
    pub session_auto_delete_days: u32,
    pub show_all_agent_responses: bool,
    pub files_view_show_gitignored: bool,
    pub command_triggers: Vec<CommandTrigger>,
}

impl Behaviour {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        let r = Reader::new(doc);
        let days = |key: &str| {
            r.clean
                .get(key)
                .and_then(Value::as_f64)
                .map_or(0, |n| n as u32)
        };
        Self {
            // React: an unusable `followUpBehavior` falls back to the legacy
            // `queueModeEnabled`, else `queue`; `sanitize_document` did that.
            follow_up: r.enum_of("followUpBehavior", FollowUpBehavior::from_value),
            show_deletion_dialog: r.bool("showDeletionDialog", true),
            auto_save_enabled: r.bool("autoSaveEnabled", true),
            auto_delete_enabled: r.bool("autoDeleteEnabled", false),
            auto_delete_after_days: clamp(
                r.f64("autoDeleteAfterDays", 30.0),
                RETENTION_DAYS_RANGE.0,
                RETENTION_DAYS_RANGE.1,
            ),
            session_retention_action: r
                .enum_of("sessionRetentionAction", RetentionAction::from_value),
            session_auto_archive_days: days("sessionAutoArchiveAfterDays"),
            session_auto_delete_days: days("sessionAutoDeleteAfterDays"),
            show_all_agent_responses: r.bool("showAllAgentResponses", false),
            files_view_show_gitignored: r.bool("filesViewShowGitignored", false),
            command_triggers: doc
                .get("commandTriggers")
                .and_then(sanitize_command_triggers)
                .unwrap_or_default(),
        }
    }

    pub fn follow_up_patch(behavior: FollowUpBehavior) -> Patch {
        Patch::new().with("followUpBehavior", behavior.to_value())
    }

    /// Auto-archive and auto-delete take whole days 0..=365.
    pub fn retention_patch(archive_days: Option<u32>, delete_days: Option<u32>) -> Patch {
        let mut patch = Patch::new();
        if let Some(d) = archive_days {
            patch.set(
                "sessionAutoArchiveAfterDays",
                num(f64::from(d.min(MAX_RETENTION_DAYS))),
            );
        }
        if let Some(d) = delete_days {
            patch.set(
                "sessionAutoDeleteAfterDays",
                num(f64::from(d.min(MAX_RETENTION_DAYS))),
            );
        }
        patch
    }

    pub fn command_triggers_patch(triggers: &[CommandTrigger]) -> Patch {
        let list = triggers
            .iter()
            .take(MAX_COMMAND_TRIGGERS)
            .map(CommandTrigger::to_value);
        Patch::new().with("commandTriggers", Value::Array(list.collect()))
    }
}

/// Notification preferences.
#[derive(Debug, Clone, PartialEq)]
pub struct Notifications {
    pub native_enabled: bool,
    pub mode: NotificationMode,
    pub on_completion: bool,
    pub on_error: bool,
    pub on_input_needed: bool,
    pub summarize_last_message: bool,
    /// Minimum characters before a summary (>= 0).
    pub summary_threshold: f64,
    /// >= 10.
    pub summary_length: f64,
    /// >= 10.
    pub max_last_message_length: f64,
}

impl Notifications {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        let r = Reader::new(doc);
        Self {
            native_enabled: r.bool("nativeNotificationsEnabled", false),
            mode: r.enum_of("notificationMode", NotificationMode::from_value),
            on_completion: r.bool("notifyOnCompletion", true),
            on_error: r.bool("notifyOnError", true),
            on_input_needed: r.bool("notifyOnInputNeeded", true),
            summarize_last_message: r.bool("summarizeLastMessage", false),
            summary_threshold: r.f64("summaryThreshold", 200.0),
            summary_length: r.f64("summaryLength", 100.0),
            max_last_message_length: r.f64("maxLastMessageLength", 250.0),
        }
    }

    pub fn summary_threshold_patch(value: f64) -> Patch {
        Patch::new().with("summaryThreshold", num(js_round(value).max(0.0)))
    }

    pub fn summary_length_patch(value: f64) -> Patch {
        Patch::new().with("summaryLength", num(js_round(value).max(10.0)))
    }

    pub fn max_last_message_length_patch(value: f64) -> Patch {
        Patch::new().with("maxLastMessageLength", num(js_round(value).max(10.0)))
    }
}

/// Shortcut overrides (`action id -> combo`); rules live in `shortcuts.rs`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shortcuts {
    pub overrides: BTreeMap<String, String>,
}

impl Shortcuts {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        let overrides = doc
            .get("shortcutOverrides")
            .and_then(sanitize_shortcut_overrides)
            .map(|m| {
                m.into_iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        Self { overrides }
    }

    /// The whole map is written, like `persistShortcutOverrides`.
    pub fn patch(overrides: &BTreeMap<String, String>) -> Patch {
        let map: Map<String, Value> = overrides
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        Patch::new().with("shortcutOverrides", Value::Object(map))
    }
}

/// Git panel preferences.
#[derive(Debug, Clone, PartialEq)]
pub struct GitSettings {
    pub changes_view_mode: ChangesViewMode,
    pub git_provider_id: Option<String>,
    pub git_model_id: Option<String>,
}

impl GitSettings {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        let r = Reader::new(doc);
        Self {
            changes_view_mode: r.enum_of("gitChangesViewMode", ChangesViewMode::from_value),
            git_provider_id: r.string("gitProviderId"),
            git_model_id: r.string("gitModelId"),
        }
    }

    pub fn changes_view_mode_patch(mode: ChangesViewMode) -> Patch {
        Patch::new().with("gitChangesViewMode", mode.to_value())
    }
}

// --- projects ------------------------------------------------------------

/// One entry of the `projects` list. Keys this client does not model
/// (`sandbox`, `defaultModel`, a newer server's) stay in `extra` and are
/// written back unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: String,
    pub path: String,
    pub label: Option<String>,
    pub icon: Option<String>,
    /// `Some(None)` is an explicit `null` (no image).
    pub icon_image: Option<Option<IconImage>>,
    pub color: Option<String>,
    /// `Some(None)` is an explicit `null` (clear the background).
    pub icon_background: Option<Option<String>>,
    pub added_at: Option<f64>,
    pub last_opened_at: Option<f64>,
    pub sidebar_collapsed: Option<bool>,
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IconImage {
    pub mime: String,
    pub updated_at: u64,
    /// `custom` or `auto`.
    pub source: String,
}

const PROJECT_KEYS: &[&str] = &[
    "id",
    "path",
    "label",
    "icon",
    "iconImage",
    "color",
    "iconBackground",
    "addedAt",
    "lastOpenedAt",
    "sidebarCollapsed",
];

/// `createProjectIdFromPath`: `path_` + unpadded base64url of the path with
/// `/` separators and no trailing slash. Empty for an empty path.
pub fn project_id_from_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let normalized = normalized.trim_end_matches('/').trim();
    if normalized.is_empty() {
        return String::new();
    }
    format!("path_{}", base64url(normalized.as_bytes()))
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}

/// A path as projects store it: `\` becomes `/`, no trailing slash, `/` stays.
pub fn normalize_project_path(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed == "/" {
        return "/".to_owned();
    }
    let slashed = trimmed.replace('\\', "/");
    if slashed == "/" {
        return slashed;
    }
    if slashed.len() > 1 {
        slashed.trim_end_matches('/').to_owned()
    } else {
        slashed
    }
}

/// `deriveProjectLabel`: the last segment, words capitalised.
pub fn derive_project_label(path: &str) -> String {
    let normalized = normalize_project_path(path);
    if normalized.is_empty() || normalized == "/" {
        return "Root".to_owned();
    }
    let raw = normalized
        .split('/')
        .rfind(|s| !s.is_empty())
        .unwrap_or(&normalized)
        .replace(['-', '_'], " ");
    let mut out = String::with_capacity(raw.len());
    let mut at_start = true;
    for c in raw.chars() {
        if at_start && c.is_alphanumeric() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        at_start = !(c.is_alphanumeric() || c == '_');
    }
    out
}

impl Project {
    pub fn new(path: &str) -> Option<Project> {
        let path = normalize_project_path(path);
        let id = project_id_from_path(&path);
        (!id.is_empty()).then(|| Project {
            id,
            path,
            label: None,
            icon: None,
            icon_image: None,
            color: None,
            icon_background: None,
            added_at: None,
            last_opened_at: None,
            sidebar_collapsed: None,
            extra: Map::new(),
        })
    }

    /// One entry through `sanitizeProjects`' rules, or `None` when dropped.
    pub fn from_value(value: &Value) -> Option<Project> {
        let object = value.as_object()?;
        let raw_path = object
            .get("path")
            .and_then(Value::as_str)
            .map_or("", str::trim);
        if raw_path.is_empty() {
            return None;
        }
        let path = if raw_path == "/" {
            raw_path.to_owned()
        } else {
            raw_path.replace('\\', "/").trim_end_matches('/').to_owned()
        };
        if path.is_empty() {
            return None;
        }
        let id = project_id_from_path(&path);
        if id.is_empty() {
            return None;
        }
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let icon_image = match object.get("iconImage") {
            Some(Value::Null) => Some(None),
            Some(Value::Object(image)) => {
                let mime = image
                    .get("mime")
                    .and_then(Value::as_str)
                    .map_or("", str::trim);
                let updated = image
                    .get("updatedAt")
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite())
                    .map_or(0.0, |n| js_round(n).max(0.0));
                let source = image
                    .get("source")
                    .and_then(Value::as_str)
                    .filter(|s| *s == "custom" || *s == "auto");
                match source {
                    Some(source) if !mime.is_empty() && updated > 0.0 => Some(Some(IconImage {
                        mime: mime.to_owned(),
                        updated_at: updated as u64,
                        source: source.to_owned(),
                    })),
                    _ => None,
                }
            }
            _ => None,
        };
        let icon_background = match object.get("iconBackground") {
            Some(Value::Null) => Some(None),
            Some(other) => normalize_icon_background(other).map(Some),
            None => None,
        };
        let positive = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && *n >= 0.0)
        };
        let extra = object
            .iter()
            .filter(|(k, _)| !PROJECT_KEYS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Some(Project {
            id,
            path,
            label: text("label"),
            icon: text("icon"),
            icon_image,
            color: text("color"),
            icon_background,
            added_at: positive("addedAt"),
            last_opened_at: positive("lastOpenedAt"),
            sidebar_collapsed: object.get("sidebarCollapsed").and_then(Value::as_bool),
            extra,
        })
    }

    pub fn to_value(&self) -> Value {
        let mut map = self.extra.clone();
        map.insert("id".into(), self.id.clone().into());
        map.insert("path".into(), self.path.clone().into());
        if let Some(v) = &self.label {
            map.insert("label".into(), v.clone().into());
        }
        if let Some(v) = &self.icon {
            map.insert("icon".into(), v.clone().into());
        }
        match &self.icon_image {
            Some(Some(image)) => {
                map.insert(
                    "iconImage".into(),
                    serde_json::json!({
                        "mime": image.mime, "updatedAt": image.updated_at, "source": image.source,
                    }),
                );
            }
            Some(None) => {
                map.insert("iconImage".into(), Value::Null);
            }
            None => {}
        }
        if let Some(v) = &self.color {
            map.insert("color".into(), v.clone().into());
        }
        match &self.icon_background {
            Some(Some(v)) => {
                map.insert("iconBackground".into(), v.clone().into());
            }
            Some(None) => {
                map.insert("iconBackground".into(), Value::Null);
            }
            None => {}
        }
        if let Some(v) = self.added_at {
            map.insert("addedAt".into(), num(v));
        }
        if let Some(v) = self.last_opened_at {
            map.insert("lastOpenedAt".into(), num(v));
        }
        if let Some(v) = self.sidebar_collapsed {
            map.insert("sidebarCollapsed".into(), Value::Bool(v));
        }
        Value::Object(map)
    }
}

/// `sanitizeProjects`: unique by id and path; `None` when nothing survives.
pub fn sanitize_projects(value: &Value) -> Option<Vec<Project>> {
    let list = value.as_array()?;
    let mut out: Vec<Project> = Vec::new();
    for entry in list {
        let Some(project) = Project::from_value(entry) else {
            continue;
        };
        if out
            .iter()
            .any(|p| p.id == project.id || p.path == project.path)
        {
            continue;
        }
        out.push(project);
    }
    (!out.is_empty()).then_some(out)
}

/// A change to one project's identity (`updateProjectMeta`).
#[derive(Debug, Clone, Default)]
pub struct ProjectMeta {
    pub label: Option<String>,
    /// `Some(None)` clears.
    pub icon: Option<Option<String>>,
    pub color: Option<Option<String>>,
    pub icon_background: Option<Option<String>>,
}

/// The project list and the active project.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProjectsSettings {
    pub projects: Vec<Project>,
    pub active_project_id: Option<String>,
}

impl ProjectsSettings {
    pub fn from_doc(doc: &SettingsDoc) -> Self {
        Self {
            projects: doc
                .get("projects")
                .and_then(sanitize_projects)
                .unwrap_or_default(),
            active_project_id: doc
                .get("activeProjectId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        }
    }

    /// `addProject`: an existing path just becomes active. `now_ms` stamps
    /// `addedAt` and `lastOpenedAt`.
    pub fn add_project(&mut self, path: &str, label: Option<&str>, now_ms: f64) -> Option<String> {
        let normalized = normalize_project_path(path);
        let mut project = Project::new(&normalized)?;
        if let Some(existing) = self.projects.iter().find(|p| p.path == normalized) {
            let id = existing.id.clone();
            self.active_project_id = Some(id.clone());
            return Some(id);
        }
        let label = label.map(str::trim).filter(|l| !l.is_empty());
        project.label =
            Some(label.map_or_else(|| derive_project_label(&normalized), str::to_owned));
        project.added_at = Some(now_ms);
        project.last_opened_at = Some(now_ms);
        let id = project.id.clone();
        self.projects.push(project);
        self.active_project_id = Some(id.clone());
        Some(id)
    }

    /// `removeProject`: removing the active one activates the first remaining.
    pub fn remove_project(&mut self, id: &str) {
        self.projects.retain(|p| p.id != id);
        if self.active_project_id.as_deref() == Some(id) {
            self.active_project_id = self.projects.first().map(|p| p.id.clone());
        }
    }

    /// `reorderProjects`; out-of-range or equal indices do nothing.
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from >= self.projects.len() || to >= self.projects.len() || from == to {
            return;
        }
        let moved = self.projects.remove(from);
        self.projects.insert(to, moved);
    }

    /// `updateProjectMeta`: an empty label is ignored; a background goes
    /// through `normalizeIconBackground` (invalid becomes `null`).
    pub fn update_meta(&mut self, id: &str, meta: ProjectMeta) {
        let Some(project) = self.projects.iter_mut().find(|p| p.id == id) else {
            return;
        };
        if let Some(label) = meta
            .label
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            project.label = Some(label.to_owned());
        }
        if let Some(icon) = meta.icon {
            project.icon = icon;
        }
        if let Some(color) = meta.color {
            project.color = color;
        }
        if let Some(background) = meta.icon_background {
            let normalized = background.and_then(|b| normalize_icon_background(&Value::String(b)));
            project.icon_background = Some(normalized);
        }
    }

    /// The `projects` and `activeProjectId` keys (`persistProjects`). The
    /// server keeps each project's `sandbox` setting by id, so a stale list
    /// can never change it.
    pub fn patch(&self) -> Patch {
        let mut patch = Patch::new().with(
            "projects",
            Value::Array(self.projects.iter().map(Project::to_value).collect()),
        );
        if let Some(active) = &self.active_project_id {
            patch.set("activeProjectId", Value::String(active.clone()));
        }
        patch
    }
}
