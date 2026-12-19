//! The `/` command catalog: identity, merge, filter and order.
//!
//! Ports `lib/pi/commandCatalog.ts` (`buildSystemCatalogCommands`,
//! `toCatalogCommands`), `components/chat/commandAutocompleteItems.ts`
//! (`mergeCommandAutocompleteItems`, `commandMatchesCategory`,
//! `commandMatchesSearch`, `filterAndSortCommands`) and the list assembly in
//! `CommandAutocomplete.tsx`.
//!
//! The catalog owns the executable form: insert [`CommandItem::invocation`]
//! (`review`, `skill:code-review`, `hello:2`), never rebuild it from flags.

use std::cmp::Ordering;

use pc_protocol::CommandSource;
use pc_protocol::rest::Command;

/// `CatalogCommandSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogSource {
    System,
    Prompt,
    Skill,
    Extension,
}

/// `CatalogCommand`: one catalog row before merging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogCommand {
    pub id: String,
    /// Bare resource name (`code-review` for a skill).
    pub name: String,
    /// Executable invocation without the leading `/`.
    pub invocation: String,
    pub source: CatalogSource,
    pub description: Option<String>,
    pub scope: Option<String>,
}

/// `CommandInfo`: a merged, displayable row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandItem {
    pub id: String,
    pub name: String,
    pub invocation: String,
    pub source: CatalogSource,
    pub description: Option<String>,
    /// Names, descriptions and invocations of shadowed duplicates; searchable.
    pub search_aliases: Vec<String>,
    pub is_built_in: bool,
    pub is_skill: bool,
    pub scope: Option<String>,
}

impl CommandItem {
    /// `getCommandContext`: the muted source badge.
    pub fn label(&self) -> &'static str {
        if self.source == CatalogSource::Skill || self.is_skill {
            "Skill"
        } else if self.source == CatalogSource::Extension {
            "Extension"
        } else if self.source == CatalogSource::Prompt {
            "Prompt"
        } else {
            "System"
        }
    }
}

/// `CommandAutocompleteCategory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommandCategory {
    #[default]
    All,
    System,
    Skills,
    Extensions,
    Prompts,
}

/// `SYSTEM_COMMANDS` / `buildSystemCatalogCommands`: intercepted by the
/// composer before Pi (see `submit/slashCommands.ts`).
pub fn system_commands() -> Vec<CatalogCommand> {
    [
        ("undo", "Undo the last message"),
        ("redo", "Redo previously undone messages"),
        ("timeline", "Open the conversation timeline"),
        (
            "compact",
            "Compress session history using AI to reduce context size",
        ),
    ]
    .into_iter()
    .map(|(name, description)| CatalogCommand {
        id: format!("system:{name}"),
        name: name.to_owned(),
        invocation: name.to_owned(),
        source: CatalogSource::System,
        description: Some(description.to_owned()),
        scope: None,
    })
    .collect()
}

/// `toCatalogCommands`: `/api/pi/commands` rows to catalog identity. The
/// server already sends executable names (`skill:name` for skills).
pub fn catalog_from_server(commands: &[Command]) -> Vec<CatalogCommand> {
    commands.iter().map(catalog_entry).collect()
}

fn catalog_entry(command: &Command) -> CatalogCommand {
    let scope = command.scope.as_deref().unwrap_or("runtime");
    let (kind, source, name, invocation) = match &command.source {
        CommandSource::Skill => {
            let invocation = if command.name.starts_with("skill:") {
                command.name.clone()
            } else {
                format!("skill:{}", command.name)
            };
            let bare = invocation["skill:".len()..].to_owned();
            ("skill", CatalogSource::Skill, bare, invocation)
        }
        CommandSource::Extension => (
            "extension",
            CatalogSource::Extension,
            command.name.clone(),
            command.name.clone(),
        ),
        _ => (
            "prompt",
            CatalogSource::Prompt,
            command.name.clone(),
            command.name.clone(),
        ),
    };
    CatalogCommand {
        id: format!("{kind}:{scope}:{invocation}"),
        name,
        invocation,
        source,
        description: command.description.clone().filter(|d| !d.is_empty()),
        scope: command.scope.clone().filter(|s| !s.is_empty()),
    }
}

fn item_from(command: &CatalogCommand) -> CommandItem {
    CommandItem {
        id: command.id.clone(),
        name: command.name.clone(),
        invocation: command.invocation.clone(),
        source: command.source,
        description: command.description.clone(),
        search_aliases: Vec::new(),
        is_built_in: command.source == CatalogSource::System,
        is_skill: command.source == CatalogSource::Skill,
        scope: command.scope.clone(),
    }
}

