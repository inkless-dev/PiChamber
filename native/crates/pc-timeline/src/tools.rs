//! Tool row text and decisions: the non-visual half of `ToolPart.tsx`,
//! `StaticToolRow.tsx`, `toolRenderUtils.ts`, `toolPresentation.tsx`
//! (icon choice), `lib/toolHelpers.ts` (display names),
//! `lib/chat/subagentCall.ts` and `getPrimaryToolPath` (`toolDiffUtils.ts`).

use pc_protocol::ToolState;
use pc_sync::{Ms, ToolCall};
use serde_json::{Map, Value};

pub use crate::tool_format::{
    DiffStats, format_tool_duration, parse_diff_stats, to_fixed_1, write_line_count,
};

/// `normalizeToolName`: lowercased, `:N` suffix and namespace dropped.
pub fn normalize_tool_name(name: &str) -> String {
    let trimmed = name.trim().to_lowercase();
    let without_index = match trimmed.rfind(':') {
        Some(at)
            if at + 1 < trimmed.len() && trimmed[at + 1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            &trimmed[..at]
        }
        _ => trimmed.as_str(),
    };
    if without_index.contains('.')
        && let Some(last) = without_index.split('.').rfind(|s| !s.is_empty())
    {
        return last.to_owned();
    }
    without_index.to_owned()
}

/// `getToolMetadata(name).displayName`.
pub fn tool_display_name(name: &str) -> String {
    let known = match name {
        "read" => "Read file",
        "write" => "Write file",
        "edit" => "Edit file",
        "multiedit" => "Multi-Edit",
        "apply_patch" => "Apply patch",
        "bash" => "Shell command",
        "grep" => "Search files",
        "glob" => "Find files",
        "list" => "List directory",
        "task" => "Agent task",
        "webfetch" => "Fetch URL",
        "websearch" => "Web search",
        "codesearch" => "Code search",
        "todowrite" => "Update todo list",
        "todoread" => "Read todo list",
        "skill" => "Skill",
        "question" => "Question",
        "lsp" => "LSP",
        "pichamber" => "PiChamber",
        "plan_enter" => "Plan mode",
        "plan_exit" => "Build mode",
        "StructuredOutput" | "structuredoutput" => "Structured output",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    // `formatUnknownToolDisplayName`.
    let spaced: String = name
        .trim()
        .chars()
        .map(|c| if c == '_' || c == '-' { ' ' } else { c })
        .collect();
    let collapsed = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `getToolIcon`: which glyph the row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolIcon {
    Pencil,
    FileEdit,
    FileText,
    Terminal,
    Folder,
    MenuSearch,
    FileSearch,
    Globe,
    ListCheck,
    ListCheck2,
    Book,
    Agent,
    PiChamber,
    Survey,
    Scan,
    FileList,
    Task,
    GitBranch,
    Tools,
}

pub fn tool_icon(name: &str) -> ToolIcon {
    let tool = name.to_lowercase();
    match tool.as_str() {
        "edit" | "multiedit" | "apply_patch" | "str_replace" | "str_replace_based_edit_tool" => {
            ToolIcon::Pencil
        }
        "write" | "create" | "file_write" => ToolIcon::FileEdit,
        "read" | "view" | "file_read" | "cat" => ToolIcon::FileText,
        "bash" | "shell" | "cmd" | "terminal" => ToolIcon::Terminal,
        "list" | "ls" | "dir" | "list_files" => ToolIcon::Folder,
        "search" | "grep" | "find" | "ripgrep" => ToolIcon::MenuSearch,
        "glob" => ToolIcon::FileSearch,
        "fetch" | "curl" | "wget" | "webfetch" | "web-search" | "websearch" | "search_web"
        | "codesearch" | "google" | "bing" | "duckduckgo" | "perplexity" => ToolIcon::Globe,
        "todowrite" | "todoread" => ToolIcon::ListCheck,
        "structuredoutput" | "structured_output" => ToolIcon::ListCheck2,
        "skill" => ToolIcon::Book,
        "task" => ToolIcon::Agent,
        "pichamber" => ToolIcon::PiChamber,
        "question" => ToolIcon::Survey,
        "lsp" => ToolIcon::Scan,
        "plan_enter" => ToolIcon::FileList,
        "plan_exit" => ToolIcon::Task,
        t if t.starts_with("git") => ToolIcon::GitBranch,
        _ => ToolIcon::Tools,
    }
}

/// Status after `mapPart` (`pending` reads as running; unknown as completed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Completed,
    Error,
    Cancelled,
}

impl ToolStatus {
    pub fn of(state: &ToolState) -> Self {
        match state {
            ToolState::Running | ToolState::Pending => Self::Running,
            ToolState::Error => Self::Error,
            ToolState::Cancelled => Self::Cancelled,
            _ => Self::Completed,
        }
    }
}

/// `STATIC_TOOL_NAMES`: compact rows (read, skill) vs expandable `ToolPart`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolLayout {
    Expandable,
    Static,
}

