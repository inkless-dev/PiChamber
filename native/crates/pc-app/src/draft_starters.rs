//! Draft starter logic, ported from `draftStarters.ts`, the pure parts of
//! `useDraftStarters.ts`, `usePromptTemplatesStore.ts` (`toPrompts`) and the
//! draft-starter part of `pichamberConfig.ts` (plus `projectId.ts`). No IO: the
//! shell reads and writes the files and HTTP bodies and feeds them through
//! these functions.
//!
//! The React runtime-key logic (`getRuntimeKey`, runtime-switch subscriptions,
//! prompt cache keys) is left out. Native has one runtime per connection, so a
//! runtime switch drops the whole connection. The caller computes
//! `authoritative` (a successful prompt fetch for the effective directory) and
//! passes only the matching directory's prompts.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

// ------------------------------------------------------------------- refs

/// `BuiltinTextStarterKey`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinKey {
    Explore,
    Plan,
    Review,
    FindBugs,
    WriteTests,
}

impl BuiltinKey {
    /// `BUILTIN_TEXT_STARTER_KEYS`.
    pub const ALL: [BuiltinKey; 5] = [
        BuiltinKey::Explore,
        BuiltinKey::Plan,
        BuiltinKey::Review,
        BuiltinKey::FindBugs,
        BuiltinKey::WriteTests,
    ];

    /// The persisted key string.
    pub fn as_str(self) -> &'static str {
        match self {
            BuiltinKey::Explore => "explore",
            BuiltinKey::Plan => "plan",
            BuiltinKey::Review => "review",
            BuiltinKey::FindBugs => "find-bugs",
            BuiltinKey::WriteTests => "write-tests",
        }
    }

    /// `isBuiltinTextStarterKey`.
    pub fn parse(value: &str) -> Option<BuiltinKey> {
        Self::ALL.into_iter().find(|k| k.as_str() == value)
    }

    /// `BUILTIN_TEXT_STARTERS[key]`.
    pub fn starter(self) -> BuiltinStarter {
        match self {
            BuiltinKey::Explore => BuiltinStarter {
                label: "Explore the codebase",
                icon: "compass-3",
                text: "Explore this codebase and explain how it works. Start with an overview, then key files and data flow.",
            },
            BuiltinKey::Plan => BuiltinStarter {
                label: "Plan the work",
                icon: "list-check-2",
                text: "Plan this work before coding. Break it into small steps, list files to change, and call out risks.",
            },
            BuiltinKey::Review => BuiltinStarter {
                label: "Review my changes",
                icon: "file-search",
                text: "Review my current changes for bugs, edge cases, and regressions. Suggest specific fixes.",
            },
            BuiltinKey::FindBugs => BuiltinStarter {
                label: "Find bugs",
                icon: "bug",
                text: "Find bugs in the current selection. List each issue with what is wrong and a minimal fix.",
            },
            BuiltinKey::WriteTests => BuiltinStarter {
                label: "Write tests",
                icon: "flask",
                text: "Write tests for the current selection. Cover the happy path, edge cases, and failure modes.",
            },
        }
    }
}

/// One `BUILTIN_TEXT_STARTERS` entry. `icon` is the React icon-name string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinStarter {
    pub label: &'static str,
    pub icon: &'static str,
    pub text: &'static str,
}

/// `DraftStarterPromptRef['scope']`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefScope {
    Global,
    Project,
}

/// `DraftStarterRef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StarterRef {
    Prompt {
        name: String,
        scope: Option<RefScope>,
    },
    Text {
        key: BuiltinKey,
    },
}

impl StarterRef {
    /// A prompt ref without a scope.
    pub fn prompt(name: &str) -> StarterRef {
        StarterRef::Prompt {
            name: name.to_owned(),
            scope: None,
        }
    }
}

/// `DEFAULT_GLOBAL_STARTERS`.
pub fn default_global_starters() -> Vec<StarterRef> {
    BuiltinKey::ALL
        .into_iter()
        .map(|key| StarterRef::Text { key })
        .collect()
}

/// `PROMPT_FALLBACK_ICON`.
pub const PROMPT_FALLBACK_ICON: &str = "book-open";

/// `PROMPT_NAME_PATTERN` (`/^[^\s/]+$/`).
fn valid_prompt_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c == '/' || c.is_whitespace() || c == '\u{feff}')
}

/// `starterKey`.
pub fn starter_key(r: &StarterRef) -> String {
    match r {
        StarterRef::Prompt { name, .. } => format!("prompt:{name}"),
        StarterRef::Text { key } => format!("text:{}", key.as_str()),
    }
}

/// `sameStarter`.
pub fn same_starter(a: &StarterRef, b: &StarterRef) -> bool {
    match (a, b) {
        (StarterRef::Prompt { name: x, .. }, StarterRef::Prompt { name: y, .. }) => x == y,
        (StarterRef::Text { key: x }, StarterRef::Text { key: y }) => x == y,
        _ => false,
    }
}

