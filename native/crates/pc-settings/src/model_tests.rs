//! Normalisation and section tests, ported from `lib/persistence.test.ts`,
//! `persistence/sessionRetentionSettings.test.ts`,
//! `persistence/sidebarViewModeSettings.test.ts`, `commandTriggers` rules and
//! `useProjectsStore.test.ts` (sanitisation and list operations).

use serde_json::{Value, json};

use crate::fields::*;
use crate::model::*;

fn doc(value: Value) -> SettingsDoc {
    SettingsDoc::from_map(value.as_object().unwrap().clone())
}

fn sanitized(value: Value) -> serde_json::Map<String, Value> {
    doc(value).sanitized()
}

// --- sessionRetentionSettings.test.ts ----------------------------------------

#[test]
fn retention_sanitizer_keeps_off_and_one_to_365_days() {
    for value in [0, 1, 7, 365] {
        let s = sanitized(
            json!({"sessionAutoArchiveAfterDays": value, "sessionAutoDeleteAfterDays": value}),
        );
        assert_eq!(s["sessionAutoArchiveAfterDays"], json!(value));
        assert_eq!(s["sessionAutoDeleteAfterDays"], json!(value));
    }
}

#[test]
fn retention_sanitizer_drops_out_of_range_fractional_and_non_numbers() {
    for value in [json!(-1), json!(366), json!(2.5), json!("7"), Value::Null] {
        let s = sanitized(
            json!({"sessionAutoArchiveAfterDays": value, "sessionAutoDeleteAfterDays": value}),
        );
        assert!(!s.contains_key("sessionAutoArchiveAfterDays"), "{value}");
        assert!(!s.contains_key("sessionAutoDeleteAfterDays"), "{value}");
    }
}

#[test]
fn retention_values_reach_the_section_and_absent_means_off() {
    let b = doc(json!({"sessionAutoArchiveAfterDays": 7, "sessionAutoDeleteAfterDays": 30}))
        .behaviour();
    assert_eq!(
        (b.session_auto_archive_days, b.session_auto_delete_days),
        (7, 30)
    );
    let off = doc(json!({})).behaviour();
    assert_eq!(
        (off.session_auto_archive_days, off.session_auto_delete_days),
        (0, 0)
    );
    // An invalid server value falls back to off, not to a stale one.
    let bad = doc(json!({"sessionAutoArchiveAfterDays": 400})).behaviour();
    assert_eq!(bad.session_auto_archive_days, 0);
}

#[test]
fn retention_patch_clamps_to_the_server_limit() {
    let patch = Behaviour::retention_patch(Some(500), Some(0));
    assert_eq!(patch.get("sessionAutoArchiveAfterDays"), Some(&json!(365)));
    assert!(patch.validate().is_ok());
}

// --- sidebarViewModeSettings.test.ts -----------------------------------------

#[test]
fn sidebar_view_mode_accepts_the_four_modes_only() {
    for mode in ["workspace", "folder", "timeline", "threads"] {
        assert_eq!(
            sanitized(json!({"sidebarViewMode": mode}))["sidebarViewMode"],
            json!(mode)
        );
    }
    for bad in [json!("grid"), json!(3), Value::Null] {
        assert!(!sanitized(json!({"sidebarViewMode": bad})).contains_key("sidebarViewMode"));
    }
    assert_eq!(
        doc(json!({"sidebarViewMode": "timeline"}))
            .appearance()
            .sidebar_view_mode,
        SidebarViewMode::Timeline
    );
    assert_eq!(
        doc(json!({})).appearance().sidebar_view_mode,
        SidebarViewMode::Workspace
    );
}

#[test]
fn retired_auto_settle_is_kept_only_for_zero_to_ninety_whole_days() {
    assert!(
        sanitized(json!({"sidebarAutoSettleAfterDays": 90}))
            .contains_key("sidebarAutoSettleAfterDays")
    );
    assert!(
        !sanitized(json!({"sidebarAutoSettleAfterDays": 91}))
            .contains_key("sidebarAutoSettleAfterDays")
    );
    assert!(
        !sanitized(json!({"sidebarAutoSettleAfterDays": 1.5}))
            .contains_key("sidebarAutoSettleAfterDays")
    );
}

