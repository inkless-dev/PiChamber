//! Plugin switches flipped in a new-session draft (`usePluginSessionStore`'s `draft`,
//! `setDraft`, `applyDraft` and `applyDraftSwitches`): kept here until the session exists,
//! then written to it before its first prompt.

use pc_protocol::plugins::{PluginOverrides, PluginStateValue, PluginView};

use crate::composer_toggles::{ToggleItem, list_toggles};

/// The open draft's switches (only one draft keeps any).
#[derive(Debug, Default)]
pub struct DraftSwitches {
    draft: Option<(String, PluginOverrides)>,
}

/// One switch to write to the created session.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchWrite {
    pub plugin: String,
    pub key: String,
    pub value: PluginStateValue,
    /// `switchLabel`: the composer label, for the failure toast.
    pub label: String,
}

impl DraftSwitches {
    fn overrides(&self, draft_id: &str) -> Option<&PluginOverrides> {
        self.draft
            .as_ref()
            .filter(|(id, _)| id == draft_id)
            .map(|(_, o)| o)
    }

    /// The draft's toggles as the composer shows them (a draft's take clicks at once).
    pub fn toggles(&self, draft_id: &str, plugins: &[PluginView]) -> Vec<ToggleItem> {
        let empty = PluginOverrides::new();
        list_toggles(plugins, self.overrides(draft_id).unwrap_or(&empty))
    }

    /// `setDraft`: flip `item` for the draft. A value equal to the default is cleared; another
    /// draft's switches are dropped.
    pub fn flip(&mut self, draft_id: &str, item: &ToggleItem) {
        let mut overrides = self.overrides(draft_id).cloned().unwrap_or_default();
        let next = !item.on;
        let own = overrides.entry(item.plugin_id.clone()).or_default();
        if next == item.default_on {
            own.remove(&item.toggle.state);
        } else {
            own.insert(item.toggle.state.clone(), PluginStateValue::Bool(next));
        }
        if own.is_empty() {
            overrides.remove(&item.plugin_id);
        }
        self.draft = Some((draft_id.to_string(), overrides));
    }

    /// `applyDraft`'s writes: the draft's switches, which it forgets. `label` names each for
    /// the failure toast.
    pub fn take(
        &mut self,
        draft_id: &str,
        label: impl Fn(&str, &str) -> String,
    ) -> Vec<SwitchWrite> {
        if self.overrides(draft_id).is_none() {
            return Vec::new();
        }
        let (_, overrides) = self.draft.take().unwrap_or_default();
        overrides
            .into_iter()
            .flat_map(|(plugin, values)| {
                values
                    .into_iter()
                    .map(move |(key, value)| (plugin.clone(), key, value))
            })
            .map(|(plugin, key, value)| SwitchWrite {
                label: label(&plugin, &key),
                plugin,
                key,
                value,
            })
            .collect()
    }

    /// Only the open draft's switches are kept.
    pub fn forget_unless(&mut self, open: Option<&str>) {
        if self
            .draft
            .as_ref()
            .is_some_and(|(id, _)| Some(id.as_str()) != open)
        {
            self.draft = None;
        }
    }
}

/// `switchLabel`: the toggle's label from any folder's plugin list, else the plugin's name,
/// else its id.
pub fn switch_label<'a>(
    lists: impl IntoIterator<Item = &'a Vec<PluginView>>,
    plugin: &str,
    key: &str,
) -> String {
    for list in lists {
        if let Some(p) = list.iter().find(|p| p.id == plugin) {
            return p
                .contributes
                .composer_toggles
                .iter()
                .find(|t| t.state == key)
                .map_or_else(|| p.name.clone(), |t| t.label.clone());
        }
    }
    plugin.to_string()
}

/// `applyDraftSwitches`' toast for the switches that did not save.
pub fn failure_toast(labels: &[String]) -> Option<(String, &'static str)> {
    let mut unique: Vec<&str> = Vec::new();
    for l in labels {
        if !unique.contains(&l.as_str()) {
            unique.push(l);
        }
    }
    (!unique.is_empty()).then(|| {
        (
            format!("Could not save {} for this session", unique.join(" and ")),
            "It uses the default instead.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_protocol::plugins::PluginComposerToggle;

    fn item(on: bool, default_on: bool) -> ToggleItem {
        ToggleItem {
            plugin_id: "subagents".into(),
            toggle: PluginComposerToggle {
                id: "t".into(),
                label: "Sub-agents".into(),
                state: "enabled".into(),
                icon: None,
                description: None,
            },
            on,
            default_on,
        }
    }

    #[test]
    fn a_flip_back_to_the_default_clears_it() {
        let mut s = DraftSwitches::default();
        s.flip("d1", &item(true, true));
        let writes = s.take("d1", |_, _| "Sub-agents".into());
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].value, PluginStateValue::Bool(false));
        s.flip("d1", &item(true, true));
        s.flip("d1", &item(false, true));
        assert!(s.take("d1", |_, _| String::new()).is_empty());
    }

    #[test]
    fn only_the_open_draft_keeps_switches() {
        let mut s = DraftSwitches::default();
        s.flip("d1", &item(true, true));
        s.flip("d2", &item(false, false));
        assert!(s.take("d1", |_, _| String::new()).is_empty());
        s.forget_unless(Some("d3"));
        assert!(s.take("d2", |_, _| String::new()).is_empty());
    }

    #[test]
    fn the_toast_names_each_switch_once() {
        assert_eq!(failure_toast(&[]), None);
        assert_eq!(
            failure_toast(&["A".into(), "B".into(), "A".into()])
                .unwrap()
                .0,
            "Could not save A and B for this session"
        );
    }
}