/// `normalizeStarterLabel`: "review-code" -> "Review code".
pub fn normalize_starter_label(name: &str) -> String {
    let stripped = name.strip_prefix('/').unwrap_or(name);
    let spaced: String = stripped
        .chars()
        .map(|c| if c == '-' || c == '_' { ' ' } else { c })
        .collect();
    let base = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = base.chars();
    match chars.next() {
        None => name.to_owned(),
        Some(first) => first.to_uppercase().chain(chars).collect(),
    }
}

/// `sanitizeStarterRefs` / `sanitizeStarterRefs(config?.draftStarters)`:
/// parse persisted refs defensively. Keeps valid prompt refs and known
/// built-in text refs, drops legacy skill/command records, dedupes by
/// `starterKey`. Idempotent. Non-arrays give an empty list.
pub fn sanitize_starter_refs(value: &Value) -> Vec<StarterRef> {
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        let Some(record) = entry.as_object() else {
            continue;
        };
        let r = match record.get("type").and_then(Value::as_str) {
            Some("text") => {
                let Some(key) = record
                    .get("key")
                    .and_then(Value::as_str)
                    .and_then(BuiltinKey::parse)
                else {
                    continue;
                };
                StarterRef::Text { key }
            }
            Some("prompt") => {
                let name = record
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if !valid_prompt_name(name) {
                    continue;
                }
                let scope = match record.get("scope").and_then(Value::as_str) {
                    Some("global") => Some(RefScope::Global),
                    Some("project") => Some(RefScope::Project),
                    _ => None,
                };
                StarterRef::Prompt {
                    name: name.to_owned(),
                    scope,
                }
            }
            _ => continue,
        };
        if seen.insert(starter_key(&r)) {
            out.push(r);
        }
    }
    out
}

/// Serialize refs in the shape React stores (`{type:'prompt', name, scope?}` /
/// `{type:'text', key}`), for the `draftStarters` ui-settings key and the
/// project config.
pub fn refs_to_json(refs: &[StarterRef]) -> Value {
    Value::Array(
        refs.iter()
            .map(|r| match r {
                StarterRef::Prompt { name, scope } => {
                    let mut m = Map::new();
                    m.insert("type".into(), json!("prompt"));
                    m.insert("name".into(), json!(name));
                    match scope {
                        Some(RefScope::Global) => {
                            m.insert("scope".into(), json!("global"));
                        }
                        Some(RefScope::Project) => {
                            m.insert("scope".into(), json!("project"));
                        }
                        None => {}
                    }
                    Value::Object(m)
                }
                StarterRef::Text { key } => json!({"type": "text", "key": key.as_str()}),
            })
            .collect(),
    )
}

// ---------------------------------------------------------------- prompts

/// `PromptTemplateLocation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptLocation {
    Global,
    Project,
    Package,
    Path,
}

/// `PromptTemplate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub content: Option<String>,
    pub location: PromptLocation,
    pub editable: bool,
}

/// `toPrompts`: the `prompts` array of a `GET /api/pi/resources` body. Unknown
/// location becomes `Path`; `editable` is true only for a literal `true`.
/// Entries that are not objects with string `id` and `name` are skipped (React
/// would pass `undefined` through).
pub fn prompts_from_resources(value: &Value) -> Vec<PromptTemplate> {
    let Some(list) = value.get("prompts").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|p| {
            let id = p.get("id")?.as_str()?.to_owned();
            let name = p.get("name")?.as_str()?.to_owned();
            let location = match p.get("location").and_then(Value::as_str) {
                Some("global") => PromptLocation::Global,
                Some("project") => PromptLocation::Project,
                Some("package") => PromptLocation::Package,
                _ => PromptLocation::Path,
            };
            Some(PromptTemplate {
                id,
                name,
                description: p
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                content: p.get("content").and_then(Value::as_str).map(str::to_owned),
                location,
                editable: p.get("editable").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect()
}

/// `pickPromptWinner`: project > global > package/path, editable preferred;
/// the first candidate wins ties.
pub fn pick_prompt_winner(candidates: &[PromptTemplate]) -> Option<&PromptTemplate> {
    let mut winner = None;
    let mut winner_rank = -1;
    for c in candidates {
        let base = match c.location {
            PromptLocation::Project => 2,
            PromptLocation::Global => 1,
            _ => 0,
        };
        // React ranks with `+ 0.5`; doubled to stay integral.
        let rank = base * 2 + i32::from(c.editable);
        if rank > winner_rank {
            winner = Some(c);
            winner_rank = rank;
        }
    }
    winner
}

/// `buildPromptWinnerMap`.
pub fn build_prompt_winner_map(prompts: &[PromptTemplate]) -> HashMap<String, PromptTemplate> {
    let mut by_name: HashMap<&str, Vec<PromptTemplate>> = HashMap::new();
    for p in prompts {
        by_name.entry(p.name.as_str()).or_default().push(p.clone());
    }
    by_name
        .into_iter()
        .filter_map(|(name, candidates)| {
            pick_prompt_winner(&candidates).map(|w| (name.to_owned(), w.clone()))
        })
        .collect()
}

// ----------------------------------------------------------- resolution

/// `StarterGroup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Global,
    Project,
}

impl Group {
    fn as_str(self) -> &'static str {
        match self {
            Group::Global => "global",
            Group::Project => "project",
        }
    }
}

/// `ResolvedStarter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStarter {
    pub id: String,
    pub r#ref: StarterRef,
    pub group: Group,
    pub label: String,
    /// React icon-name string.
    pub icon: String,
    /// Text to insert into the composer: `/name ` for prompts, literal text for
    /// built-ins.
    pub insert_text: String,
    /// Bare prompt name; empty for built-in text.
    pub prompt_name: String,
}