// --- persistence.test.ts ------------------------------------------------------

#[test]
fn only_supported_update_channels_survive() {
    let s = sanitized(json!({"desktopUpdateChannel": "rc", "serverUpdateChannel": "nightly"}));
    assert_eq!(s["desktopUpdateChannel"], json!("rc"));
    assert!(!s.contains_key("serverUpdateChannel"));
}

#[test]
fn input_needed_toggle_is_a_boolean() {
    assert_eq!(
        sanitized(json!({"notifyOnInputNeeded": false}))["notifyOnInputNeeded"],
        json!(false)
    );
    assert!(!sanitized(json!({"notifyOnInputNeeded": "yes"})).contains_key("notifyOnInputNeeded"));
    assert!(
        doc(json!({})).notifications().on_input_needed,
        "defaults on"
    );
}

#[test]
fn retired_presentation_preferences_are_ignored() {
    let s = sanitized(json!({
        "showReasoningTraces": true, "collapsibleThinkingBlocks": true, "persistChatDraft": true,
        "inputSpellcheckEnabled": true, "wideChatLayoutEnabled": true, "codeBlockLineWrap": true,
        "showToolFileIcons": true, "directoryShowHidden": true, "defaultFileViewerPreview": true,
        "gitmojiEnabled": true, "desktopWindowControlsPosition": "left", "stickyUserHeader": true,
        "fontSize": 110
    }));
    assert_eq!(s.keys().collect::<Vec<_>>(), vec!["fontSize"]);
    // None of the retired keys is writable either: the server drops them.
    for key in [
        "showReasoningTraces",
        "wideChatLayoutEnabled",
        "directoryShowHidden",
        "gitmojiEnabled",
    ] {
        assert!(!is_known_field(key), "{key}");
    }
}

#[test]
fn hidden_models_keep_every_provider_past_the_old_cap() {
    let list: Vec<Value> = (0..250)
        .map(|i| json!({"providerID": format!("p{}", i % 3), "modelID": format!("m{i}")}))
        .collect();
    let s = sanitized(json!({"hiddenModels": list}));
    assert_eq!(s["hiddenModels"].as_array().unwrap().len(), 250);
    let favourites: Vec<Value> = (0..80)
        .map(|i| json!({"providerID": "p", "modelID": format!("m{i}")}))
        .collect();
    assert_eq!(
        sanitized(json!({"favoriteModels": favourites}))["favoriteModels"]
            .as_array()
            .unwrap()
            .len(),
        50
    );
    let recents: Vec<Value> = (0..20)
        .map(|i| json!({"providerID": "p", "modelID": format!("m{i}")}))
        .collect();
    assert_eq!(
        sanitized(json!({"recentModels": recents}))["recentModels"]
            .as_array()
            .unwrap()
            .len(),
        10
    );
}

#[test]
fn model_ref_lists_trim_dedupe_and_skip_invalid_entries() {
    let s = sanitized(json!({"favoriteModels": [
        {"providerID": " a ", "modelID": " m "}, {"providerID": "a", "modelID": "m"},
        {"providerID": "", "modelID": "m"}, "junk", {"providerID": "b"}
    ]}));
    assert_eq!(
        s["favoriteModels"],
        json!([{"providerID": "a", "modelID": "m"}])
    );
    let defaults = doc(json!({"favoriteModels": [{"providerID": "a", "modelID": "m"}]})).defaults();
    assert_eq!(
        defaults.favorite_models,
        vec![ModelPair {
            provider_id: "a".into(),
            model_id: "m".into()
        }]
    );
}

#[test]
fn recent_efforts_cap_each_list_at_five_and_drop_empty_ones() {
    let s = sanitized(json!({"recentEfforts": {
        "a/m": ["low", "high", "low", "medium", "max", "off", "minimal"], "b/n": [], "": ["x"], "c/o": "no"
    }}));
    assert_eq!(
        s["recentEfforts"],
        json!({"a/m": ["low", "high", "medium", "max", "off"]})
    );
    assert!(!sanitized(json!({"recentEfforts": {"a": []}})).contains_key("recentEfforts"));
    assert_eq!(sanitized(json!({"recentAgents": (0..15).map(|i| format!("a{i}")).collect::<Vec<_>>()}))["recentAgents"]
        .as_array().unwrap().len(), 10);
}

