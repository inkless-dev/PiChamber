//! Project sandbox settings: the `/api/pi/sandbox/*` wire types and the
//! draft rules of the Projects page. Port of the types in
//! `packages/ui/src/lib/pi/protocol.ts` (`PiSandbox*`, `PiProjectSandbox*`),
//! `components/sections/projects/projectSandboxDraft.ts` and
//! `sandboxLimits.ts`. The server's merge rules are in
//! `web/server/lib/pi/sandbox/project-sandbox-setting.js`.
//!
//! The setting is host-local: it lives in the server's runtime state, never
//! travels with portable settings, and changes only through these routes
//! (a `projects` write ignores any `sandbox` key it carries).

use serde::{Deserialize, Serialize};

pub const MODE_OFF: &str = "off";
pub const MODE_NONO: &str = "nono";
/// A project's own choice that follows the server's sandbox default.
pub const CHOICE_DEFAULT: &str = "default";

/// `PiSandboxDefaults`: the server's sandbox default. `invalid` means the
/// stored default is unreadable, so projects that follow it fail closed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxDefaults {
    pub mode: String,
    #[serde(default)]
    pub allow_hosts: Vec<String>,
    /// Host limits the owner accepted; absent from older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_limits: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub invalid: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Body of `PUT /api/pi/sandbox/defaults`: an omitted field keeps the stored
/// value, so a stale page cannot overwrite it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxDefaultsUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_hosts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_limits: Option<Vec<String>>,
}

/// `{ defaults, projects }` answered by `PUT /api/pi/sandbox/defaults`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandboxDefaultsSaved {
    pub defaults: SandboxDefaults,
    pub projects: Vec<ProjectSandboxState>,
}

/// `PiSandboxLauncherStatus`. Unavailable launchers carry a reason code
/// (`NOT_INSTALLED`, `NO_LANDLOCK`, `TOO_OLD`, `VERSION_UNKNOWN`,
/// `SETUP_CHECK_FAILED`, `UNSUPPORTED_PLATFORM`, `WSL_KERNEL_TOO_OLD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherStatus {
    pub id: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Limits an available launcher cannot enforce here (`UNIX_SOCKETS`,
    /// `PROXY_PORT` on WSL2).
    #[serde(default)]
    pub limits: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits_accepted: Option<bool>,
}

/// `GET /api/pi/sandbox` and `POST /api/pi/sandbox/recheck`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandboxStatus {
    pub launchers: Vec<LauncherStatus>,
}

/// `PiSandboxExtraFolder`: `access` is `read` or `readWrite`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraFolder {
    pub path: String,
    pub access: String,
}

/// What a client sends to `PUT /api/pi/sandbox/projects/:projectId`: the
/// fields that changed. The server keeps its stored value for every field
/// left out.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSandboxUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_hosts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_local_ports: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_folders: Option<Vec<ExtraFolder>>,
}

impl ProjectSandboxUpdate {
    pub fn is_empty(&self) -> bool {
        self.mode.is_none()
            && self.allow_hosts.is_none()
            && self.allow_local_ports.is_none()
            && self.extra_folders.is_none()
    }
}

/// `PiProjectSandboxState.availability`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Availability {
    /// `off`, `available` or `unavailable`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `PiProjectSandboxState`: one project's setting and whether it can run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSandboxState {
    pub project_id: String,
    /// What the project runs with now, after the default is applied.
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
    pub availability: Availability,
    /// The project's own choice; older servers omit it (read as `mode`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(default)]
    pub allow_hosts: Vec<String>,
    #[serde(default)]
    pub allow_local_ports: Vec<u32>,
    #[serde(default)]
    pub extra_folders: Vec<ExtraFolder>,
}

/// `GET /api/pi/sandbox/projects`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectSandboxList {
    pub projects: Vec<ProjectSandboxState>,
}

/// `PiSandboxProfile`: the launcher profile sandboxes run under (paths are on
/// the server machine). `unreadable` blocks every sandbox until fixed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxProfile {
    pub launcher: String,
    pub custom: bool,
    pub path: String,
    pub built_in_path: String,
    #[serde(default)]
    pub custom_path: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unreadable: bool,
}