/// `chipId`.
pub fn chip_id(group: Group, r: &StarterRef) -> String {
    format!("{}:{}", group.as_str(), starter_key(r))
}

/// The `resolve` callback. A prompt missing from the catalog resolves to
/// `None` only when `authoritative` (a successful fetch for the effective
/// directory); otherwise the chip is preserved.
pub fn resolve(
    r: &StarterRef,
    group: Group,
    prompt_by_name: &HashMap<String, PromptTemplate>,
    authoritative: bool,
) -> Option<ResolvedStarter> {
    match r {
        StarterRef::Text { key } => {
            let b = key.starter();
            Some(ResolvedStarter {
                id: chip_id(group, r),
                r#ref: r.clone(),
                group,
                label: b.label.to_owned(),
                icon: b.icon.to_owned(),
                insert_text: b.text.to_owned(),
                prompt_name: String::new(),
            })
        }
        StarterRef::Prompt { name, .. } => {
            if !prompt_by_name.contains_key(name) && authoritative {
                return None;
            }
            Some(ResolvedStarter {
                id: chip_id(group, r),
                r#ref: r.clone(),
                group,
                label: normalize_starter_label(name),
                icon: PROMPT_FALLBACK_ICON.to_owned(),
                insert_text: format!("/{name} "),
                prompt_name: name.clone(),
            })
        }
    }
}

/// `dedupeStarterInvocations`, over `ResolvedStarter::insert_text` (trimmed).
/// Project claims an invocation first. Returns `(project, global)`.
pub fn dedupe_starter_invocations(
    project: Vec<ResolvedStarter>,
    global: Vec<ResolvedStarter>,
) -> (Vec<ResolvedStarter>, Vec<ResolvedStarter>) {
    let mut seen = HashSet::new();
    let mut dedupe = |list: Vec<ResolvedStarter>| -> Vec<ResolvedStarter> {
        list.into_iter()
            .filter(|s| seen.insert(s.insert_text.trim().to_owned()))
            .collect()
    };
    let project = dedupe(project);
    let global = dedupe(global);
    (project, global)
}

/// `globalRaw ?? DEFAULT_GLOBAL_STARTERS`.
pub fn global_refs(raw: Option<&[StarterRef]>) -> Vec<StarterRef> {
    raw.map_or_else(default_global_starters, <[StarterRef]>::to_vec)
}

/// The `global` / `project` memos: resolve both lists, then dedupe with
/// project winning. Returns `(global, project)`. `prompts` must already be
/// scoped to the effective directory.
pub fn resolve_lists(
    global_refs: &[StarterRef],
    project_refs: &[StarterRef],
    prompts: &[PromptTemplate],
    authoritative: bool,
) -> (Vec<ResolvedStarter>, Vec<ResolvedStarter>) {
    let by_name = build_prompt_winner_map(prompts);
    let g: Vec<_> = global_refs
        .iter()
        .filter_map(|r| resolve(r, Group::Global, &by_name, authoritative))
        .collect();
    let p: Vec<_> = project_refs
        .iter()
        .filter_map(|r| resolve(r, Group::Project, &by_name, authoritative))
        .collect();
    let (project, global) = dedupe_starter_invocations(p, g);
    (global, project)
}

/// `PinnableItem['scope']`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinScope {
    User,
    Project,
}

/// `PinnableItem` (the type is always `prompt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnableItem {
    pub name: String,
    pub label: String,
    pub icon: String,
    pub scope: PinScope,
}

/// The `pinnable` memo: editable global/project prompts, one row per name
/// (project wins), minus names already pinned in either list.
pub fn pinnable(
    scoped_prompts: &[PromptTemplate],
    global_refs: &[StarterRef],
    project_refs: &[StarterRef],
) -> Vec<PinnableItem> {
    let pinned: HashSet<String> = global_refs
        .iter()
        .chain(project_refs)
        .map(starter_key)
        .collect();
    let mut items: Vec<PinnableItem> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for p in scoped_prompts {
        if !p.editable {
            continue;
        }
        let scope = match p.location {
            PromptLocation::Project => PinScope::Project,
            PromptLocation::Global => PinScope::User,
            _ => continue,
        };
        let item = PinnableItem {
            name: p.name.clone(),
            label: normalize_starter_label(&p.name),
            icon: PROMPT_FALLBACK_ICON.to_owned(),
            scope,
        };
        match index.get(p.name.as_str()) {
            None => {
                index.insert(p.name.as_str(), items.len());
                items.push(item);
            }
            Some(&i) => {
                if scope == PinScope::Project && items[i].scope != PinScope::Project {
                    items[i] = item;
                }
            }
        }
    }
    items
        .into_iter()
        .filter(|i| !pinned.contains(&format!("prompt:{}", i.name)))
        .collect()
}

