//! Diff model for the native diff viewer (ticket N2.8, non-UI half).
//!
//! - [`parse_patch`]: `git diff` / unified patches → [`FileDiff`]s (renames, copies, modes,
//!   binary, `\ No newline at end of file`, CRLF).
//! - [`DiffRows::build`]: a flat row list (unified or split) with stable keys, heights in line
//!   units, O(log n) offset and sticky-header queries, and collapsed-context separators driven by
//!   [`ViewState`].
//! - [`intraline`]: word / char change ranges for paired lines (off by default, as in the web UI).
//! - [`highlight`]: lazy per-side syntax highlighting through pc-markdown, as `Send` jobs.
//! - [`patch`]: the web UI's patch helpers (full-context rebuild, context trimming, per-hunk
//!   patches).
//!
//! Behaviour follows the web UI's `@pierre/diffs` configuration; see README.md.

pub mod highlight;
pub mod intraline;
pub mod model;
pub mod parse;
pub mod patch;
pub mod rows;
pub mod text;

pub use highlight::{HighlightCache, HighlightJob, HighlightResult, language_for_path};
pub use intraline::{IntralineCache, LineDiffType, LineRanges, line_ranges};
pub use model::{ChangeKind, DiffStats, FileDiff, Group, Hunk, Side};
pub use parse::{parse_patch, parse_patch_arc};
pub use patch::{
    extract_hunk_patch, file_diff_from_patch, is_binary_patch, patch_from_texts,
    split_patch_into_hunks, trim_patch_context,
};
pub use rows::{
    BuildOptions, DiffRows, DiffStyle, ExpandButtons, ExpandDirection, ExpandedRegion,
    FileViewState, LineCell, LineKind, Row, RowKey, RowKind, RowMetrics, Separator, SplitLine,
    StickyHeader, UnifiedLine, ViewState,
};
pub use text::Text;
