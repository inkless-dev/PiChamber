//! Markdown for the transcript: the streaming block split (`stream`), a render tree (`ast`), its
//! incremental re-parse for streaming text (`incremental`) and code highlighting (`highlight`).
//! Pure Rust, no GPUI; the app renders the tree.

pub mod ast;
pub mod highlight;
pub mod incremental;
pub mod stream;

pub use ast::{Align, Block, Inline, InlineStyle, ListItem, parse};
pub use incremental::IncrementalParse;
pub use stream::{IncrementalStream, Mode, StreamBlock, is_preformatted_live, settled};