pub(crate) fn obj(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

pub(crate) fn str_field<'a>(map: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    map.and_then(|m| m.get(key)).and_then(Value::as_str)
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|s| !s.trim().is_empty())
}

/// First truthy string of `filePath | file_path | path` in input, then metadata.
fn file_path_of<'a>(
    input: Option<&'a Map<String, Value>>,
    metadata: Option<&'a Map<String, Value>>,
    with_metadata: bool,
) -> Option<&'a str> {
    let keys = ["filePath", "file_path", "path"];
    let pick = |m| keys.iter().find_map(|k| non_empty(str_field(m, k)));
    pick(input).or_else(|| if with_metadata { pick(metadata) } else { None })
}

/// `getPrimaryToolPath`.
pub fn primary_tool_path(
    name: &str,
    input: Option<&Value>,
    metadata: Option<&Value>,
) -> Option<String> {
    let input = obj(input);
    let metadata = obj(metadata);
    let direct = |i| {
        ["filePath", "file_path", "path"]
            .iter()
            .find_map(|k| str_field(i, k))
            .map(str::to_owned)
    };
    match name {
        "apply_patch" => metadata
            .and_then(|m| m.get("files"))
            .and_then(Value::as_array)?
            .iter()
            .filter_map(Value::as_object)
            .filter(|f| f.get("type").and_then(Value::as_str) != Some("delete"))
            .find_map(|f| {
                ["relativePath", "filePath", "movePath"]
                    .iter()
                    .find_map(|k| non_empty(f.get(*k).and_then(Value::as_str)))
                    .map(str::to_owned)
            }),
        "edit" | "multiedit" => obj(metadata.and_then(|m| m.get("filediff")))
            .and_then(|d| d.get("file"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| direct(input)),
        "write" => direct(input),
        _ => None,
    }
}

fn normalize_display_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.trim().chars() {
        let c = if c == '\\' { '/' } else { c };
        if c == '/' && out.ends_with('/') {
            continue;
        }
        out.push(c);
    }
    if out.is_empty() || out == "/" {
        return out;
    }
    out.trim_end_matches('/').to_owned()
}

/// `getRelativePath`.
pub fn relative_path(absolute: &str, directory: &str) -> String {
    let path = normalize_display_path(absolute);
    let dir = normalize_display_path(directory);
    if path.is_empty() || dir.is_empty() {
        return path;
    }
    if path == dir {
        return ".".to_owned();
    }
    match path.strip_prefix(&format!("{dir}/")) {
        Some(rest) => rest.to_owned(),
        None => path,
    }
}

/// `subagentLaunchCount`.
pub fn subagent_launch_count(input: Option<&Value>) -> u32 {
    let Some(record) = obj(input) else { return 0 };
    let text = |k: &str| {
        record
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    };
    if !text("action").is_empty() {
        return 0;
    }
    for key in ["tasks", "chain"] {
        if let Some(list) = record.get(key).and_then(Value::as_array)
            && !list.is_empty()
        {
            return list.len() as u32;
        }
    }
    let workflow = record.get("workflow").is_some_and(truthy);
    u32::from(!text("agent").is_empty() || workflow)
}

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0 && !v.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn clip(value: &str, max: usize) -> String {
    if value.chars().count() > max {
        let head: String = value.chars().take(max - 1).collect();
        format!("{}…", head.trim_end())
    } else {
        value.to_owned()
    }
}