/// `{ profile }` of the profile routes (`null` when no launcher is known).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileResponse {
    pub profile: Option<SandboxProfile>,
}

// --- draft rules -------------------------------------------------------------

/// Editable form of a project's sandbox setting. Lists stay typed text until
/// saved, so a half-typed value is never sent.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSandboxDraft {
    pub mode: String,
    pub hosts_text: String,
    pub ports_text: String,
    pub folders: Vec<ExtraFolder>,
}

/// The project's own choice; an older server sends only the mode it runs with.
pub fn choice_of(state: Option<&ProjectSandboxState>) -> String {
    state
        .and_then(|s| s.choice.clone().or_else(|| Some(s.mode.clone())))
        .unwrap_or_else(|| CHOICE_DEFAULT.to_owned())
}

/// Whether a choice sandboxes the project, given the server's default. An
/// unknown default falls back to what the project runs with now.
pub fn choice_sandboxes(
    choice: &str,
    defaults: Option<&SandboxDefaults>,
    state: Option<&ProjectSandboxState>,
) -> bool {
    if choice != CHOICE_DEFAULT {
        return choice == MODE_NONO;
    }
    match defaults {
        Some(d) => d.invalid || d.mode == MODE_NONO,
        None => state.is_some_and(|s| s.mode == MODE_NONO),
    }
}

pub fn draft_from_state(state: Option<&ProjectSandboxState>) -> ProjectSandboxDraft {
    ProjectSandboxDraft {
        mode: choice_of(state),
        hosts_text: state.map_or(String::new(), |s| s.allow_hosts.join("\n")),
        ports_text: state.map_or(String::new(), |s| {
            s.allow_local_ports
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        }),
        folders: state.map_or(Vec::new(), |s| s.extra_folders.clone()),
    }
}

fn split_list(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Hosts, one per line or comma separated, without duplicates.
pub fn parse_hosts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for host in split_list(text) {
        if !out.iter().any(|h| h == host) {
            out.push(host.to_owned());
        }
    }
    out
}

/// Ports 1-65535, comma or space separated; `Err` names the first bad entry.
pub fn parse_ports(text: &str) -> Result<Vec<u32>, String> {
    let mut ports: Vec<u32> = Vec::new();
    for entry in split_list(text) {
        let port = if entry.bytes().all(|b| b.is_ascii_digit()) {
            entry.parse::<u32>().ok()
        } else {
            None
        };
        match port {
            Some(p) if (1..=65535).contains(&p) => {
                if !ports.contains(&p) {
                    ports.push(p);
                }
            }
            _ => return Err(entry.to_owned()),
        }
    }
    Ok(ports)
}

/// The complete setting a draft stands for (`PiProjectSandboxSetting`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSandboxSetting {
    pub mode: String,
    pub allow_hosts: Vec<String>,
    pub allow_local_ports: Vec<u32>,
    pub extra_folders: Vec<ExtraFolder>,
}

/// `buildSetting`. Folder rows with an empty path are drafts and are left
/// out; the server checks everything else (absolute paths, host syntax,
/// limits) and refuses a bad setting.
pub fn build_setting(draft: &ProjectSandboxDraft) -> Result<ProjectSandboxSetting, String> {
    let ports = parse_ports(&draft.ports_text)
        .map_err(|bad| format!("\"{bad}\" is not a port number from 1 to 65535."))?;
    Ok(ProjectSandboxSetting {
        mode: draft.mode.clone(),
        allow_hosts: parse_hosts(&draft.hosts_text),
        allow_local_ports: ports,
        extra_folders: draft
            .folders
            .iter()
            .map(|f| ExtraFolder {
                path: f.path.trim().to_owned(),
                access: f.access.clone(),
            })
            .filter(|f| !f.path.is_empty())
            .collect(),
    })
}