#[test]
fn terminal_shell_and_login_shells_use_the_known_ids() {
    let s = sanitized(
        json!({"terminalShell": "zsh", "terminalLoginShells": ["zsh", "zsh", "nope", "bash"]}),
    );
    assert_eq!(s["terminalShell"], json!("zsh"));
    assert_eq!(s["terminalLoginShells"], json!(["zsh", "bash"]));
    assert!(!sanitized(json!({"terminalShell": "tcsh"})).contains_key("terminalShell"));
    assert_eq!(doc(json!({})).appearance().terminal_shell, "auto");
}

#[test]
fn auto_save_enabled_defaults_on_and_follows_the_server() {
    assert!(doc(json!({})).behaviour().auto_save_enabled);
    assert!(
        !doc(json!({"autoSaveEnabled": false}))
            .behaviour()
            .auto_save_enabled
    );
    assert!(!sanitized(json!({"autoSaveEnabled": "no"})).contains_key("autoSaveEnabled"));
}

#[test]
fn follow_up_behavior_falls_back_to_the_legacy_queue_flag() {
    use FollowUpBehavior::*;
    assert_eq!(doc(json!({})).behaviour().follow_up, Queue);
    assert_eq!(
        doc(json!({"followUpBehavior": "steer"}))
            .behaviour()
            .follow_up,
        Steer
    );
    assert_eq!(
        doc(json!({"queueModeEnabled": false}))
            .behaviour()
            .follow_up,
        Steer
    );
    assert_eq!(
        doc(json!({"queueModeEnabled": true})).behaviour().follow_up,
        Queue
    );
    // An explicit value beats the legacy flag; the retired `immediate` is steer.
    assert_eq!(
        doc(json!({"followUpBehavior": "queue", "queueModeEnabled": false}))
            .behaviour()
            .follow_up,
        Queue
    );
    assert_eq!(normalize_follow_up(Some(&json!("immediate")), None), Steer);
    assert_eq!(
        normalize_follow_up(Some(&json!("junk")), Some(false)),
        Steer
    );
    assert_eq!(normalize_follow_up(None, None), Queue);
}

#[test]
fn numeric_settings_are_clamped_like_the_store_setters() {
    let a = doc(
        json!({"fontSize": 500, "padding": 10, "terminalFontSize": 100.4, "editorFontSize": 2}),
    )
    .appearance();
    assert_eq!((a.font_size, a.padding), (200.0, 50.0));
    assert_eq!((a.terminal_font_size, a.editor_font_size), (52.0, 9.0));
    let fresh = doc(json!({})).appearance();
    assert_eq!(
        (
            fresh.font_size,
            fresh.padding,
            fresh.corner_radius,
            fresh.input_bar_offset
        ),
        (100.0, 100.0, 18.0, 0.0)
    );
    assert_eq!(
        (fresh.terminal_font_size, fresh.editor_font_size),
        (14.0, 13.0)
    );
    assert_eq!(
        Appearance::font_size_patch(5.0).get("fontSize"),
        Some(&json!(50))
    );
    assert_eq!(
        Appearance::terminal_font_size_patch(13.5).get("terminalFontSize"),
        Some(&json!(14))
    );
    assert_eq!(
        Appearance::editor_font_size_patch(99.0).get("editorFontSize"),
        Some(&json!(32))
    );
    assert_eq!(
        Appearance::padding_patch(250.0).get("padding"),
        Some(&json!(200))
    );
    let n = doc(json!({"autoDeleteAfterDays": 900})).behaviour();
    assert_eq!(n.auto_delete_after_days, 365.0);
    assert_eq!(doc(json!({})).behaviour().auto_delete_after_days, 30.0);
}

