//! Favourite and recent models (`useModelLists`, `toggleFavoriteModel`, `addRecentModel`):
//! both live in the UI settings (`favoriteModels`, `recentModels`). The picker lists
//! Favorites, then Recent (the last 5 picks that aren't favourites), then each provider; a
//! model can show in more than one section, so a row is its section plus its model.

use std::collections::HashSet;

use pc_protocol::model::{ModelRef, Provider};
use serde_json::{Value, json};

use crate::selection;

/// `recentModels.slice(0, 5)`.
const RECENT_LIMIT: usize = 5;

/// Where a picker row sits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Section {
    Favorites,
    Recent,
    Provider(String),
}

impl Section {
    /// `isSectionCollapsed` key.
    pub fn key(&self) -> String {
        match self {
            Section::Favorites => "favorites".into(),
            Section::Recent => "recent".into(),
            Section::Provider(id) => format!("provider:{id}"),
        }
    }
}

/// One picker row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub section: Section,
    pub model: ModelRef,
}

/// `[{ providerID, modelID }]` from the settings.
pub fn parse(value: Option<&Value>) -> Vec<ModelRef> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|v| {
            Some(ModelRef {
                provider_id: v.get("providerID")?.as_str()?.to_string(),
                model_id: v.get("modelID")?.as_str()?.to_string(),
            })
        })
        .collect()
}

/// The settings form of a list.
pub fn to_json(list: &[ModelRef]) -> Value {
    Value::Array(
        list.iter()
            .map(|m| json!({ "providerID": m.provider_id, "modelID": m.model_id }))
            .collect(),
    )
}

/// `toggleFavoriteModel`: off if there, else first (newest first).
pub fn toggle(favorites: &[ModelRef], model: &ModelRef) -> Vec<ModelRef> {
    if favorites.contains(model) {
        favorites.iter().filter(|f| *f != model).cloned().collect()
    } else {
        std::iter::once(model.clone())
            .chain(favorites.iter().cloned())
            .collect()
    }
}

/// `addRecentModel`: to the front, once, at most 5.
pub fn add_recent(recent: &[ModelRef], model: &ModelRef) -> Vec<ModelRef> {
    std::iter::once(model.clone())
        .chain(recent.iter().filter(|r| *r != model).cloned())
        .take(RECENT_LIMIT)
        .collect()
}

/// The picker's rows in order, as filtered and collapsed on screen. Favourites and recents
/// the catalog doesn't list are left out; recents that are favourites too show once, under
/// Favorites. A search opens every section.
pub fn rows(
    providers: &[Provider],
    favorites: &[ModelRef],
    recent: &[ModelRef],
    collapsed: &HashSet<String>,
    query: &str,
) -> Vec<(Section, Vec<ModelRef>)> {
    let searching = !query.trim().is_empty();
    let listed = |m: &ModelRef| {
        selection::find(providers, m).filter(|(p, model)| {
            p.authenticated
                && selection::matches(query, model.label.as_deref().unwrap_or(&model.id), &p.label)
        })
    };
    let mut out = Vec::new();
    let favs: Vec<ModelRef> = favorites
        .iter()
        .filter(|m| listed(m).is_some())
        .cloned()
        .collect();
    if !favs.is_empty() {
        out.push((Section::Favorites, favs));
    }
    let recents: Vec<ModelRef> = recent
        .iter()
        .filter(|m| !favorites.contains(m) && listed(m).is_some())
        .cloned()
        .collect();
    if !recents.is_empty() {
        out.push((Section::Recent, recents));
    }
    for p in selection::configured(providers) {
        let models: Vec<ModelRef> = p
            .models
            .iter()
            .filter(|m| selection::matches(query, m.label.as_deref().unwrap_or(&m.id), &p.label))
            .map(|m| ModelRef {
                provider_id: p.id.clone(),
                model_id: m.id.clone(),
            })
            .collect();
        if !models.is_empty() {
            out.push((Section::Provider(p.id.clone()), models));
        }
    }
    for (section, models) in &mut out {
        if !searching && collapsed.contains(&section.key()) {
            models.clear();
        }
    }
    out
}

