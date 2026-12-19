//! Placement of a running turn's live notices: `placeTurnNotices.ts`.

use std::collections::HashMap;

use pc_sync::Ms;

/// Something a notice can sit before: a rail row or a response message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoticeAnchor<'a> {
    pub id: &'a str,
    pub created_at: Option<Ms>,
}

/// `NoticeSplit`, by notice position.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NoticeSplit {
    /// Anchor id → notice indexes to render before it.
    pub before: HashMap<String, Vec<usize>>,
    /// Notices newer than every anchor.
    pub trailing: Vec<usize>,
}

/// `splitNoticesByAnchors`: a notice goes before the first anchor created at
/// or after it. Anchors without a created time take none. `notices` holds
/// the created times in arrival order.
pub fn split_notices(notices: &[Option<Ms>], anchors: &[NoticeAnchor<'_>]) -> NoticeSplit {
    let mut split = NoticeSplit::default();
    let mut index = 0;
    for anchor in anchors {
        if index >= notices.len() {
            break;
        }
        let Some(at) = anchor.created_at else {
            continue;
        };
        while index < notices.len() && notices[index].unwrap_or(f64::INFINITY) <= at {
            split
                .before
                .entry(anchor.id.to_owned())
                .or_default()
                .push(index);
            index += 1;
        }
    }
    split.trailing = (index..notices.len()).collect();
    split
}

/// Which notices render in the open rail and which among the response
/// (`partitionTurnNotices`), by notice index.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NoticePartition {
    pub rail: Vec<usize>,
    pub response: Vec<usize>,
}

/// `partitionTurnNotices`. `activity_created` holds the created time of the
/// message that owns each rail row; `final_answer_at` the created time of
/// the final answer's message, when the final answer started.
pub fn partition_notices(
    notices: &[Option<Ms>],
    activity_created: impl IntoIterator<Item = Option<Ms>>,
    rail_open: bool,
    final_answer_at: Option<Ms>,
) -> NoticePartition {
    let all = || (0..notices.len()).collect::<Vec<_>>();
    let mut activity = activity_created.into_iter().peekable();
    if notices.is_empty() {
        return NoticePartition::default();
    }
    if !rail_open || activity.peek().is_none() {
        return NoticePartition {
            rail: Vec::new(),
            response: all(),
        };
    }
    let last_activity = activity
        .flatten()
        .fold(None, |acc: Option<Ms>, c| Some(acc.map_or(c, |a| a.max(c))));
    let mut out = NoticePartition::default();
    for (index, created) in notices.iter().enumerate() {
        let before_last_round = matches!((created, last_activity), (Some(c), Some(l)) if c <= &l);
        let before_final = match final_answer_at {
            None => true,
            Some(f) => created.is_some_and(|c| c <= f),
        };
        if before_last_round || before_final {
            out.rail.push(index);
        } else {
            out.response.push(index);
        }
    }
    out
}
