//! Extension UI data layer (N2.3, data half), with no UI framework dependency:
//!
//! - [`blocks`], [`surface`], [`card`]: the declarative block model and its
//!   parsers (`extension-blocks.ts`, `extension-ui.ts`): plain data a view
//!   draws, with React's validation, defaults, limits and unknown-block
//!   handling.
//! - [`tones`], [`icons`], [`command`]: tone to theme token, icon allow-list,
//!   extension command names and arguments.
//! - [`actions`]: block action buttons and the click flow of a command
//!   button (confirm, argument prompt, run once).
//! - [`api`]: blocking `/api/pi/extensions/respond` and `/command` calls on
//!   [`pc_client::HttpClient`] ([`ExtensionApi`]).
//! - [`dialog`]: the blocking-dialog dock state machine ([`DialogDock`]).
//! - [`panels`], [`rail`]: live panels ([`PanelStore`]), selection, what a
//!   panel tab shows, and the context rail's panel list.
//! - [`feeds`], [`open_request`]: status and widget ordering, notice rows
//!   and open-URL requests.
//!
//! See `README.md` for the endpoint table and React parity notes.

pub mod actions;
pub mod ansi;
pub mod api;
pub mod blocks;
pub mod card;
pub mod command;
pub mod dialog;
pub mod feeds;
mod icon_names;
pub mod icons;
mod js;
pub mod open_request;
pub mod panels;
pub mod rail;
pub mod surface;
pub mod tones;

pub use actions::{
    Action, ActionKind, ActionVariant, ButtonEvent, CommandAction, CommandButton, CommandRun,
    CommandStep, OpenButtonView, OpenTarget, PromptForArgs, open_button_view, parse_actions,
};
pub use api::{CommandInput, ExtensionApi, RespondOutcome, validate_dialog_response};
pub use blocks::{
    Badge, Block, Item, ItemIcon, ItemState, ItemStatus, ItemsLayout, MAX_EXTENSION_BLOCKS, Row,
    Step, StepKind, StepState, find_item, item_label, parse_block_values, parse_blocks,
    progress_percent,
};
pub use card::{
    CardContent, CardDescriptor, ChatItemInput, ParsedExtensionItem, parse_extension_chat_item,
};
pub use command::{normalize_command_args, parse_command_name};
pub use dialog::{
    DialogAnswer, DialogBody, DialogDock, DialogPrompt, DialogSubmit, DialogTarget, FinishOutcome,
    FormState, FormSubmit, KeyFocus, KeyOutcome, RESPONSE_ERROR_TEXT, ResponseTicket,
    answer_directory, dialog_name, first_plain_line, pick_target, split_dialog_title,
};
pub use icons::{is_known_icon, resolve_panel_icon};
pub use js::strip_ansi;
pub use panels::{PanelSelection, PanelStore, SurfaceView, plan_open_panel, resolve_surface};
pub use rail::{RailPanels, build_rail_panels, extension_rail_id, parse_rail_panel_id};
pub use surface::{
    ExtensionPanel, ExtensionToolView, parse_panel, parse_panel_value, parse_tool_view,
};
pub use tones::Tone;
