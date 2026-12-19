//! Tool row numbers: diff stats, write line counts and durations
//! (`ToolPart.tsx`, `StaticToolRow.tsx`).

use pc_sync::Ms;
use serde_json::Value;

use crate::tools::{obj, str_field};

/// Added/removed line counts from a unified diff (`parseDiffStats`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffStats {
    pub added: u32,
    pub removed: u32,
}

pub fn parse_diff_stats(metadata: Option<&Value>) -> Option<DiffStats> {
    let m = obj(metadata)?;
    let text = ["patch", "diff"].iter().find_map(|k| {
        m.get(*k)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    })?;
    let (mut added, mut removed) = (0, 0);
    for line in text.split('\n') {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        }
        if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    (added > 0 || removed > 0).then_some(DiffStats { added, removed })
}

/// `parseWriteLineCount`.
pub fn write_line_count(input: Option<&Value>) -> Option<u32> {
    let content = str_field(obj(input), "content").filter(|c| !c.is_empty())?;
    Some(1 + content.bytes().filter(|&b| b == b'\n').count() as u32)
}

/// JavaScript `x.toFixed(1)` for non-negative finite `x`: Rust rounds exact
/// ties to even, JavaScript picks the larger neighbour (0.25 → "0.3").
pub fn to_fixed_1(x: f64) -> String {
    let scaled = x * 10.0;
    if (x * 4.0).fract() == 0.0 && scaled.fract() == 0.5 {
        return format!("{:.1}", (scaled.floor() + 1.0) / 10.0);
    }
    format!("{x:.1}")
}

/// `formatDuration` (ToolPart) / `formatActivityDuration` (StaticToolRow).
pub fn format_tool_duration(start: Ms, end: Option<Ms>, now: Ms) -> String {
    let seconds = (end.unwrap_or(now) - start).max(0.0) / 1000.0;
    let shown = if seconds < 0.05 && end.is_some() {
        0.1
    } else {
        seconds
    };
    format!("{}s", to_fixed_1(shown))
}