/// `settingToSave`: a draft that cannot be built saves nothing and reports
/// why, except when it turns the sandbox off. Off must not wait on an
/// unfinished grant, so it is saved with the grants the server already holds.
pub fn setting_to_save(
    draft: &ProjectSandboxDraft,
    state: Option<&ProjectSandboxState>,
) -> (Option<ProjectSandboxSetting>, Option<String>) {
    match build_setting(draft) {
        Ok(setting) => (Some(setting), None),
        Err(error) => match state {
            Some(state) if draft.mode == MODE_OFF => (
                Some(ProjectSandboxSetting {
                    mode: MODE_OFF.to_owned(),
                    allow_hosts: state.allow_hosts.clone(),
                    allow_local_ports: state.allow_local_ports.clone(),
                    extra_folders: state.extra_folders.clone(),
                }),
                Some(error),
            ),
            _ => (None, Some(error)),
        },
    }
}

/// `settingUpdate`: only the fields that differ from what the server holds,
/// as far as this device knows. The server keeps the rest, so a copy that
/// went stale here cannot undo another device's change.
pub fn setting_update(
    setting: &ProjectSandboxSetting,
    state: Option<&ProjectSandboxState>,
) -> ProjectSandboxUpdate {
    let saved_mode = choice_of(state);
    let empty_hosts = Vec::new();
    let empty_ports = Vec::new();
    let empty_folders = Vec::new();
    let saved_hosts = state.map_or(&empty_hosts, |s| &s.allow_hosts);
    let saved_ports = state.map_or(&empty_ports, |s| &s.allow_local_ports);
    let saved_folders = state.map_or(&empty_folders, |s| &s.extra_folders);
    let mut update = ProjectSandboxUpdate::default();
    if setting.mode != saved_mode {
        update.mode = Some(setting.mode.clone());
    }
    if &setting.allow_hosts != saved_hosts {
        update.allow_hosts = Some(setting.allow_hosts.clone());
    }
    if &setting.allow_local_ports != saved_ports {
        update.allow_local_ports = Some(setting.allow_local_ports.clone());
    }
    if &setting.extra_folders != saved_folders {
        update.extra_folders = Some(setting.extra_folders.clone());
    }
    update
}

/// `settingDiffers`.
pub fn setting_differs(
    setting: &ProjectSandboxSetting,
    state: Option<&ProjectSandboxState>,
) -> bool {
    !setting_update(setting, state).is_empty()
}