// ------------------------------------------------------------ list edits

/// `addStarter`: the new ref list for the affected group, or `None` when
/// nothing changes (project item without a project, or already pinned).
/// `global` is the effective global list (see [`global_refs`]).
pub fn add_starter(
    item: &PinnableItem,
    has_project: bool,
    global: &[StarterRef],
    project: &[StarterRef],
) -> Option<(Group, Vec<StarterRef>)> {
    let r = StarterRef::prompt(&item.name);
    let (group, base) = if item.scope == PinScope::Project {
        if !has_project {
            return None;
        }
        (Group::Project, project)
    } else {
        (Group::Global, global)
    };
    if base.iter().any(|x| same_starter(x, &r)) {
        return None;
    }
    let mut next = base.to_vec();
    next.push(r);
    Some((group, next))
}

/// `removeStarter`: `base` (the group's effective list) without `r`.
pub fn remove_starter(base: &[StarterRef], r: &StarterRef) -> Vec<StarterRef> {
    base.iter()
        .filter(|x| !same_starter(x, r))
        .cloned()
        .collect()
}

/// `reorder`: `arrayMove` from the chip `from_id` to the position of `to_id`
/// within `base` (the group's effective list). `None` when either id is
/// missing or they are equal.
pub fn reorder(
    group: Group,
    base: &[StarterRef],
    from_id: &str,
    to_id: &str,
) -> Option<Vec<StarterRef>> {
    let from = base.iter().position(|r| chip_id(group, r) == from_id)?;
    let to = base.iter().position(|r| chip_id(group, r) == to_id)?;
    if from == to {
        return None;
    }
    let mut next = base.to_vec();
    let moved = next.remove(from);
    next.insert(to, moved);
    Some(next)
}

// ---------------------------------------------------------- project config

/// `normalize` in `pichamberConfig.ts`: forward slashes, no trailing slashes,
/// `/` kept.
pub fn normalize_config_path(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let replaced = value.replace('\\', "/");
    if replaced == "/" {
        return replaced;
    }
    replaced.trim_end_matches('/').to_owned()
}

/// `joinPath`.
pub fn join_config_path(base: &str, segment: &str) -> String {
    let base = normalize_config_path(base);
    let clean = segment
        .replace('\\', "/")
        .trim_start_matches('/')
        .trim_end_matches('/')
        .to_owned();
    if base.is_empty() || base == "/" {
        format!("/{clean}")
    } else {
        format!("{base}/{clean}")
    }
}

/// `getLegacyConfigPath`: `<project>/.pichamber/pichamber.json`.
pub fn legacy_config_path(project_directory: &str) -> String {
    join_config_path(
        &join_config_path(project_directory, ".pichamber"),
        "pichamber.json",
    )
}

fn base64_url_nopad(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(T[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(T[n as usize & 63] as char);
        }
    }
    out
}

/// `createProjectIdFromPath` (`projectId.ts`): `path_` + URL-safe base64 of the
/// slash-normalised UTF-8 path. Empty for a blank path.
pub fn create_project_id_from_path(project_path: &str) -> String {
    let replaced = project_path.replace('\\', "/");
    let normalized = replaced.trim_end_matches('/').trim();
    if normalized.is_empty() {
        return String::new();
    }
    format!("path_{}", base64_url_nopad(normalized.as_bytes()))
}

/// `resolveConfigProjectId`.
pub fn resolve_config_project_id(project_path: &str) -> Option<String> {
    let normalized = normalize_config_path(project_path.trim());
    if normalized.is_empty() {
        return None;
    }
    Some(create_project_id_from_path(&normalized)).filter(|id| !id.is_empty())
}

/// `getUserProjectsDirectory`: `<pichamberDataDir>/projects`, falling back to
/// `<home>/.config/pichamber/projects` for a server that reports no data dir.
pub fn user_projects_dir(pichamber_data_dir: Option<&str>, home: Option<&str>) -> Option<String> {
    if let Some(dir) = pichamber_data_dir
        .map(normalize_config_path)
        .filter(|d| !d.is_empty())
    {
        return Some(join_config_path(&dir, "projects"));
    }
    let home = home.map(normalize_config_path).filter(|h| !h.is_empty())?;
    Some(
        [".config", "pichamber", "projects"]
            .iter()
            .fold(home, |acc, seg| join_config_path(&acc, seg)),
    )
}

/// `getUserConfigPath`: `<data dir>/projects/<projectId>.json` for a project.
pub fn user_config_path(
    pichamber_data_dir: Option<&str>,
    home: Option<&str>,
    project_path: &str,
) -> Option<String> {
    let base = user_projects_dir(pichamber_data_dir, home)?;
    let id = resolve_config_project_id(project_path)?;
    Some(join_config_path(&base, &format!("{id}.json")))
}