/// The list `CommandAutocomplete.tsx` builds before filtering: system
/// commands (only `compact` without a session), then `native` (the fetched
/// rows from [`catalog_from_server`]) merged by precedence: system, extension,
/// skill, prompt.
pub fn build_command_list(native: &[CatalogCommand], has_session: bool) -> Vec<CommandItem> {
    let system: Vec<CommandItem> = system_commands()
        .iter()
        .filter(|c| c.invocation == "compact" || has_session)
        .map(item_from)
        .collect();
    let of = |source| -> Vec<CommandItem> {
        native
            .iter()
            .filter(|c| c.source == source)
            .map(item_from)
            .collect()
    };
    merge_command_items(
        system,
        of(CatalogSource::Extension),
        of(CatalogSource::Skill),
        of(CatalogSource::Prompt),
    )
}

/// `addSearchAliases`: fold a loser's names into the winner's aliases so
/// searching either still finds the row.
fn add_search_aliases(mut winner: CommandItem, duplicate: &CommandItem) -> CommandItem {
    let mut aliases = winner.search_aliases.clone();
    if !(winner.invocation == duplicate.invocation && winner.name == duplicate.name) {
        aliases.push(duplicate.name.clone());
    }
    if duplicate.invocation != duplicate.name && duplicate.invocation != winner.invocation {
        aliases.push(duplicate.invocation.clone());
    }
    if let Some(description) = &duplicate.description {
        aliases.push(description.clone());
    }
    aliases.extend(duplicate.search_aliases.iter().cloned());
    let mut unique: Vec<String> = Vec::with_capacity(aliases.len());
    for alias in aliases {
        if winner.description.as_deref() != Some(alias.as_str()) && !unique.contains(&alias) {
            unique.push(alias);
        }
    }
    winner.search_aliases = unique;
    winner
}

/// `mergeCommandAutocompleteItems`: identity is the executable invocation;
/// the higher precedence wins (system 4, extension 3, skill 2, prompt 1).
pub fn merge_command_items(
    built_ins: Vec<CommandItem>,
    commands: Vec<CommandItem>,
    skills: Vec<CommandItem>,
    prompts: Vec<CommandItem>,
) -> Vec<CommandItem> {
    let mut merged: Vec<(CommandItem, u8)> = Vec::new();
    let mut add = |items: Vec<CommandItem>, precedence: &dyn Fn(&CommandItem) -> u8| {
        for item in items {
            let p = precedence(&item);
            match merged
                .iter()
                .position(|(m, _)| m.invocation == item.invocation)
            {
                None => merged.push((item, p)),
                Some(index) => {
                    let (existing, existing_p) = merged[index].clone();
                    let winner = if p > existing_p {
                        add_search_aliases(item, &existing)
                    } else {
                        add_search_aliases(existing, &item)
                    };
                    merged[index] = (winner, existing_p.max(p));
                }
            }
        }
    };
    add(built_ins, &|_| 4);
    add(commands, &|item| {
        if item.is_built_in {
            4
        } else if item.source == CatalogSource::Extension {
            3
        } else if item.is_skill {
            1
        } else {
            0
        }
    });
    add(skills, &|_| 2);
    add(prompts, &|_| 1);
    merged.into_iter().map(|(item, _)| item).collect()
}

/// `commandMatchesCategory`.
pub fn matches_category(command: &CommandItem, category: CommandCategory) -> bool {
    match category {
        CommandCategory::All => true,
        CommandCategory::System => command.is_built_in || command.source == CatalogSource::System,
        CommandCategory::Skills => command.is_skill || command.source == CatalogSource::Skill,
        CommandCategory::Extensions => command.source == CatalogSource::Extension,
        CommandCategory::Prompts => command.source == CatalogSource::Prompt,
    }
}

/// `matchesFuzzyQuery` (`lib/search/fuzzySearch.ts`). React tries a
/// case-insensitive substring first, then Fuse.js with `threshold: 0.4`,
/// `ignoreLocation`. Fuse's bitap accepts a match when
/// `errors / pattern_length <= 0.4`, where errors is the edit distance of the
/// pattern to its best-matching substring. This computes that distance
/// directly (Sellers' algorithm), so it agrees with Fuse for patterns up to 32
/// characters; Fuse chunks longer ones, which this does not.
pub fn fuzzy_match(target: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if target.is_empty() {
        return false;
    }
    let target: Vec<char> = target.to_lowercase().chars().collect();
    let pattern: Vec<char> = query.to_lowercase().chars().collect();
    if target
        .windows(pattern.len().max(1))
        .any(|w| w == pattern.as_slice())
    {
        return true;
    }
    let allowed = (pattern.len() as f64 * FUZZY_THRESHOLD).floor() as usize;
    best_substring_distance(&target, &pattern) <= allowed
}