/// `HOST_PRESETS.github`: plain hosts; nono matches names exactly and every
/// entry widens what the agent can reach.
pub const HOSTS_GITHUB: &[&str] = &[
    "github.com",
    "api.github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// `HOST_PRESETS.registries`.
pub const HOSTS_REGISTRIES: &[&str] = &[
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "proxy.golang.org",
    "sum.golang.org",
    "rubygems.org",
    "index.rubygems.org",
    "repo.maven.apache.org",
    "jsr.io",
    "npm.jsr.io",
];

/// `withPreset`: `hosts` then every host of `preset`, no duplicates.
pub fn with_preset(hosts: &[String], preset: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for host in hosts
        .iter()
        .map(String::as_str)
        .chain(preset.iter().copied())
    {
        if !out.iter().any(|h| h == host) {
            out.push(host.to_owned());
        }
    }
    out
}

/// `hasPreset`.
pub fn has_preset(hosts: &[String], preset: &[&str]) -> bool {
    preset.iter().all(|p| hosts.iter().any(|h| h == p))
}

/// `sandboxLimitsAccepted`: the saved default is the server's newest answer;
/// the launcher's flag covers a default that did not load.
pub fn limits_accepted(launcher: &LauncherStatus, defaults: Option<&SandboxDefaults>) -> bool {
    if let Some(accepted) = defaults.and_then(|d| d.accepted_limits.as_ref()) {
        return launcher.limits.iter().all(|l| accepted.contains(l));
    }
    launcher.limits_accepted == Some(true)
}

/// `sandboxLimitsUpdate`. It never carries a mode: the mode shown for an
/// unreadable stored default is a placeholder, and saving it would turn the
/// default off unasked.
pub fn limits_update(limits: &[String], accept: bool) -> SandboxDefaultsUpdate {
    SandboxDefaultsUpdate {
        accepted_limits: Some(if accept { limits.to_vec() } else { Vec::new() }),
        ..SandboxDefaultsUpdate::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(mode: &str, choice: Option<&str>) -> ProjectSandboxState {
        ProjectSandboxState {
            project_id: "path_x".into(),
            mode: mode.into(),
            launcher: None,
            availability: Availability {
                state: "off".into(),
                reason: None,
            },
            choice: choice.map(str::to_owned),
            allow_hosts: vec!["github.com".into()],
            allow_local_ports: vec![3000],
            extra_folders: vec![ExtraFolder {
                path: "/data".into(),
                access: "read".into(),
            }],
        }
    }

    fn defaults(mode: &str, invalid: bool) -> SandboxDefaults {
        SandboxDefaults {
            mode: mode.into(),
            allow_hosts: vec![],
            accepted_limits: None,
            invalid,
        }
    }

    #[test]
    fn choice_falls_back_to_the_running_mode_then_default() {
        assert_eq!(choice_of(Some(&state("nono", Some("default")))), "default");
        assert_eq!(choice_of(Some(&state("nono", None))), "nono");
        assert_eq!(choice_of(None), "default");
    }

    #[test]
    fn choice_sandboxes_follows_the_default_only_for_default() {
        assert!(choice_sandboxes("nono", None, None));
        assert!(!choice_sandboxes(
            "off",
            Some(&defaults("nono", false)),
            None
        ));
        assert!(choice_sandboxes(
            "default",
            Some(&defaults("nono", false)),
            None
        ));
        assert!(!choice_sandboxes(
            "default",
            Some(&defaults("off", false)),
            None
        ));
        // An unreadable default fails closed.
        assert!(choice_sandboxes(
            "default",
            Some(&defaults("off", true)),
            None
        ));
        // An unknown default uses what the project runs with now.
        assert!(choice_sandboxes(
            "default",
            None,
            Some(&state("nono", None))
        ));
        assert!(!choice_sandboxes("default", None, None));
    }

    #[test]
    fn draft_from_state_joins_the_lists() {
        let draft = draft_from_state(Some(&state("nono", Some("nono"))));
        assert_eq!(draft.mode, "nono");
        assert_eq!(draft.hosts_text, "github.com");
        assert_eq!(draft.ports_text, "3000");
        assert_eq!(draft.folders.len(), 1);
        let empty = draft_from_state(None);
        assert_eq!(
            (empty.mode.as_str(), empty.hosts_text.as_str()),
            ("default", "")
        );
    }

    #[test]
    fn hosts_split_on_lines_commas_and_spaces_without_duplicates() {
        assert_eq!(
            parse_hosts("a.com, b.com\nc.com  a.com\n"),
            vec!["a.com", "b.com", "c.com"]
        );
        assert!(parse_hosts("  ").is_empty());
    }

    #[test]
    fn ports_are_1_to_65535_and_report_the_first_bad_entry() {
        assert_eq!(parse_ports("3000, 8080 3000"), Ok(vec![3000, 8080]));
        assert_eq!(parse_ports(""), Ok(vec![]));
        assert_eq!(parse_ports("80, 0, x"), Err("0".into()));
        assert_eq!(parse_ports("65536"), Err("65536".into()));
        assert_eq!(parse_ports("12ab"), Err("12ab".into()));
        assert_eq!(parse_ports("-1"), Err("-1".into()));
    }

    #[test]
    fn build_setting_drops_blank_folder_rows_and_names_bad_ports() {
        let mut draft = draft_from_state(None);
        draft.mode = "nono".into();
        draft.ports_text = "8080".into();
        draft.folders = vec![
            ExtraFolder {
                path: "  ".into(),
                access: "read".into(),
            },
            ExtraFolder {
                path: " /srv ".into(),
                access: "readWrite".into(),
            },
        ];
        let setting = build_setting(&draft).unwrap();
        assert_eq!(setting.allow_local_ports, vec![8080]);
        assert_eq!(
            setting.extra_folders,
            vec![ExtraFolder {
                path: "/srv".into(),
                access: "readWrite".into()
            }]
        );
        draft.ports_text = "http".into();
        assert_eq!(
            build_setting(&draft).unwrap_err(),
            "\"http\" is not a port number from 1 to 65535."
        );
    }

    #[test]
    fn turning_off_saves_the_grants_the_server_holds_even_with_a_bad_draft() {
        let held = state("nono", Some("nono"));
        let mut draft = draft_from_state(Some(&held));
        draft.mode = "off".into();
        draft.ports_text = "oops".into();
        let (setting, error) = setting_to_save(&draft, Some(&held));
        let setting = setting.unwrap();
        assert_eq!(setting.mode, "off");
        assert_eq!(setting.allow_local_ports, vec![3000]);
        assert!(error.is_some());
        // Any other bad draft saves nothing.
        draft.mode = "nono".into();
        assert_eq!(setting_to_save(&draft, Some(&held)).0, None);
        draft.mode = "off".into();
        assert_eq!(setting_to_save(&draft, None).0, None);
    }

    #[test]
    fn update_carries_only_the_changed_fields() {
        let held = state("nono", Some("nono"));
        let mut setting = build_setting(&draft_from_state(Some(&held))).unwrap();
        assert!(!setting_differs(&setting, Some(&held)));
        setting.allow_hosts.push("npmjs.org".into());
        let update = setting_update(&setting, Some(&held));
        assert_eq!(
            update.allow_hosts,
            Some(vec!["github.com".into(), "npmjs.org".into()])
        );
        assert!(
            update.mode.is_none()
                && update.allow_local_ports.is_none()
                && update.extra_folders.is_none()
        );
        setting.mode = "off".into();
        assert_eq!(
            setting_update(&setting, Some(&held)).mode.as_deref(),
            Some("off")
        );
        // With no state, empty lists are not changes.
        let fresh = build_setting(&draft_from_state(None)).unwrap();
        assert!(!setting_differs(&fresh, None));
    }

    #[test]
    fn update_serialises_only_set_fields() {
        let update = ProjectSandboxUpdate {
            allow_local_ports: Some(vec![80]),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&update).unwrap(),
            r#"{"allowLocalPorts":[80]}"#
        );
    }

    #[test]
    fn presets_add_without_duplicates() {
        let hosts = vec!["github.com".to_owned(), "example.com".to_owned()];
        assert!(!has_preset(&hosts, HOSTS_GITHUB));
        let widened = with_preset(&hosts, HOSTS_GITHUB);
        assert!(has_preset(&widened, HOSTS_GITHUB));
        assert_eq!(widened.iter().filter(|h| *h == "github.com").count(), 1);
        assert_eq!(widened[..2], hosts[..]);
    }

    #[test]
    fn limits_acceptance_prefers_the_saved_default() {
        let launcher = LauncherStatus {
            id: "nono".into(),
            available: true,
            version: None,
            reason: None,
            limits: vec!["UNIX_SOCKETS".into()],
            limits_accepted: Some(false),
        };
        let mut d = defaults("nono", false);
        assert!(!limits_accepted(&launcher, Some(&d)));
        d.accepted_limits = Some(vec!["UNIX_SOCKETS".into()]);
        assert!(limits_accepted(&launcher, Some(&d)));
        d.accepted_limits = Some(vec![]);
        assert!(!limits_accepted(&launcher, Some(&d)));
        let unreadable = LauncherStatus {
            limits_accepted: Some(true),
            ..launcher.clone()
        };
        assert!(limits_accepted(&unreadable, None));
        let update = limits_update(&launcher.limits, true);
        assert_eq!(update.mode, None);
        assert_eq!(
            update.accepted_limits,
            Some(vec!["UNIX_SOCKETS".to_owned()])
        );
        assert_eq!(
            limits_update(&launcher.limits, false).accepted_limits,
            Some(vec![])
        );
    }

    #[test]
    fn wire_types_decode_older_server_answers() {
        let state: ProjectSandboxState = serde_json::from_str(
            r#"{"projectId":"p","mode":"off","availability":{"state":"off"}}"#,
        )
        .unwrap();
        assert!(state.allow_hosts.is_empty() && state.choice.is_none());
        let launcher: LauncherStatus =
            serde_json::from_str(r#"{"id":"nono","available":false,"reason":"NOT_INSTALLED"}"#)
                .unwrap();
        assert!(launcher.limits.is_empty());
    }
}