/// `describeSubagentCall`.
pub fn describe_subagent_call(input: Option<&Value>) -> String {
    let Some(record) = obj(input) else {
        return String::new();
    };
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned()
    };
    let agents = |key: &str| -> Vec<String> {
        record
            .get(key)
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|item| {
                        let agent = text(item.get("agent"));
                        if agent.is_empty() {
                            "agent".to_owned()
                        } else {
                            agent
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let action = text(record.get("action"));
    if !action.is_empty() {
        let options = obj(record.get("options"));
        let id: String = text(record.get("id")).chars().take(8).collect();
        let target = [
            text(options.and_then(|o| o.get("topic"))),
            id,
            text(record.get("agent")),
        ]
        .into_iter()
        .find(|s| !s.is_empty());
        return clip(
            &target.map_or(action.clone(), |t| format!("{action} · {t}")),
            100,
        );
    }
    let tasks = agents("tasks");
    if !tasks.is_empty() {
        return clip(&format!("Parallel · {}", tasks.join(", ")), 100);
    }
    let chain = agents("chain");
    if !chain.is_empty() {
        return clip(&format!("Chain · {}", chain.join(" → ")), 100);
    }
    let agent = text(record.get("agent"));
    if !agent.is_empty() {
        let task = text(record.get("task"));
        let first = task
            .lines()
            .find(|l| !l.trim().is_empty())
            .map(str::trim)
            .unwrap_or("");
        return clip(
            &if first.is_empty() {
                agent
            } else {
                format!("{agent} · {first}")
            },
            100,
        );
    }
    if record.get("workflow").is_some_and(truthy) {
        "Workflow".to_owned()
    } else {
        String::new()
    }
}

/// Context shown after the tool name.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolDescription {
    /// A file path (rendered with the file-path treatment).
    Path(String),
    Text(String),
}

/// Everything a tool row draws besides output and expansion.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolView {
    /// Normalized tool name.
    pub name: String,
    pub display_name: String,
    pub icon: ToolIcon,
    pub layout: ToolLayout,
    pub status: ToolStatus,
    /// `title` or `input.description` (shown muted, replaces the description).
    pub justification: Option<String>,
    pub description: Option<ToolDescription>,
    pub diff: Option<DiffStats>,
    pub write_lines: Option<u32>,
    /// Read rows: 1-based line to open at.
    pub read_offset: Option<u32>,
    pub started_at: Option<Ms>,
    pub ended_at: Option<Ms>,
    /// The extension supplied `render` lines (`ExtensionRenderBlock`).
    pub extension_render: bool,
}

impl ToolView {
    pub fn is_error(&self) -> bool {
        self.status == ToolStatus::Error && self.name != "task"
    }
}

fn skill_name(name: &str, tool: &ToolCall) -> Option<String> {
    let lower = name.trim().to_lowercase();
    if lower == "skill" {
        return non_empty(str_field(obj(tool.input.as_ref()), "name")).map(|s| s.trim().to_owned());
    }
    if lower != "read" {
        return None;
    }
    let pichamber = obj(obj(tool.metadata.as_ref()).and_then(|m| m.get("pichamber")));
    let skill = obj(pichamber.and_then(|p| p.get("skill")));
    non_empty(str_field(skill, "name")).map(|s| s.trim().to_owned())
}

fn read_offset(
    input: Option<&Map<String, Value>>,
    metadata: Option<&Map<String, Value>>,
) -> Option<u32> {
    let num = |m: Option<&Map<String, Value>>, k| m.and_then(|m| m.get(k)).and_then(Value::as_f64);
    let raw = num(input, "offset")
        .or_else(|| num(input, "line"))
        .or_else(|| num(metadata, "offset"))
        .or_else(|| num(metadata, "line"))?;
    (raw > 0.0).then(|| raw.floor() as u32)
}

