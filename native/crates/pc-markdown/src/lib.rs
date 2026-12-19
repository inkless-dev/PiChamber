//! Markdown for the transcript: the streaming block split (`stream`), a render tree (`ast`) and
//! code highlighting (`highlight`). Pure Rust, no GPUI; the app renders the tree.

pub mod ast;
pub mod highlight;
pub mod stream;

pub use ast::{Align, Block, Inline, InlineStyle, ListItem, parse};
pub use stream::{IncrementalStream, Mode, StreamBlock, is_preformatted_live, settled};
