//! User shell command rows (`!cmd`): the `toView` half of
//! `BashExecutionRow.tsx`. The same row draws a live execution and the
//! recorded `pichamber.bash` entry that replaces it.

use pc_protocol::BashPhase;
use pc_protocol::model::{BashExecution, BashRecordedDetails};

/// Label after the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BashStatus {
    Running,
    Failed,
    Cancelled,
    ExitCode(i32),
}

impl BashStatus {
    pub fn text(&self) -> String {
        match self {
            Self::Running => "Running".to_owned(),
            Self::Failed => "Failed".to_owned(),
            Self::Cancelled => "Cancelled".to_owned(),
            Self::ExitCode(code) => format!("Exit code {code}"),
        }
    }

    /// Error tone (`--status-error`) or muted.
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Failed | Self::ExitCode(_))
    }
}

/// Note under the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BashNote {
    /// `execution.error` of a failed run (error tone).
    Failed(String),
    /// A settled live run waits for the turn to end.
    PendingRecord,
}

impl BashNote {
    pub fn text(&self) -> &str {
        match self {
            Self::Failed(error) => error,
            Self::PendingRecord => "Added to the conversation when the current response ends.",
        }
    }
}

/// Where the row's output lives (resolve with [`crate::bash_output`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BashSource {
    /// `ExtensionState::bash` execution id.
    Live(String),
    /// Recorded extension message id.
    Recorded(String),
}

pub const BASH_LABEL: &str = "Shell";
pub const BASH_TRUNCATED: &str = "Output truncated";
pub const BASH_EXCLUDED: &str = "Not sent to the model";
pub const BASH_TRUNCATED_NOTE: &str = "Earlier output was discarded. Only the last 50 KB is kept.";

/// `BashRowView`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashRow {
    pub source: BashSource,
    pub command: String,
    pub has_output: bool,
    pub running: bool,
    pub status: Option<BashStatus>,
    pub exclude_from_context: bool,
    pub truncated: bool,
    pub full_output_path: Option<String>,
    pub note: Option<BashNote>,
}

impl BashRow {
    pub fn recorded(message_id: &str, d: &BashRecordedDetails) -> Self {
        Self {
            source: BashSource::Recorded(message_id.to_owned()),
            command: d.command.clone(),
            has_output: !d.output.is_empty(),
            running: false,
            status: if d.cancelled == Some(true) {
                Some(BashStatus::Cancelled)
            } else {
                d.exit_code.filter(|&c| c != 0).map(BashStatus::ExitCode)
            },
            exclude_from_context: d.exclude_from_context == Some(true),
            truncated: d.truncated == Some(true),
            full_output_path: d.full_output_path.clone(),
            note: None,
        }
    }

    pub fn live(e: &BashExecution) -> Self {
        let status = match e.phase {
            BashPhase::Running => Some(BashStatus::Running),
            BashPhase::Failed => Some(BashStatus::Failed),
            BashPhase::Cancelled => Some(BashStatus::Cancelled),
            _ => e.exit_code.filter(|&c| c != 0).map(BashStatus::ExitCode),
        };
        let settled = matches!(e.phase, BashPhase::Completed | BashPhase::Cancelled);
        let note = match e.phase {
            BashPhase::Failed => e.error.clone().map(BashNote::Failed),
            _ if settled => Some(BashNote::PendingRecord),
            _ => None,
        };
        Self {
            source: BashSource::Live(e.id.clone()),
            command: e.command.clone(),
            has_output: e.output.as_deref().is_some_and(|o| !o.is_empty()),
            running: e.phase == BashPhase::Running,
            status,
            exclude_from_context: e.exclude_from_context == Some(true),
            truncated: e.truncated == Some(true),
            full_output_path: e.full_output_path.clone(),
            note,
        }
    }

    /// The quiet marks after the status, with their `· ` separators.
    pub fn marks(&self) -> Vec<String> {
        let mut marks = Vec::new();
        if self.truncated {
            let sep = if self.status.is_some() { "· " } else { "" };
            marks.push(format!("{sep}{BASH_TRUNCATED}"));
        }
        if self.exclude_from_context {
            let sep = if self.status.is_some() || self.truncated {
                "· "
            } else {
                ""
            };
            marks.push(format!("{sep}{BASH_EXCLUDED}"));
        }
        marks
    }
}
