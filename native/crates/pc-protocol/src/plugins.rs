//! PiChamber plugins (`PiPluginView` and friends in `lib/pi/protocol.ts`) and the extension
//! control call. Only the fields the native client reads are typed; the rest stay loose.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `PiPluginStateValue`: `boolean | string`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PluginStateValue {
    Bool(bool),
    Text(String),
}

/// `PiPluginStateField` (the parts the composer needs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStateField {
    /// `boolean` or `enum`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// `PiPluginComposerToggle`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginComposerToggle {
    pub id: String,
    /// The boolean state key the toggle flips.
    pub state: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginContributes {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub composer_toggles: Vec<PluginComposerToggle>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// `PiPluginView`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Resolved for the requested directory: project over global over default.
    #[serde(default)]
    pub state: BTreeMap<String, PluginStateValue>,
    #[serde(default)]
    pub state_schema: BTreeMap<String, PluginStateField>,
    #[serde(default)]
    pub contributes: PluginContributes,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// `GET /api/pi/plugins[?directory=]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginListResponse {
    pub plugins: Vec<PluginView>,
}

/// `{ [pluginId]: { [key]: value } }`: a session's own values.
pub type PluginOverrides = BTreeMap<String, BTreeMap<String, PluginStateValue>>;

/// `GET /api/pi/plugins/sessions/:sessionId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSessionStateResponse {
    pub session_id: String,
    #[serde(default)]
    pub overrides: PluginOverrides,
}

/// `PUT /api/pi/plugins/:id/sessions/:sessionId` body; `value: null` clears the session's own
/// value (it then follows the plugin's settings).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSessionStateInput {
    pub key: String,
    pub value: Option<PluginStateValue>,
}

/// The PUT's answer: the plugin's overrides for the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSessionStateUpdate {
    pub id: String,
    pub session_id: String,
    #[serde(default)]
    pub overrides: BTreeMap<String, PluginStateValue>,
}

/// `POST /api/pi/extensions/control` body (`runExtensionControl`). `value`: a toggle's
/// boolean, a cycle's option or a menu item's id; none for an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionControlInput {
    pub session_id: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

/// Its answer: whether a command ran (`false`: the value was already set, or the control is
/// gone, so no event follows).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExtensionControlResult {
    #[serde(default)]
    pub ran: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_view_reads_the_server_shape() {
        let v: PluginListResponse = serde_json::from_str(
            r#"{"plugins":[{"id":"subagents","name":"Sub-agents","description":"d","version":"1",
            "bundled":true,"enabled":true,"state":{"on":true},
            "stateSchema":{"on":{"type":"boolean","scope":"global","default":true,"label":"L"}},
            "contributes":{"composerToggles":[{"id":"subagents","state":"on","label":"Sub-agents",
            "icon":"robot-2"}],"settings":["on"]}}]}"#,
        )
        .unwrap();
        let p = &v.plugins[0];
        assert_eq!(p.state["on"], PluginStateValue::Bool(true));
        assert_eq!(p.state_schema["on"].kind, "boolean");
        assert_eq!(p.contributes.composer_toggles[0].state, "on");
    }

    #[test]
    fn clearing_sends_null() {
        let body = serde_json::to_string(&PluginSessionStateInput {
            key: "on".into(),
            value: None,
        })
        .unwrap();
        assert_eq!(body, r#"{"key":"on","value":null}"#);
    }
}