const FUZZY_THRESHOLD: f64 = 0.4;

/// Minimum edit distance between `pattern` and any substring of `text`.
fn best_substring_distance(text: &[char], pattern: &[char]) -> usize {
    let m = pattern.len();
    let mut column: Vec<usize> = (0..=m).collect();
    let mut best = m;
    for &ch in text {
        let mut diagonal = column[0];
        column[0] = 0;
        for i in 1..=m {
            let up = column[i];
            let cost = usize::from(pattern[i - 1] != ch);
            column[i] = (diagonal + cost).min(up + 1).min(column[i - 1] + 1);
            diagonal = up;
        }
        best = best.min(column[m]);
    }
    best
}

/// `commandMatchesSearch`.
pub fn matches_search(command: &CommandItem, query: &str) -> bool {
    fuzzy_match(&command.name, query)
        || fuzzy_match(&command.invocation, query)
        || command
            .description
            .as_deref()
            .is_some_and(|d| !d.is_empty() && fuzzy_match(d, query))
        || command.search_aliases.iter().any(|a| fuzzy_match(a, query))
}

/// `filterAndSortCommands`: filter by category and the trimmed query, then
/// order prefix matches of the invocation first and the rest alphabetically
/// by invocation. The query is the text after the `/` (`Trigger::query`).
pub fn filter_and_sort_commands(
    commands: &[CommandItem],
    query: &str,
    category: CommandCategory,
) -> Vec<CommandItem> {
    let query = query.trim();
    let query_lower = query.to_lowercase();
    let mut sorted: Vec<CommandItem> = commands
        .iter()
        .filter(|c| matches_category(c, category) && (query.is_empty() || matches_search(c, query)))
        .cloned()
        .collect();
    // `Vec::sort_by` is stable, like `Array.prototype.sort`.
    sorted.sort_by(|a, b| {
        let a_inv = a.invocation.to_lowercase();
        let b_inv = b.invocation.to_lowercase();
        let a_prefix = !query_lower.is_empty() && a_inv.starts_with(&query_lower);
        let b_prefix = !query_lower.is_empty() && b_inv.starts_with(&query_lower);
        match (a_prefix, b_prefix) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => locale_compare(&a_inv, &b_inv),
        }
    });
    sorted
}

/// Stand-in for `String.prototype.localeCompare` on invocation names: ICU
/// orders punctuation, then digits, then letters, case-insensitively. Names
/// here are already lowercased; non-ASCII letters sort after ASCII ones.
fn locale_compare(a: &str, b: &str) -> Ordering {
    a.chars()
        .map(collation_key)
        .cmp(b.chars().map(collation_key))
}