#[test]
fn notification_numbers_round_and_have_floors() {
    let s = sanitized(
        json!({"summaryThreshold": -5.4, "summaryLength": 3, "maxLastMessageLength": 12.5}),
    );
    assert_eq!(s["summaryThreshold"], json!(0));
    assert_eq!(s["summaryLength"], json!(10));
    assert_eq!(s["maxLastMessageLength"], json!(13));
    let defaults = doc(json!({})).notifications();
    assert_eq!(
        (
            defaults.native_enabled,
            defaults.mode,
            defaults.on_completion,
            defaults.on_error
        ),
        (false, NotificationMode::HiddenOnly, true, true)
    );
    assert_eq!(
        (
            defaults.summary_threshold,
            defaults.summary_length,
            defaults.max_last_message_length
        ),
        (200.0, 100.0, 250.0)
    );
    assert_eq!(
        Notifications::summary_length_patch(2.0).get("summaryLength"),
        Some(&json!(10))
    );
}

#[test]
fn appearance_defaults_match_the_store() {
    let a = doc(json!({})).appearance();
    assert!(a.use_system_theme);
    assert_eq!(
        (a.light_theme_id.as_str(), a.dark_theme_id.as_str()),
        ("pichamber-light", "pichamber-dark")
    );
    assert_eq!(
        (a.ui_font.as_str(), a.mono_font.as_str()),
        ("system", "system-mono")
    );
    assert!(a.wrap_lines_by_default && a.draft_starters_visible && a.draft_wallpaper_motion);
    assert!(
        !a.expanded_editor_toolbar && !a.draft_wallpaper_picture && !a.draft_wallpaper_in_sessions
    );
    assert_eq!(
        (a.draft_wallpaper, a.diff_layout, a.mobile_keyboard_mode),
        (
            Wallpaper::None,
            DiffLayout::Inline,
            MobileKeyboardMode::ResizeContent
        )
    );
    assert_eq!(
        (a.time_format, a.week_start),
        (TimeFormat::Auto, WeekStart::Auto)
    );
    assert!(a.draft_wallpaper_image_version.is_none());
}

#[test]
fn wallpaper_picture_version_is_sixteen_hex_digits_or_null() {
    let ok = sanitized(json!({"draftWallpaperImageVersion": "0123456789abcdef"}));
    assert_eq!(ok["draftWallpaperImageVersion"], json!("0123456789abcdef"));
    // null is a saved "no picture", so it is kept.
    assert_eq!(
        sanitized(json!({"draftWallpaperImageVersion": null}))["draftWallpaperImageVersion"],
        Value::Null
    );
    for bad in ["0123456789ABCDEF", "short", "0123456789abcdeg"] {
        assert!(
            !sanitized(json!({"draftWallpaperImageVersion": bad}))
                .contains_key("draftWallpaperImageVersion")
        );
    }
    assert!(!sanitized(json!({"draftWallpaper": "sparkles"})).contains_key("draftWallpaper"));
}

#[test]
fn theme_and_font_ids_are_validated() {
    assert!(!sanitized(json!({"uiFont": "comic-sans"})).contains_key("uiFont"));
    assert!(!sanitized(json!({"monoFont": "inter"})).contains_key("monoFont"));
    assert_eq!(
        sanitized(json!({"uiFont": "inter", "monoFont": "iosevka"}))["uiFont"],
        json!("inter")
    );
    assert!(!sanitized(json!({"themeId": ""})).contains_key("themeId"));
    assert!(!sanitized(json!({"themeVariant": "sepia"})).contains_key("themeVariant"));
    let patch = Appearance::theme_patch(false, Some("a"), None);
    assert_eq!(patch.len(), 2);
}

#[test]
fn tunnel_fields_follow_the_sanitizer() {
    let s = sanitized(json!({
        "tunnelProvider": " Cloudflare ", "tunnelMode": "quick", "tunnelBootstrapTtlMs": null,
        "managedLocalTunnelConfigPath": "  ", "managedRemoteTunnelHostname": " h ", "pwaAppName": "  My   App "
    }));
    assert_eq!(s["tunnelProvider"], json!("cloudflare"));
    assert!(!s.contains_key("tunnelMode"), "quick tunnels were removed");
    assert_eq!(s["tunnelBootstrapTtlMs"], Value::Null);
    assert_eq!(s["managedLocalTunnelConfigPath"], Value::Null);
    assert_eq!(s["managedRemoteTunnelHostname"], json!("h"));
    assert_eq!(s["pwaAppName"], json!("My App"));
}