/// The rows a keyboard walks, in order.
pub fn flat(sections: &[(Section, Vec<ModelRef>)]) -> Vec<Row> {
    sections
        .iter()
        .flat_map(|(section, models)| {
            models.iter().map(move |m| Row {
                section: section.clone(),
                model: m.clone(),
            })
        })
        .collect()
}

/// Ctrl+] / Ctrl+[: the favourite after (or before) the current model, wrapping. Like
/// React it walks the stored list as is; from a model that isn't a favourite (`findIndex`
/// is -1) forward lands on the first and backward on the second to last.
pub fn cycle_favorite(
    favorites: &[ModelRef],
    current: Option<&ModelRef>,
    forward: bool,
) -> Option<ModelRef> {
    let len = favorites.len() as isize;
    if len == 0 {
        return None;
    }
    let at = current
        .and_then(|c| favorites.iter().position(|m| m == c))
        .map_or(-1, |i| i as isize);
    let next = (at + if forward { 1 } else { -1 } + len).rem_euclid(len);
    Some(favorites[next as usize].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, id: &str) -> ModelRef {
        ModelRef {
            provider_id: p.into(),
            model_id: id.into(),
        }
    }

    fn providers() -> Vec<Provider> {
        let provider = |id: &str, models: &[&str]| {
            serde_json::from_value::<Provider>(json!({
                "id": id, "label": id.to_uppercase(), "authenticated": true,
                "models": models.iter().map(|m| json!({ "id": m, "providerId": id })).collect::<Vec<_>>(),
            }))
            .expect("provider")
        };
        vec![provider("a", &["x", "y"]), provider("b", &["z"])]
    }

    #[test]
    fn settings_round_trip() {
        let list = vec![m("a", "x"), m("b", "z")];
        assert_eq!(parse(Some(&to_json(&list))), list);
        assert!(parse(Some(&json!([{ "providerID": 1 }]))).is_empty());
    }

    #[test]
    fn favourites_toggle_newest_first_and_recents_keep_five() {
        let f = toggle(&[m("a", "x")], &m("b", "z"));
        assert_eq!(f, vec![m("b", "z"), m("a", "x")]);
        assert_eq!(toggle(&f, &m("b", "z")), vec![m("a", "x")]);
        let mut r = Vec::new();
        for i in 0..7 {
            r = add_recent(&r, &m("a", &i.to_string()));
        }
        assert_eq!(r.len(), 5);
        assert_eq!(r[0], m("a", "6"));
        assert_eq!(
            add_recent(&r, &m("a", "4"))[..2],
            [m("a", "4"), m("a", "6")]
        );
    }

    #[test]
    fn sections_skip_unlisted_and_favourite_recents() {
        let p = providers();
        let favs = vec![m("a", "y"), m("gone", "q")];
        let recent = vec![m("a", "y"), m("b", "z")];
        let s = rows(&p, &favs, &recent, &HashSet::new(), "");
        let names: Vec<_> = s.iter().map(|(k, v)| (k.key(), v.len())).collect();
        assert_eq!(
            names,
            [
                ("favorites".into(), 1),
                ("recent".into(), 1),
                ("provider:a".into(), 2),
                ("provider:b".into(), 1)
            ]
        );
        let collapsed = HashSet::from(["favorites".to_string()]);
        assert!(rows(&p, &favs, &recent, &collapsed, "")[0].1.is_empty());
        assert_eq!(rows(&p, &favs, &recent, &collapsed, "y")[0].1.len(), 1);
        assert_eq!(flat(&s).len(), 5);
    }

    #[test]
    fn favourites_cycle_both_ways() {
        let favs = vec![m("a", "x"), m("a", "y"), m("b", "z")];
        let cur = m("a", "y");
        assert_eq!(cycle_favorite(&favs, Some(&cur), true), Some(m("b", "z")));
        assert_eq!(cycle_favorite(&favs, Some(&cur), false), Some(m("a", "x")));
        assert_eq!(
            cycle_favorite(&favs, Some(&favs[2]), true),
            Some(m("a", "x"))
        );
        assert_eq!(cycle_favorite(&favs, None, true), Some(m("a", "x")));
        assert_eq!(cycle_favorite(&favs, None, false), Some(m("a", "y")));
        assert_eq!(
            cycle_favorite(&[m("a", "x")], None, false),
            Some(m("a", "x"))
        );
        assert_eq!(cycle_favorite(&[], None, true), None);
    }
}