/// `parseConfig` in `readPiChamberConfig`: trimmed text parsed as a JSON
/// object, else `None`.
pub fn parse_config(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(trimmed)
        .ok()
        .filter(Value::is_object)
}

/// `getProjectDraftStarters`: read `draftStarters` out of a parsed config.
pub fn draft_starters_from_config(config: Option<&Value>) -> Vec<StarterRef> {
    config
        .and_then(|c| c.get("draftStarters"))
        .map_or_else(Vec::new, sanitize_starter_refs)
}

/// `saveProjectDraftStarters` -> `updatePiChamberConfig` ->
/// `writePiChamberConfig`: the JSON to write.
///
/// `read_config` is what `readPiChamberConfig` returned (user file, else the
/// migrated legacy file); `on_disk` is the current user file. Layers, in
/// order: `on_disk`, `read_config` with `draftStarters` replaced by the
/// sanitized `refs`, the server-owned `version` from `on_disk` (when
/// present), then `projectPath` set to the normalised project directory. All
/// other keys are preserved.
pub fn config_with_draft_starters(
    read_config: Option<&Value>,
    on_disk: Option<&Value>,
    project_directory: &str,
    refs: &[StarterRef],
) -> Value {
    let object = |v: Option<&Value>| v.and_then(Value::as_object).cloned().unwrap_or_default();
    let disk = object(on_disk);
    let mut merged = object(read_config);
    let sanitized = sanitize_starter_refs(&refs_to_json(refs));
    merged.insert("draftStarters".into(), refs_to_json(&sanitized));

    let mut out = disk.clone();
    out.extend(merged);
    if let Some(version) = disk.get("version") {
        out.insert("version".into(), version.clone());
    }
    out.insert(
        "projectPath".into(),
        json!(normalize_config_path(project_directory.trim())),
    );
    Value::Object(out)
}