#[test]
fn skill_catalogs_need_id_label_and_source() {
    let s = sanitized(json!({"skillCatalogs": [
        {"id": "a", "label": "A", "source": "s", "subpath": " sub "},
        {"id": "a", "label": "dup", "source": "s"}, {"id": "b", "label": "", "source": "s"}, 3
    ]}));
    assert_eq!(
        s["skillCatalogs"],
        json!([{"id": "a", "label": "A", "source": "s", "subpath": "sub"}])
    );
}

// --- unknown keys, patches ------------------------------------------------------

#[test]
fn unknown_keys_stay_in_the_document_and_out_of_patches() {
    let mut d = doc(json!({"fontSize": 100, "futureThing": [1, 2], "desktopHosts": []}));
    assert_eq!(d.unknown_keys(), vec!["futureThing"]);
    assert_eq!(d.sanitized().keys().collect::<Vec<_>>(), vec!["fontSize"]);
    d.apply(&Appearance::font_size_patch(120.0));
    assert_eq!(d.get("futureThing"), Some(&json!([1, 2])));
    assert_eq!(d.get("fontSize"), Some(&json!(120)));
}

#[test]
fn patches_refuse_what_the_server_refuses() {
    assert_eq!(
        Patch::new().with("a", json!({"__proto__": 1})).validate(),
        Err(PatchError::Forbidden)
    );
    assert_eq!(
        Patch::new()
            .with("a", json!([{"x": {"constructor": 1}}]))
            .validate(),
        Err(PatchError::Forbidden)
    );
    let mut deep = json!(1);
    for _ in 0..70 {
        deep = json!([deep]);
    }
    assert_eq!(
        Patch::new().with("a", deep).validate(),
        Err(PatchError::Forbidden)
    );
    assert!(
        Patch::new()
            .with("desktopUpdateChannel", json!("rc"))
            .validate()
            .is_ok()
    );
    assert!(
        Patch::new()
            .with("desktopUpdateChannel", json!("beta"))
            .validate()
            .is_err()
    );
    assert!(
        Patch::new()
            .with("sessionAutoDeleteAfterDays", json!(1.5))
            .validate()
            .is_err()
    );
    let huge = "x".repeat(MAX_SETTINGS_BYTES + 1);
    assert_eq!(
        Patch::new()
            .with("globalBehaviorPrompt", json!(huge))
            .validate(),
        Err(PatchError::TooLarge)
    );
}

#[test]
fn numbers_serialise_like_javascript() {
    assert_eq!(num(100.0), json!(100));
    assert_eq!(serde_json::to_string(&num(100.0)).unwrap(), "100");
    assert_eq!(serde_json::to_string(&num(1.5)).unwrap(), "1.5");
    assert_eq!(js_round(2.5), 3.0);
    assert_eq!(js_round(-2.5), -2.0);
}

#[test]
fn section_of_key_covers_the_pages() {
    assert_eq!(Section::of_key("fontSize"), Section::Appearance);
    assert_eq!(Section::of_key("defaultModel"), Section::Defaults);
    assert_eq!(Section::of_key("followUpBehavior"), Section::Behaviour);
    assert_eq!(Section::of_key("notifyOnError"), Section::Notifications);
    assert_eq!(Section::of_key("shortcutOverrides"), Section::Shortcuts);
    assert_eq!(Section::of_key("gitChangesViewMode"), Section::Git);
    assert_eq!(Section::of_key("projects"), Section::Projects);
    assert_eq!(Section::of_key("anythingElse"), Section::Other);
    let mut set = SectionSet::default();
    set.insert(Section::Git);
    assert_eq!(set.iter().collect::<Vec<_>>(), vec![Section::Git]);
}

#[test]
fn every_allowlisted_key_has_a_section_or_is_other() {
    for key in PORTABLE_FIELDS.iter().chain(LOCAL_FIELDS) {
        // Calling it must not panic; `Other` is allowed for desktop/tunnel keys.
        let _ = Section::of_key(key);
    }
    assert!(is_known_field("shortcutOverrides") && is_local_field("projects"));
    assert!(!is_local_field("fontSize"));
}

