//! Extension UI payloads: composer controls, rail panels, dialogs, widgets
//! and `ctx.ui.custom()` surfaces.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::enums::{
    DialogMethod, FormFieldType, PanelAttention, SurfaceBlockedKind, SurfaceMode, WidgetPlacement,
};

/// `extensionStatuses[]` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionStatus {
    pub key: String,
    pub text: String,
}

/// `extensionWidgets[]` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionWidget {
    pub key: String,
    pub lines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<WidgetPlacement>,
}

/// `extensionWorking`, also the `extension.working` payload.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionWorking {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

// ----------------------------------------------------------- controls

/// `PiComposerControl`: common fields plus a `kind`-tagged body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerControl {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Sprite icon name; unknown names draw no icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(flatten)]
    pub kind: ComposerControlKind,
}

/// The `kind` discriminated part of `PiComposerControl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ComposerControlKind {
    Toggle {
        value: bool,
        command: String,
    },
    Cycle {
        options: Vec<ComposerControlOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    Action {
        command: String,
    },
    Menu {
        items: Vec<ComposerControlMenuEntry>,
    },
    /// A control kind this build does not know; draw nothing.
    #[serde(other)]
    Unknown,
}

/// `PiComposerControlOption`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerControlOption {
    pub value: String,
    pub label: String,
    pub command: String,
}

/// A menu item that runs its command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerControlMenuItem {
    pub id: String,
    pub label: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

/// A separator between menu groups (`{ separator: true }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerControlMenuSeparator {
    pub separator: bool,
}

/// `PiComposerControlMenuEntry`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ComposerControlMenuEntry {
    Item(ComposerControlMenuItem),
    Separator(ComposerControlMenuSeparator),
}

// ------------------------------------------------------------- panels

/// `PiExtensionPanelPayload.body`. `blocks` are parsed by the block
/// renderer (`lib/pi/extension-blocks.ts`), so they stay loose here.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// `PiExtensionPanelPayload`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelPayload {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<PanelAttention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<PanelBody>,
}

// ------------------------------------------------------------ dialogs

/// `PiExtensionFormField`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormField {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: FormFieldType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// `PiExtensionChoice`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `PiExtensionDialogPayload`, also the `extension.dialog` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogPayload {
    pub request_id: String,
    pub method: DialogMethod,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<FormField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<Choice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_note: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Auto-cancel after this many milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<f64>,
}

/// `PiExtensionDialogResponseInput`, the `POST /api/pi/extensions/respond`
/// body. Omit every answer field to cancel.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogResponseInput {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<BTreeMap<String, String>>,
}

// ----------------------------------------------------------- surfaces

/// A grapheme or line index used as a JSON object key (`"3"`).
///
/// Accepts string and integer keys, so it decodes both directly and through
/// serde's buffered paths (`flatten`), where `u32` keys would fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexKey(pub u32);

impl Serialize for IndexKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for IndexKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = IndexKey;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an index as an integer or numeric string")
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<IndexKey, E> {
                u32::try_from(value).map(IndexKey).map_err(E::custom)
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<IndexKey, E> {
                value.parse().map(IndexKey).map_err(E::custom)
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// `PiExtensionSurfaceLineCells`: grapheme index -> cell width.
pub type LineCells = BTreeMap<IndexKey, u32>;

/// `PiExtensionSurfaceBlocked`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceBlocked {
    pub kind: SurfaceBlockedKind,
    pub message: String,
}

/// `PiExtensionSurfaceMeta`, also the `extension.custom` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceMeta {
    pub surface_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub title: String,
    pub mode: SurfaceMode,
    pub capturing: bool,
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed: Option<bool>,
    pub focused: bool,
    pub z: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<SurfaceBlocked>,
}

/// `PiExtensionSurfaceLayout`: overlay box in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceLayout {
    pub row: u32,
    pub col: u32,
    pub width: u32,
    pub height: u32,
}

/// Cursor position in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceCursor {
    pub row: u32,
    pub col: u32,
}

/// One changed line of a patch frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceLineChange {
    pub index: u32,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<LineCells>,
}

/// `PiExtensionSurfaceFrame`, the `extension.custom.frame` payload.
///
/// A full frame carries `lines` (and maybe `cells`); a patch carries `base`
/// and `changes`. Kept as one struct with optional halves so a decode never
/// depends on untagged-enum guessing; use [`SurfaceFrame::is_full`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceFrame {
    pub surface_id: String,
    pub version: u64,
    /// Line count after this frame.
    pub length: u32,
    pub cursor: Option<SurfaceCursor>,
    /// Overlay placement; `None` (wire `null`) for inline surfaces.
    pub layout: Option<SurfaceLayout>,
    pub visible: bool,
    pub columns: u32,
    pub screen_columns: u32,
    pub rows: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    /// Line index -> wide cells, only for lines that have any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<BTreeMap<IndexKey, LineCells>>,
    /// The version a patch applies to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<SurfaceLineChange>>,
}

impl SurfaceFrame {
    /// True for a full frame (`lines` present).
    pub fn is_full(&self) -> bool {
        self.lines.is_some()
    }
}

/// `PiExtensionSurfaceSnapshot`: metadata plus the current full frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceSnapshot {
    #[serde(flatten)]
    pub meta: SurfaceMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<SurfaceFrame>,
}

/// `PiExtensionSurfaceViewport`: terminal size a client reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceViewport {
    pub columns: u32,
    pub screen_columns: u32,
    pub rows: u32,
}