/// Keys of a config object, for callers that only need to know what is
/// present.
#[cfg(test)]
pub fn config_keys(config: &Value) -> std::collections::BTreeSet<String> {
    config
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str) -> StarterRef {
        StarterRef::prompt(name)
    }
    fn t(key: BuiltinKey) -> StarterRef {
        StarterRef::Text { key }
    }
    fn tpl(name: &str, location: PromptLocation, editable: bool) -> PromptTemplate {
        PromptTemplate {
            id: format!("{name}-{location:?}"),
            name: name.into(),
            description: None,
            content: None,
            location,
            editable,
        }
    }

    #[test]
    fn defaults_are_the_five_builtin_text_starters() {
        assert_eq!(
            default_global_starters(),
            vec![
                t(BuiltinKey::Explore),
                t(BuiltinKey::Plan),
                t(BuiltinKey::Review),
                t(BuiltinKey::FindBugs),
                t(BuiltinKey::WriteTests),
            ]
        );
        for key in BuiltinKey::ALL {
            assert!(!key.starter().text.trim().is_empty());
            assert!(!key.starter().label.trim().is_empty());
            assert_eq!(BuiltinKey::parse(key.as_str()), Some(key));
        }
        assert_eq!(BuiltinKey::Plan.starter().icon, "list-check-2");
        assert_eq!(PROMPT_FALLBACK_ICON, "book-open");
    }

    #[test]
    fn preserves_valid_prompt_starters() {
        let v = json!([
            {"type": "prompt", "name": "review"},
            {"type": "prompt", "name": "plan-feature", "scope": "project"},
        ]);
        assert_eq!(
            sanitize_starter_refs(&v),
            vec![
                p("review"),
                StarterRef::Prompt {
                    name: "plan-feature".into(),
                    scope: Some(RefScope::Project)
                },
            ]
        );
    }

    #[test]
    fn drops_legacy_skill_command_without_conversion() {
        let v = json!([
            {"type": "skill", "name": "review"},
            {"type": "command", "name": "review"},
            {"type": "prompt", "name": "review"},
            {"type": "text", "key": "review"},
        ]);
        assert_eq!(
            sanitize_starter_refs(&v),
            vec![p("review"), t(BuiltinKey::Review)]
        );
    }

    #[test]
    fn preserves_only_known_builtin_text_keys() {
        let v = json!([
            {"type": "text", "key": "explore"},
            {"type": "text", "key": "nope"},
            {"type": "text", "name": "review"},
            {"type": "text", "key": "review"},
            {"type": "text", "key": "review"},
        ]);
        assert_eq!(
            sanitize_starter_refs(&v),
            vec![t(BuiltinKey::Explore), t(BuiltinKey::Review)]
        );
    }

    #[test]
    fn drops_retired_command_starters() {
        let v = json!([
            {"type": "command", "name": "summary"},
            {"type": "command", "name": "craft-goal"},
            {"type": "skill", "name": "code-review"},
        ]);
        assert!(sanitize_starter_refs(&v).is_empty());
    }

    #[test]
    fn rejects_invalid_prompt_names() {
        let v = json!([
            {"type": "prompt", "name": "  "},
            {"type": "prompt", "name": "bad name!"},
            {"type": "prompt", "name": "folder/name"},
            {"type": "prompt", "name": ""},
            {"type": "prompt"},
            {"type": "prompt", "name": 5},
            null,
            "review",
        ]);
        assert!(sanitize_starter_refs(&v).is_empty());
    }

    #[test]
    fn keeps_dotted_names_and_trims() {
        let v = json!([{"type": "prompt", "name": " review.v2 "}]);
        assert_eq!(sanitize_starter_refs(&v), vec![p("review.v2")]);
    }

    #[test]
    fn sanitize_dedupes_and_is_idempotent() {
        let v = json!([
            {"type": "prompt", "name": "review"},
            {"type": "prompt", "name": "review"},
        ]);
        let once = sanitize_starter_refs(&v);
        assert_eq!(once, vec![p("review")]);
        assert_eq!(sanitize_starter_refs(&refs_to_json(&once)), once);
        assert!(sanitize_starter_refs(&json!([])).is_empty());
        assert!(sanitize_starter_refs(&Value::Null).is_empty());
        assert!(sanitize_starter_refs(&json!({"type": "prompt"})).is_empty());
    }

    #[test]
    fn identity_helpers() {
        assert_eq!(starter_key(&p("review")), "prompt:review");
        assert_eq!(starter_key(&t(BuiltinKey::Review)), "text:review");
        assert!(same_starter(&p("review"), &p("review")));
        assert!(same_starter(&t(BuiltinKey::Review), &t(BuiltinKey::Review)));
        assert!(!same_starter(&p("review"), &t(BuiltinKey::Review)));
        // Scope does not affect identity.
        let scoped = StarterRef::Prompt {
            name: "review".into(),
            scope: Some(RefScope::Global),
        };
        assert!(same_starter(&scoped, &p("review")));
        assert_eq!(normalize_starter_label("review-code"), "Review code");
        assert_eq!(normalize_starter_label("/a__b  c"), "A b c");
        assert_eq!(normalize_starter_label("-"), "-");
    }

    #[test]
    fn project_prompts_override_globals() {
        let winners = build_prompt_winner_map(&[
            tpl("review", PromptLocation::Global, true),
            tpl("review", PromptLocation::Project, true),
            tpl("solo", PromptLocation::Global, true),
        ]);
        assert_eq!(winners["review"].location, PromptLocation::Project);
        assert_eq!(winners["solo"].location, PromptLocation::Global);
        let c = [
            tpl("x", PromptLocation::Package, false),
            tpl("x", PromptLocation::Global, true),
        ];
        assert_eq!(
            pick_prompt_winner(&c).map(|w| w.location),
            Some(PromptLocation::Global)
        );
        // Editable beats non-editable at the same level; first wins ties.
        let c = [
            tpl("y", PromptLocation::Global, false),
            tpl("y", PromptLocation::Global, true),
        ];
        assert!(pick_prompt_winner(&c).unwrap().editable);
        assert!(pick_prompt_winner(&[]).is_none());
    }

    fn starter_with_text(text: &str) -> ResolvedStarter {
        ResolvedStarter {
            id: String::new(),
            r#ref: p("x"),
            group: Group::Global,
            label: String::new(),
            icon: String::new(),
            insert_text: text.into(),
            prompt_name: String::new(),
        }
    }

    #[test]
    fn dedupe_never_shows_two_chips_with_same_invocation() {
        let (project, global) = dedupe_starter_invocations(
            vec![starter_with_text("/review ")],
            vec![starter_with_text("/review "), starter_with_text("/plan ")],
        );
        assert_eq!(project.len(), 1);
        assert_eq!(project[0].insert_text, "/review ");
        assert_eq!(global.len(), 1);
        assert_eq!(global[0].insert_text, "/plan ");
    }

    #[test]
    fn resolve_builtin_text() {
        let map = HashMap::new();
        let s = resolve(&t(BuiltinKey::FindBugs), Group::Global, &map, true).unwrap();
        assert_eq!(s.id, "global:text:find-bugs");
        assert_eq!(s.label, "Find bugs");
        assert_eq!(s.icon, "bug");
        assert_eq!(s.insert_text, BuiltinKey::FindBugs.starter().text);
        assert_eq!(s.prompt_name, "");
    }

    #[test]
    fn resolve_prompt_authoritative_rule() {
        let map = build_prompt_winner_map(&[tpl("review-code", PromptLocation::Global, true)]);
        let found = resolve(&p("review-code"), Group::Project, &map, true).unwrap();
        assert_eq!(found.id, "project:prompt:review-code");
        assert_eq!(found.label, "Review code");
        assert_eq!(found.icon, "book-open");
        assert_eq!(found.insert_text, "/review-code ");
        assert_eq!(found.prompt_name, "review-code");
        // Missing + authoritative: unresolved. Missing + not: preserved.
        assert!(resolve(&p("gone"), Group::Global, &map, true).is_none());
        let kept = resolve(&p("gone"), Group::Global, &map, false).unwrap();
        assert_eq!(kept.insert_text, "/gone ");
    }

    #[test]
    fn resolve_lists_dedupes_with_project_winning() {
        let prompts = [
            tpl("review", PromptLocation::Project, true),
            tpl("review", PromptLocation::Global, true),
        ];
        let (g, pr) = resolve_lists(
            &[p("review"), t(BuiltinKey::Plan)],
            &[p("review")],
            &prompts,
            true,
        );
        assert_eq!(pr.len(), 1);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].id, "global:text:plan");
        let (g, _) = resolve_lists(&[p("deleted")], &[], &prompts, true);
        assert!(g.is_empty());
    }

    #[test]
    fn pinnable_lists_editable_global_project_prompts() {
        let prompts = [
            tpl("a", PromptLocation::Global, true),
            tpl("b", PromptLocation::Package, true),
            tpl("c", PromptLocation::Global, false),
            tpl("d", PromptLocation::Global, true),
            tpl("d", PromptLocation::Project, true),
            tpl("e", PromptLocation::Project, true),
            tpl("e", PromptLocation::Global, true),
            tpl("pinned", PromptLocation::Global, true),
            tpl("pinned2", PromptLocation::Project, true),
        ];
        let items = pinnable(&prompts, &[p("pinned")], &[p("pinned2")]);
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.scope)).collect();
        assert_eq!(
            got,
            vec![
                ("a", PinScope::User),
                ("d", PinScope::Project),
                ("e", PinScope::Project),
            ]
        );
        assert_eq!(items[0].label, "A");
        assert_eq!(items[0].icon, "book-open");
        // A text ref with a prompt-like key never hides a prompt.
        let items = pinnable(&prompts[..1], &[t(BuiltinKey::Review)], &[]);
        assert_eq!(items.len(), 1);
    }

    fn item(name: &str, scope: PinScope) -> PinnableItem {
        PinnableItem {
            name: name.into(),
            label: String::new(),
            icon: String::new(),
            scope,
        }
    }

    #[test]
    fn add_starter_cases() {
        let global = default_global_starters();
        let (g, next) = add_starter(&item("a", PinScope::User), false, &global, &[]).unwrap();
        assert_eq!(g, Group::Global);
        assert_eq!(next.len(), 6);
        assert_eq!(next[5], p("a"));
        assert!(add_starter(&item("a", PinScope::User), false, &next, &[]).is_none());
        assert!(add_starter(&item("a", PinScope::Project), false, &global, &[]).is_none());
        let (g, next) = add_starter(&item("a", PinScope::Project), true, &global, &[]).unwrap();
        assert_eq!((g, next), (Group::Project, vec![p("a")]));
        assert!(add_starter(&item("a", PinScope::Project), true, &global, &[p("a")]).is_none());
    }

    #[test]
    fn remove_starter_removes_by_identity() {
        let base = vec![p("a"), t(BuiltinKey::Plan), p("b")];
        assert_eq!(
            remove_starter(&base, &p("a")),
            vec![t(BuiltinKey::Plan), p("b")]
        );
        assert_eq!(
            remove_starter(&base, &t(BuiltinKey::Plan)),
            vec![p("a"), p("b")]
        );
        assert_eq!(remove_starter(&base, &p("zzz")), base);
        assert_eq!(global_refs(Some(&[])), Vec::<StarterRef>::new());
        assert_eq!(global_refs(None), default_global_starters());
    }

    #[test]
    fn reorder_uses_array_move() {
        let base = vec![p("a"), p("b"), p("c"), p("d")];
        let id = |n: &str| format!("project:prompt:{n}");
        assert_eq!(
            reorder(Group::Project, &base, &id("a"), &id("c")),
            Some(vec![p("b"), p("c"), p("a"), p("d")])
        );
        assert_eq!(
            reorder(Group::Project, &base, &id("d"), &id("b")),
            Some(vec![p("a"), p("d"), p("b"), p("c")])
        );
        assert_eq!(reorder(Group::Project, &base, &id("a"), &id("a")), None);
        assert_eq!(reorder(Group::Project, &base, &id("a"), &id("zz")), None);
        assert_eq!(reorder(Group::Global, &base, &id("a"), &id("b")), None);
    }

    #[test]
    fn prompts_from_resources_maps_fields() {
        let body = json!({
            "prompts": [
                {"id": "1", "name": "a", "description": "d", "content": "c",
                 "location": "project", "editable": true},
                {"id": "2", "name": "b", "location": "weird", "editable": "yes"},
                {"id": "3", "name": "c", "location": "package", "description": 4},
                {"name": "no-id"},
                "junk",
            ],
            "skills": [],
        });
        let got = prompts_from_resources(&body);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].description.as_deref(), Some("d"));
        assert_eq!(got[0].content.as_deref(), Some("c"));
        assert_eq!(got[0].location, PromptLocation::Project);
        assert!(got[0].editable);
        assert_eq!(got[1].location, PromptLocation::Path);
        assert!(!got[1].editable);
        assert_eq!(got[2].location, PromptLocation::Package);
        assert_eq!(got[2].description, None);
        assert!(prompts_from_resources(&json!({})).is_empty());
    }

    #[test]
    fn refs_json_round_trip() {
        let refs = vec![
            p("review"),
            StarterRef::Prompt {
                name: "x".into(),
                scope: Some(RefScope::Global),
            },
            t(BuiltinKey::WriteTests),
        ];
        let v = refs_to_json(&refs);
        assert_eq!(
            v,
            json!([
                {"type": "prompt", "name": "review"},
                {"type": "prompt", "name": "x", "scope": "global"},
                {"type": "text", "key": "write-tests"},
            ])
        );
        assert_eq!(sanitize_starter_refs(&v), refs);
        let text = serde_json::to_string(&v).unwrap();
        assert_eq!(
            sanitize_starter_refs(&serde_json::from_str(&text).unwrap()),
            refs
        );
        assert_eq!(refs_to_json(&[]), json!([]));
    }

    #[test]
    fn project_ids_match_react() {
        // btoa("/home/u/proj") = L2hvbWUvdS9wcm9q
        assert_eq!(
            create_project_id_from_path("/home/u/proj/"),
            "path_L2hvbWUvdS9wcm9q"
        );
        // Padding stripped; '+' and '/' mapped to '-' and '_'.
        assert_eq!(create_project_id_from_path("a"), "path_YQ");
        assert_eq!(create_project_id_from_path("ab"), "path_YWI");
        assert_eq!(create_project_id_from_path("\u{fb}\u{ff}"), "path_w7vDvw");
        assert_eq!(create_project_id_from_path("C:\\x\\y\\"), "path_QzoveC95");
        assert_eq!(create_project_id_from_path("  "), "");
        assert_eq!(create_project_id_from_path("///"), "");
        assert_eq!(resolve_config_project_id("   "), None);
        assert_eq!(
            resolve_config_project_id(" /home/u/proj/ ").as_deref(),
            Some("path_L2hvbWUvdS9wcm9q")
        );
    }

    #[test]
    fn config_paths() {
        assert_eq!(
            user_config_path(Some("/data/pc/"), None, "/home/u/proj"),
            Some("/data/pc/projects/path_L2hvbWUvdS9wcm9q.json".into())
        );
        assert_eq!(
            user_config_path(None, Some("/home/u"), "/home/u/proj"),
            Some("/home/u/.config/pichamber/projects/path_L2hvbWUvdS9wcm9q.json".into())
        );
        assert_eq!(user_config_path(None, None, "/p"), None);
        assert_eq!(user_config_path(Some("/d"), None, "  "), None);
        assert_eq!(join_config_path("/", "projects"), "/projects");
        assert_eq!(
            legacy_config_path("/home/u/proj/"),
            "/home/u/proj/.pichamber/pichamber.json"
        );
        assert_eq!(normalize_config_path("C:\\a\\b\\"), "C:/a/b");
        assert_eq!(normalize_config_path("/"), "/");
    }

    #[test]
    fn config_read_and_write_preserve_other_keys() {
        assert!(parse_config("  ").is_none());
        assert!(parse_config("[1]").is_none());
        assert!(parse_config("{bad").is_none());
        let cfg = parse_config(
            r#"{"version":2,"setup-worktree":["a"],"draftStarters":[
                {"type":"prompt","name":"x"},{"type":"skill","name":"y"}]}"#,
        )
        .unwrap();
        assert_eq!(draft_starters_from_config(Some(&cfg)), vec![p("x")]);
        assert!(draft_starters_from_config(None).is_empty());
        assert!(draft_starters_from_config(Some(&json!({}))).is_empty());

        let out = config_with_draft_starters(
            Some(&cfg),
            Some(&json!({"version": 3, "extra": true, "projectPath": "/old"})),
            "/home/u/proj/",
            &[p("z"), p("z"), t(BuiltinKey::Plan)],
        );
        assert_eq!(
            out,
            json!({
                "version": 3,
                "extra": true,
                "setup-worktree": ["a"],
                "draftStarters": [
                    {"type": "prompt", "name": "z"},
                    {"type": "text", "key": "plan"},
                ],
                "projectPath": "/home/u/proj",
            })
        );
        // No existing config at all.
        let fresh = config_with_draft_starters(None, None, "/p", &[]);
        assert_eq!(fresh, json!({"draftStarters": [], "projectPath": "/p"}));
        assert_eq!(
            config_keys(&fresh).into_iter().collect::<Vec<_>>(),
            vec!["draftStarters", "projectPath"]
        );
    }

    /// Values from React's `createProjectIdFromPath` (run under Bun).
    #[test]
    fn project_ids_match_react_btoa() {
        for (path, id) in [
            ("/home/u/proj", "path_L2hvbWUvdS9wcm9q"),
            ("/root/pcdemo/repo", "path_L3Jvb3QvcGNkZW1vL3JlcG8"),
            ("/a/\u{fc}/\u{df}?>>~~", "path_L2Evw7wvw58_Pj5-fg"),
            ("/x/y?z>>>", "path_L3gveT96Pj4-"),
            ("C:/Users/\u{e9}/dev", "path_QzovVXNlcnMvw6kvZGV2"),
        ] {
            assert_eq!(create_project_id_from_path(path), id, "{path}");
        }
    }
}