// --- shortcuts and command triggers ------------------------------------------------

#[test]
fn shortcut_overrides_are_trimmed_and_blank_entries_dropped() {
    let s = doc(json!({"shortcutOverrides": {" new_chat ": " mod+k ", "focus_input": "  ", "": "mod+x", "open_help": 5}}))
        .shortcuts();
    assert_eq!(s.overrides.len(), 1);
    assert_eq!(s.overrides["new_chat"], "mod+k");
    let patch = Shortcuts::patch(&s.overrides);
    assert_eq!(
        patch.get("shortcutOverrides"),
        Some(&json!({"new_chat": "mod+k"}))
    );
}

#[test]
fn command_triggers_are_validated_like_the_server_expects() {
    let b = doc(json!({"commandTriggers": [
        {"id": "t1", "label": "Review", "command": "review", "args": "  --fast\u{7} ", "combo": "Cmd+Shift+R"},
        {"id": "t1", "label": "Dup id", "command": "deploy", "combo": "__unassigned__"},
        {"label": "Path", "command": "a/b"}, {"label": "Hidden", "command": ".x"}, {"label": "", "command": "x"}
    ]})).behaviour();
    assert_eq!(b.command_triggers.len(), 2);
    assert_eq!(b.command_triggers[0].combo.as_deref(), Some("mod+shift+r"));
    assert_eq!(b.command_triggers[0].prompt_text(), "/review --fast");
    assert_eq!(
        b.command_triggers[1].id, "trigger-2-deploy",
        "a repeated id is replaced"
    );
    assert_eq!(
        b.command_triggers[1].combo, None,
        "unassigned is not stored"
    );
    assert_eq!(build_command_prompt_text("x", None), "/x");
    assert_eq!(normalize_command_args(Some("a\nb\u{7f}c ")), "a b c");
}

#[test]
fn at_most_twelve_triggers_are_kept() {
    let list: Vec<Value> = (0..20)
        .map(|i| json!({"label": format!("L{i}"), "command": format!("c{i}")}))
        .collect();
    assert_eq!(
        doc(json!({"commandTriggers": list}))
            .behaviour()
            .command_triggers
            .len(),
        12
    );
}

// --- projects -----------------------------------------------------------------------

#[test]
fn project_ids_encode_the_normalised_path() {
    assert_eq!(
        project_id_from_path("/home/me/app"),
        "path_L2hvbWUvbWUvYXBw"
    );
    assert_eq!(
        project_id_from_path("/home/me/app/"),
        project_id_from_path("/home/me/app")
    );
    assert_eq!(
        project_id_from_path("C:\\work\\app\\"),
        project_id_from_path("C:/work/app")
    );
    assert_eq!(project_id_from_path(""), "");
    assert_eq!(
        project_id_from_path("/"),
        "",
        "the root has no id, so React drops it"
    );
    assert_eq!(project_id_from_path("ab"), "path_YWI");
    assert_eq!(
        project_id_from_path("?>"),
        "path_Pz4",
        "url-safe alphabet, no padding"
    );
    assert_eq!(project_id_from_path("\u{ff}\u{ff}"), "path_w7_Dvw");
}