fn collation_key(c: char) -> (u8, u32) {
    const PUNCTUATION: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    if let Some(index) = PUNCTUATION.find(c) {
        (0, index as u32)
    } else if c.is_ascii_digit() {
        (1, c as u32)
    } else {
        (2, c as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, source: CommandSource, description: Option<&str>) -> Command {
        Command {
            name: name.into(),
            description: description.map(Into::into),
            source,
            scope: None,
        }
    }

    fn names(items: &[CommandItem]) -> Vec<&str> {
        items.iter().map(|i| i.invocation.as_str()).collect()
    }

    #[test]
    fn server_rows_become_catalog_rows() {
        let rows = catalog_from_server(&[
            server("review", CommandSource::Prompt, Some("Review")),
            server("code-review", CommandSource::Skill, None),
            server("skill:plan", CommandSource::Skill, None),
            server("hello:2", CommandSource::Extension, Some("")),
        ]);
        assert_eq!(rows[0].id, "prompt:runtime:review");
        assert_eq!(rows[1].invocation, "skill:code-review");
        assert_eq!(rows[1].name, "code-review");
        assert_eq!(rows[2].invocation, "skill:plan");
        assert_eq!(rows[2].name, "plan");
        assert_eq!(rows[3].source, CatalogSource::Extension);
        assert_eq!(rows[3].description, None);
    }

    #[test]
    fn system_commands_need_a_session_except_compact() {
        let without = build_command_list(&[], false);
        assert_eq!(names(&without), ["compact"]);
        let with = build_command_list(&[], true);
        assert_eq!(names(&with), ["undo", "redo", "timeline", "compact"]);
        assert!(with.iter().all(|c| c.is_built_in && c.label() == "System"));
    }

    #[test]
    fn extension_beats_prompt_with_the_same_invocation() {
        let native = catalog_from_server(&[
            server("review", CommandSource::Prompt, Some("Prompt text")),
            server("review", CommandSource::Extension, Some("Ext text")),
        ]);
        let list = build_command_list(&native, true);
        let review: Vec<_> = list.iter().filter(|c| c.invocation == "review").collect();
        assert_eq!(review.len(), 1);
        assert_eq!(review[0].source, CatalogSource::Extension);
        // The loser's description stays searchable; the identical name does not.
        assert_eq!(review[0].search_aliases, ["Prompt text"]);
    }

    #[test]
    fn skill_and_prompt_with_the_same_bare_name_do_not_collide() {
        let native = catalog_from_server(&[
            server("review", CommandSource::Prompt, None),
            server("review", CommandSource::Skill, None),
        ]);
        let list = build_command_list(&native, true);
        assert!(names(&list).contains(&"review"));
        assert!(names(&list).contains(&"skill:review"));
    }

    #[test]
    fn system_wins_over_a_native_command_of_the_same_name() {
        let native = catalog_from_server(&[server("undo", CommandSource::Extension, Some("mine"))]);
        let list = build_command_list(&native, true);
        let undo: Vec<_> = list.iter().filter(|c| c.invocation == "undo").collect();
        assert_eq!(undo.len(), 1);
        assert!(undo[0].is_built_in);
        assert!(undo[0].search_aliases.contains(&"mine".to_owned()));
    }

    #[test]
    fn fuzzy_basics() {
        assert!(fuzzy_match("anything", ""));
        assert!(!fuzzy_match("", "a"));
        assert!(fuzzy_match("Code-Review", "REVIEW"));
        // One substitution in five characters is within 0.4.
        assert!(fuzzy_match("review", "reveiw"));
        assert!(fuzzy_match("review", "rview"));
        assert!(!fuzzy_match("review", "zzzz"));
        // Two errors in four characters is over the threshold (0.5 > 0.4).
        assert!(!fuzzy_match("abcd", "axxd"));
    }

    #[test]
    fn filter_orders_prefix_matches_first_then_alphabetical() {
        let native = catalog_from_server(&[
            server("zebra-review", CommandSource::Prompt, None),
            server("review", CommandSource::Prompt, None),
            server("code-review", CommandSource::Skill, None),
            server("alpha", CommandSource::Prompt, Some("does a review too")),
            server("unrelated", CommandSource::Prompt, None),
        ]);
        let list = build_command_list(&native, false);
        let got = filter_and_sort_commands(&list, "review", CommandCategory::All);
        assert_eq!(
            names(&got),
            ["review", "alpha", "skill:code-review", "zebra-review"]
        );
    }

    #[test]
    fn empty_query_lists_everything_alphabetically() {
        let native = catalog_from_server(&[
            server("b", CommandSource::Prompt, None),
            server("a", CommandSource::Prompt, None),
        ]);
        let list = build_command_list(&native, false);
        let got = filter_and_sort_commands(&list, "  ", CommandCategory::All);
        assert_eq!(names(&got), ["a", "b", "compact"]);
    }

    #[test]
    fn categories_filter_by_source() {
        let native = catalog_from_server(&[
            server("p", CommandSource::Prompt, None),
            server("s", CommandSource::Skill, None),
            server("e", CommandSource::Extension, None),
        ]);
        let list = build_command_list(&native, true);
        let only = |c| names(&filter_and_sort_commands(&list, "", c)).join(",");
        assert_eq!(only(CommandCategory::Prompts), "p");
        assert_eq!(only(CommandCategory::Skills), "skill:s");
        assert_eq!(only(CommandCategory::Extensions), "e");
        assert_eq!(only(CommandCategory::System), "compact,redo,timeline,undo");
    }

    #[test]
    fn invocation_sort_puts_punctuation_before_digits_before_letters() {
        assert_eq!(locale_compare("a-b", "a1"), Ordering::Less);
        assert_eq!(locale_compare("a1", "ab"), Ordering::Less);
        assert_eq!(locale_compare("skill:a", "skill:b"), Ordering::Less);
        assert_eq!(locale_compare("a", "a"), Ordering::Equal);
    }
}