/// `getToolDescription` + `getToolDescriptionPath` for the expandable row.
fn expandable_description(
    name: &str,
    input: Option<&Map<String, Value>>,
    metadata: Option<&Map<String, Value>>,
    tool: &ToolCall,
    directory: &str,
) -> Option<ToolDescription> {
    let path = |with_metadata| file_path_of(input, metadata, with_metadata);
    let as_path = |p: &str| Some(ToolDescription::Path(relative_path(p, directory)));
    match name {
        "edit" | "multiedit" | "read" if input.is_some() => {
            if let Some(p) = path(true) {
                return as_path(p);
            }
        }
        "write" | "create" | "file_write" | "lsp" if input.is_some() => {
            if let Some(p) = path(false) {
                return as_path(p);
            }
        }
        "apply_patch" => {
            let files = metadata
                .and_then(|m| m.get("files"))
                .and_then(Value::as_array);
            let count = files.map_or(0, Vec::len);
            if count > 1 {
                return Some(ToolDescription::Text(format!("{count} files")));
            }
            let first = files.and_then(|f| f.first()).and_then(Value::as_object);
            return ["relativePath", "filePath"]
                .iter()
                .find_map(|k| non_empty(first.and_then(|f| f.get(*k)).and_then(Value::as_str)))
                .and_then(as_path);
        }
        _ => {}
    }
    let text = match name {
        "question" => input
            .and_then(|i| i.get("questions"))
            .and_then(Value::as_array)
            .map(|q| {
                format!(
                    "Asked {} question{}",
                    q.len(),
                    if q.len() == 1 { "" } else { "s" }
                )
            }),
        "bash" => non_empty(str_field(input, "command")).map(|c| {
            c.split('\n')
                .next()
                .unwrap_or("")
                .chars()
                .take(100)
                .collect()
        }),
        "task" => non_empty(str_field(input, "description")).map(|d| d.chars().take(80).collect()),
        "subagent" => Some(describe_subagent_call(tool.input.as_ref())).filter(|s| !s.is_empty()),
        _ => None,
    };
    let text = text.or_else(|| {
        let desc = non_empty(str_field(input, "description"))
            .or_else(|| non_empty(str_field(metadata, "description")));
        match desc {
            Some(d) => Some(d.to_owned()),
            None if name == "glob" => str_field(input, "pattern").map(str::to_owned),
            None => None,
        }
    });
    text.filter(|t| !t.is_empty()).map(ToolDescription::Text)
}

/// `getToolShortDescription` for static rows (read and skill).
fn static_description(
    name: &str,
    input: Option<&Map<String, Value>>,
    metadata: Option<&Map<String, Value>>,
    directory: &str,
    skill: Option<&str>,
) -> Option<ToolDescription> {
    if let Some(skill) = skill {
        return Some(ToolDescription::Text(skill.to_owned()));
    }
    if name == "read" {
        return file_path_of(input, metadata, true)
            .map(|p| ToolDescription::Path(relative_path(p, directory)));
    }
    None
}

/// Build the row model for one tool call. `directory` resolves relative paths.
pub fn tool_view(tool: &ToolCall, directory: &str) -> ToolView {
    let name = normalize_tool_name(&tool.name);
    let input = obj(tool.input.as_ref());
    let metadata = obj(tool.metadata.as_ref());
    let layout = if matches!(name.as_str(), "read" | "skill") {
        ToolLayout::Static
    } else {
        ToolLayout::Expandable
    };
    let skill = (layout == ToolLayout::Static)
        .then(|| skill_name(&tool.name, tool))
        .flatten();
    let presentation = if skill.is_some() {
        "skill"
    } else {
        name.as_str()
    };
    let display_name = tool_display_name(if name.is_empty() {
        &tool.name
    } else {
        presentation
    });
    let description = match layout {
        ToolLayout::Static => {
            static_description(&name, input, metadata, directory, skill.as_deref())
        }
        ToolLayout::Expandable => expandable_description(&name, input, metadata, tool, directory),
    };
    let is_path = matches!(description, Some(ToolDescription::Path(_)));
    let justification = if layout == ToolLayout::Static
        || matches!(name.as_str(), "bash" | "apply_patch" | "lsp")
        || (is_path && matches!(name.as_str(), "edit" | "multiedit" | "write"))
    {
        None
    } else {
        // `state.title` (Pi sends none), then `input.description`.
        non_empty(str_field(input, "description")).map(str::to_owned)
    };
    let diff = matches!(name.as_str(), "edit" | "multiedit" | "apply_patch")
        .then(|| parse_diff_stats(tool.metadata.as_ref()))
        .flatten();
    let write_lines = (name == "write")
        .then(|| write_line_count(tool.input.as_ref()))
        .flatten();
    let extension_render = tool.render.as_ref().is_some_and(|r| {
        [&r.call, &r.result, &r.result_expanded]
            .iter()
            .any(|lines| lines.as_ref().is_some_and(|l| !l.is_empty()))
    });
    ToolView {
        icon: tool_icon(presentation),
        read_offset: (name == "read" && skill.is_none())
            .then(|| read_offset(input, metadata))
            .flatten(),
        name,
        display_name,
        layout,
        status: ToolStatus::of(&tool.state),
        justification,
        description,
        diff,
        write_lines,
        started_at: tool.started_at,
        ended_at: tool.ended_at,
        extension_render,
    }
}