#[test]
fn projects_are_sanitised_deduped_and_keep_unknown_keys() {
    let list = json!([
        {"path": " /srv/a/ ", "label": " A ", "icon": "", "color": "red", "iconBackground": "#ABC",
         "addedAt": 5, "lastOpenedAt": -1, "sidebarCollapsed": true, "sandbox": {"mode": "nono"}, "defaultModel": "p/m"},
        {"path": "/srv/a", "label": "dup path"},
        {"path": "/srv/b", "iconImage": {"mime": "image/png", "updatedAt": 2.4, "source": "custom"}, "iconBackground": null},
        {"path": "/srv/c", "iconImage": {"mime": "", "updatedAt": 2, "source": "auto"}},
        {"path": "   "}, {"label": "no path"}, "junk", {"path": "/"}
    ]);
    let projects = sanitize_projects(&list).unwrap();
    assert_eq!(projects.len(), 3);
    let a = &projects[0];
    assert_eq!(
        (a.path.as_str(), a.label.as_deref(), a.icon.as_deref()),
        ("/srv/a", Some("A"), None)
    );
    assert_eq!(a.icon_background, Some(Some("#abc".into())));
    assert_eq!(
        (a.added_at, a.last_opened_at, a.sidebar_collapsed),
        (Some(5.0), None, Some(true))
    );
    assert_eq!(a.extra["sandbox"], json!({"mode": "nono"}));
    assert_eq!(a.extra["defaultModel"], json!("p/m"));
    let b = &projects[1];
    assert_eq!(
        b.icon_image,
        Some(Some(IconImage {
            mime: "image/png".into(),
            updated_at: 2,
            source: "custom".into()
        }))
    );
    assert_eq!(b.icon_background, Some(None));
    assert_eq!(
        projects[2].icon_image, None,
        "an incomplete image is dropped"
    );
    // Written back unchanged, including the keys this client does not model.
    let back = a.to_value();
    assert_eq!(back["sandbox"], json!({"mode": "nono"}));
    assert_eq!(back["iconBackground"], json!("#abc"));
    assert!(
        sanitize_projects(&json!([{"path": "/"}])).is_none(),
        "nothing valid is not an empty list"
    );
    assert!(sanitize_projects(&json!("x")).is_none());
}

#[test]
fn icon_backgrounds_are_three_or_six_hex_digits() {
    assert_eq!(
        normalize_icon_background(&json!(" #A1B2C3 ")),
        Some("#a1b2c3".into())
    );
    for bad in [
        json!("#abcd"),
        json!("abc"),
        json!("#ggg"),
        json!(5),
        Value::Null,
    ] {
        assert_eq!(normalize_icon_background(&bad), None);
    }
}

#[test]
fn adding_a_project_derives_label_and_activates_it() {
    let mut projects = ProjectsSettings::default();
    let id = projects
        .add_project("/srv/my-cool_app/", None, 1_000.0)
        .unwrap();
    assert_eq!(projects.active_project_id.as_deref(), Some(id.as_str()));
    let p = &projects.projects[0];
    assert_eq!(
        (p.path.as_str(), p.label.as_deref()),
        ("/srv/my-cool_app", Some("My Cool App"))
    );
    assert_eq!(
        (p.added_at, p.last_opened_at),
        (Some(1_000.0), Some(1_000.0))
    );
    // Adding the same path only activates it.
    let other = projects
        .add_project("/srv/other", Some(" Named "), 2_000.0)
        .unwrap();
    assert_eq!(projects.projects[1].label.as_deref(), Some("Named"));
    assert_eq!(
        projects.add_project("/srv/my-cool_app", None, 3_000.0),
        Some(id.clone())
    );
    assert_eq!(projects.projects.len(), 2);
    assert_eq!(projects.active_project_id, Some(id));
    assert_ne!(other, projects.projects[0].id);
    assert!(projects.add_project("  ", None, 0.0).is_none());
    assert_eq!(derive_project_label("/"), "Root");
    assert_eq!(derive_project_label("/a/night-shift"), "Night Shift");
}

#[test]
fn removing_the_active_project_activates_the_first_remaining() {
    let mut projects = ProjectsSettings::default();
    let a = projects.add_project("/a", None, 1.0).unwrap();
    let b = projects.add_project("/b", None, 2.0).unwrap();
    projects.add_project("/c", None, 3.0).unwrap();
    projects.remove_project(&b);
    assert_eq!(projects.projects.len(), 2);
    assert_eq!(
        projects.active_project_id.as_deref(),
        Some(projects.projects[1].id.as_str()),
        "c stays active"
    );
    let c = projects.active_project_id.clone().unwrap();
    projects.remove_project(&c);
    assert_eq!(projects.active_project_id.as_deref(), Some(a.as_str()));
    projects.remove_project(&a);
    assert_eq!(projects.active_project_id, None);
    assert!(projects.patch().get("activeProjectId").is_none());
}

