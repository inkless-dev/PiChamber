//! Blocking server calls behind the draft starters (`useDraftStarters`'s IO): the prompt
//! catalog, and the per-project starter list in the user's PiChamber config. Each runs on a
//! worker thread; the pure rules live in `draft_starters`.
//!
//! The config calls mirror `pichamberConfig.ts` request for request: `GET /api/fs/home` for
//! the data directory, `GET /api/fs/read?optional=true` for the files, `POST /api/fs/mkdir`
//! and `POST /api/fs/write` to save. Deviation: React moves a legacy
//! `<project>/.pichamber/pichamber.json` into the user config the first time it reads it;
//! native only reads the legacy file (React migrates it on its next read).

use pc_client::{CallOptions, ClientError, HttpClient, Method};
use serde_json::{Value, json};

use crate::draft_starters::{
    PromptTemplate, StarterRef, config_with_draft_starters, draft_starters_from_config,
    legacy_config_path, parse_config, prompts_from_resources, user_config_path, user_projects_dir,
};

const READ_LIMIT: u64 = 1024 * 1024;

/// `usePromptTemplatesStore`'s `CACHE_TTL_MS`: a catalog younger than this is not refetched.
const PROMPTS_TTL: std::time::Duration = std::time::Duration::from_secs(5);

/// What the draft starters know: the global list, each folder's prompts, each project's list.
#[derive(Debug, Default)]
pub struct Starters {
    /// `globalDraftStarters`: `None` until the settings carry a list (the built-in defaults).
    pub global: Option<Vec<StarterRef>>,
    /// `draftStartersVisible == false`.
    pub hidden: bool,
    /// Each folder's last loaded prompt catalog. A failed load keeps the previous one.
    pub prompts: std::collections::HashMap<String, Vec<PromptTemplate>>,
    /// Folders with a successful load: only those may drop a pinned prompt as deleted.
    pub authoritative: std::collections::HashSet<String>,
    loaded_at: std::collections::HashMap<String, std::time::Instant>,
    loading: std::collections::HashSet<String>,
    /// Each project's pinned list (`getProjectDraftStarters`), by project path.
    pub project: std::collections::HashMap<String, Vec<StarterRef>>,
}

impl Starters {
    /// `loadPrompts`' gate: `true` when a load for `directory` should start now.
    pub fn begin_prompts(&mut self, directory: &str) -> bool {
        let fresh = self
            .loaded_at
            .get(directory)
            .is_some_and(|at| at.elapsed() < PROMPTS_TTL);
        !fresh && self.loading.insert(directory.to_string())
    }

    pub fn finish_prompts(
        &mut self,
        directory: String,
        result: Result<Vec<PromptTemplate>, ClientError>,
    ) {
        self.loading.remove(&directory);
        match result {
            Ok(prompts) => {
                self.loaded_at
                    .insert(directory.clone(), std::time::Instant::now());
                self.authoritative.insert(directory.clone());
                self.prompts.insert(directory, prompts);
            }
            Err(e) => log::warn!("prompt templates: {e}"),
        }
    }

    /// Read `draftStarters` and `draftStartersVisible` from the settings snapshot
    /// (`runSettingsSync`): a list is sanitized, anything else means the defaults.
    pub fn apply_settings(&mut self, settings: &pc_protocol::server::UiSettings) {
        self.global = settings
            .0
            .get("draftStarters")
            .filter(|v| v.is_array())
            .map(crate::draft_starters::sanitize_starter_refs);
        self.hidden = settings.get_bool("draftStartersVisible") == Some(false);
    }
}

/// `GET /api/pi/resources?directory=`: the folder's prompt templates (`toPrompts`). A failure
/// is an error, never an empty catalog: only a successful load may drop a pinned prompt.
pub fn load_prompts(
    http: &HttpClient,
    directory: &str,
) -> Result<Vec<PromptTemplate>, ClientError> {
    let body: Value = http.json(
        Method::Get,
        "/api/pi/resources",
        &[("directory", directory)],
        None::<&()>,
        CallOptions::default(),
    )?;
    Ok(prompts_from_resources(&body))
}

/// `resolveServerHome`: the server's `(pichamberDataDir, home)`, blanks as absent.
fn server_home(http: &HttpClient) -> Option<(Option<String>, Option<String>)> {
    let body: Value = http
        .json(
            Method::Get,
            "/api/fs/home",
            &[],
            None::<&()>,
            CallOptions::default(),
        )
        .ok()?;
    let field = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Some((field("pichamberDataDir"), field("home")))
}

/// `readTextFile`: the file's text, or `None` when the read fails for any reason (a missing
/// optional file answers an empty 200).
fn read_text(http: &HttpClient, path: &str, directory: Option<&str>) -> Option<String> {
    let mut query = vec![("path", path), ("optional", "true")];
    if let Some(directory) = directory {
        query.push(("directory", directory));
    }
    let response = http
        .get_bytes(
            "/api/fs/read",
            &query,
            &[],
            READ_LIMIT,
            CallOptions::default(),
        )
        .ok()?;
    if response.oversized {
        return None;
    }
    String::from_utf8(response.body).ok()
}

fn post_ok(http: &HttpClient, path: &str, body: &Value) -> bool {
    http.json::<_, Value>(Method::Post, path, &[], Some(body), CallOptions::default())
        .is_ok()
}

/// Where a project's config lives: the user file's path (if the server reports a home).
fn config_path(http: &HttpClient, project_path: &str) -> Option<String> {
    let (data_dir, home) = server_home(http)?;
    user_config_path(data_dir.as_deref(), home.as_deref(), project_path)
}

/// `readPiChamberConfig`: the user file, else the legacy project-local file.
fn read_config(http: &HttpClient, project_path: &str, path: Option<&str>) -> Option<Value> {
    let project = project_path.trim();
    if project.is_empty() {
        return None;
    }
    if let Some(existing) = path
        .and_then(|p| read_text(http, p, None))
        .and_then(|t| parse_config(&t))
    {
        return Some(existing);
    }
    read_text(http, &legacy_config_path(project), Some(project)).and_then(|t| parse_config(&t))
}

/// `getProjectDraftStarters`: the project's pinned starters; anything unreadable is none.
pub fn load_project_starters(http: &HttpClient, project_path: &str) -> Vec<StarterRef> {
    let path = config_path(http, project_path);
    draft_starters_from_config(read_config(http, project_path, path.as_deref()).as_ref())
}

/// `saveProjectDraftStarters`: merge `refs` into the project's config and write it back.
/// `false` when any step fails (React only logs it).
pub fn save_project_starters(http: &HttpClient, project_path: &str, refs: &[StarterRef]) -> bool {
    let project = project_path.trim();
    if project.is_empty() {
        return false;
    }
    let Some((data_dir, home)) = server_home(http) else {
        return false;
    };
    let (Some(dir), Some(path)) = (
        user_projects_dir(data_dir.as_deref(), home.as_deref()),
        user_config_path(data_dir.as_deref(), home.as_deref(), project),
    ) else {
        return false;
    };
    let read = read_config(http, project, Some(&path));
    if !post_ok(http, "/api/fs/mkdir", &json!({ "path": dir })) {
        return false;
    }
    let on_disk = read_text(http, &path, None).and_then(|t| parse_config(&t));
    let config = config_with_draft_starters(read.as_ref(), on_disk.as_ref(), project, refs);
    let Ok(content) = serde_json::to_string_pretty(&config) else {
        return false;
    };
    post_ok(
        http,
        "/api/fs/write",
        &json!({ "path": path, "content": content }),
    )
}