#[test]
fn reordering_moves_one_project_and_ignores_bad_indices() {
    let mut projects = ProjectsSettings::default();
    for path in ["/a", "/b", "/c"] {
        projects.add_project(path, None, 0.0);
    }
    let order = |p: &ProjectsSettings| {
        p.projects
            .iter()
            .map(|x| x.path.clone())
            .collect::<Vec<_>>()
    };
    projects.reorder(0, 2);
    assert_eq!(order(&projects), ["/b", "/c", "/a"]);
    projects.reorder(1, 1);
    projects.reorder(0, 9);
    projects.reorder(9, 0);
    assert_eq!(order(&projects), ["/b", "/c", "/a"]);
}

#[test]
fn updating_project_meta_trims_labels_and_normalises_backgrounds() {
    let mut projects = ProjectsSettings::default();
    let id = projects.add_project("/a", Some("A"), 0.0).unwrap();
    projects.update_meta(
        &id,
        ProjectMeta {
            label: Some("  ".into()),
            icon: Some(Some("rocket".into())),
            icon_background: Some(Some("#FFF".into())),
            ..Default::default()
        },
    );
    let p = &projects.projects[0];
    assert_eq!(p.label.as_deref(), Some("A"), "a blank label is ignored");
    assert_eq!(
        (p.icon.as_deref(), p.icon_background.clone()),
        (Some("rocket"), Some(Some("#fff".into())))
    );
    projects.update_meta(
        &id,
        ProjectMeta {
            icon: Some(None),
            icon_background: Some(Some("nope".into())),
            ..Default::default()
        },
    );
    let p = &projects.projects[0];
    assert_eq!(
        (p.icon.clone(), p.icon_background.clone()),
        (None, Some(None))
    );
    let patch = projects.patch();
    assert_eq!(
        patch.get("projects").unwrap()[0]["iconBackground"],
        Value::Null
    );
    assert_eq!(patch.get("activeProjectId"), Some(&json!(id)));
}

#[test]
fn project_edits_round_trip_through_the_document() {
    let mut d = doc(
        json!({"projects": [{"path": "/a", "sandbox": {"mode": "nono"}}], "activeProjectId": "x"}),
    );
    let mut projects = d.projects();
    projects.add_project("/b", None, 1.0);
    d.apply(&projects.patch());
    let again = d.projects();
    assert_eq!(again.projects.len(), 2);
    assert_eq!(again.projects[0].extra["sandbox"], json!({"mode": "nono"}));
}

#[test]
fn defaults_trim_model_strings_and_skip_empty_ones() {
    let d = doc(json!({"defaultModel": " p/m ", "defaultVariant": "  ", "zenModel": "z", "autoCreateWorktree": true,
        "messageStreamTransport": "ws", "smallModelUseDefault": false, "smallModelOverride": "a/b"}))
    .defaults();
    assert_eq!(d.default_model.as_deref(), Some("p/m"));
    assert_eq!(d.default_variant, None);
    assert_eq!(d.zen_model.as_deref(), Some("z"));
    assert_eq!(d.auto_create_worktree, Some(true));
    assert_eq!(d.message_stream_transport, Some(StreamTransport::Ws));
    assert_eq!(
        (d.small_model_use_default, d.small_model_override.as_deref()),
        (Some(false), Some("a/b"))
    );
    assert!(
        !sanitized(json!({"messageStreamTransport": "grpc"}))
            .contains_key("messageStreamTransport")
    );
}

#[test]
fn git_settings_default_to_the_flat_list() {
    assert_eq!(
        doc(json!({})).git().changes_view_mode,
        ChangesViewMode::Flat
    );
    let g =
        doc(json!({"gitChangesViewMode": "tree", "gitProviderId": "p", "gitModelId": "m"})).git();
    assert_eq!(
        (
            g.changes_view_mode,
            g.git_provider_id.as_deref(),
            g.git_model_id.as_deref()
        ),
        (ChangesViewMode::Tree, Some("p"), Some("m"))
    );
    assert!(!sanitized(json!({"gitChangesViewMode": "grid"})).contains_key("gitChangesViewMode"));
    assert_eq!(
        GitSettings::changes_view_mode_patch(ChangesViewMode::Tree).get("gitChangesViewMode"),
        Some(&json!("tree"))
    );
}
