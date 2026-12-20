//! Arrival motion in a live turn, as React plays it:
//!
//! - `oc-step-in` (180 ms `ease-out`, opacity only): a tool or reasoning row that appears in
//!   an open activity rail while its turn is live (`TurnActivityRail`'s `animatedToolIds`,
//!   `ReasoningPart`'s `arrivedLiveRef`). Rows already there when the rail opened, and all of
//!   history, show at once.
//! - `message-footer-enter` (220 ms `cubic-bezier(0.22, 1, 0.36, 1)`, opacity and a 4 px
//!   rise): the footer under the last reply when its turn stops working
//!   (`previouslyWorkingRef.current && !isTurnWorking`).
//!
//! - The activity chevron (`transition-transform duration-200 ease-out`, `rotate-90` when
//!   open): it turns whenever the rail opens or closes, by hand or on its own.
//!
//! All of them change paint only, never layout, so the list is not spliced for them; the shell asks
//! for frames while one runs.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use pc_timeline::rows::{HeaderStatus, RailItem, RailToggle, Row, RowKind};
use pc_ui::motion::CubicBezier;

const STEP_IN: Duration = Duration::from_millis(180);
const FOOTER_IN: Duration = Duration::from_millis(220);
const CHEVRON: Duration = Duration::from_millis(200);
/// The longest of the three, for pruning and frame requests.
const LONGEST: Duration = FOOTER_IN;
/// `translateY(4px)` at the start of the footer's entrance.
const FOOTER_RISE: f32 = 4.;

#[derive(Default)]
pub struct Arrivals {
    session: Option<String>,
    /// Rail item ids drawn in open rails at the last projection.
    known: HashSet<String>,
    /// Rail rows (keys) that were open at the last projection.
    open_rails: HashSet<String>,
    /// Assistant rows (keys) whose turn was working at the last projection.
    working: HashSet<String>,
    /// Running entrances: rail item id or `footer:<row key>` → start.
    started: HashMap<String, Instant>,
    /// Each header's rail state at the last projection, and when it last changed.
    chevrons: HashMap<String, (bool, Option<Instant>)>,
}

fn footer_key(row_key: &str) -> String {
    format!("footer:{row_key}")
}

/// The rail items that animate in (tools and reasoning).
fn animated_id(item: &RailItem) -> Option<&str> {
    match item {
        RailItem::Tool { id, .. } | RailItem::Reasoning { id, .. } => Some(id),
        _ => None,
    }
}

impl Arrivals {
    /// A new projection of `session`'s rows.
    pub fn observe(&mut self, session: &str, rows: &[Row]) {
        self.observe_at(session, rows, Instant::now());
    }

    fn observe_at(&mut self, session: &str, rows: &[Row], now: Instant) {
        // A session's first projection is history: nothing in it arrives.
        let fresh = self.session.as_deref() != Some(session);
        if fresh {
            self.session = Some(session.to_owned());
            self.started.clear();
            self.chevrons.clear();
        }
        let live_turns: HashSet<&str> = rows
            .iter()
            .filter(|r| {
                matches!(
                    &r.kind,
                    RowKind::Header {
                        status: HeaderStatus::Live(_),
                        ..
                    }
                )
            })
            .filter_map(|r| r.turn_id.as_deref())
            .collect();
        let mut known = HashSet::new();
        let mut open_rails = HashSet::new();
        let mut working = HashSet::new();
        for row in rows {
            match &row.kind {
                RowKind::Rail {
                    open: true, items, ..
                } => {
                    let animate = !fresh
                        && self.open_rails.contains(&row.key)
                        && row
                            .turn_id
                            .as_deref()
                            .is_some_and(|t| live_turns.contains(t));
                    for id in items.iter().filter_map(animated_id) {
                        if animate && !self.known.contains(id) {
                            self.started.insert(id.to_owned(), now);
                        }
                        known.insert(id.to_owned());
                    }
                    open_rails.insert(row.key.clone());
                }
                RowKind::Header { toggle, .. } if *toggle != RailToggle::None => {
                    let open = *toggle == RailToggle::Open;
                    let entry = self.chevrons.entry(row.key.clone()).or_insert((open, None));
                    if entry.0 != open {
                        *entry = (open, Some(now));
                    }
                }
                RowKind::Assistant(a) => {
                    if a.working {
                        working.insert(row.key.clone());
                    } else if !fresh && a.footer.is_some() && self.working.contains(&row.key) {
                        self.started.insert(footer_key(&row.key), now);
                    }
                }
                _ => {}
            }
        }
        self.known = known;
        self.open_rails = open_rails;
        self.working = working;
        self.started
            .retain(|_, at| now.duration_since(*at) < LONGEST);
    }

    /// The header chevron's rotation in degrees: 0 closed, 90 open, easing between.
    pub fn chevron_deg(&self, header_key: &str, open: bool) -> f32 {
        let target = if open { 90. } else { 0. };
        let Some((_, Some(at))) = self.chevrons.get(header_key) else {
            return target;
        };
        let t = at.elapsed().as_secs_f32() / CHEVRON.as_secs_f32();
        if t >= 1. {
            return target;
        }
        let e = CubicBezier::new(0., 0., 0.58, 1.).ease(t);
        if open { 90. * e } else { 90. * (1. - e) }
    }

    fn progress(&self, key: &str, length: Duration) -> Option<f32> {
        let at = self.started.get(key)?;
        let t = at.elapsed().as_secs_f32() / length.as_secs_f32();
        (t < 1.).then_some(t)
    }

    /// A rail item's opacity (`oc-step-in`).
    pub fn step_in(&self, id: &str) -> f32 {
        self.progress(id, STEP_IN)
            .map_or(1., |t| CubicBezier::new(0., 0., 0.58, 1.).ease(t))
    }

    /// The footer's opacity and downward offset (`message-footer-enter`).
    pub fn footer_in(&self, row_key: &str) -> (f32, f32) {
        match self.progress(&footer_key(row_key), FOOTER_IN) {
            Some(t) => {
                let e = CubicBezier::new(0.22, 1., 0.36, 1.).ease(t);
                (e, FOOTER_RISE * (1. - e))
            }
            None => (1., 0.),
        }
    }

    /// An entrance is still running: the shell keeps asking for frames.
    pub fn animating(&self) -> bool {
        self.started.values().any(|at| at.elapsed() < LONGEST)
            || self
                .chevrons
                .values()
                .any(|(_, at)| at.is_some_and(|at| at.elapsed() < CHEVRON))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_timeline::rows::{AssistantRow, Footer, Liveness, RailToggle};

    fn header(turn: &str, live: bool) -> Row {
        Row {
            key: format!("h-{turn}"),
            turn_id: Some(turn.into()),
            kind: RowKind::Header {
                status: if live {
                    HeaderStatus::Live(pc_timeline::rows::LiveStatus {
                        text: None,
                        hidden: false,
                        started_at: None,
                    })
                } else {
                    HeaderStatus::Reconnecting
                },
                toggle: RailToggle::Open,
            },
        }
    }

    fn rail(turn: &str, open: bool, tools: &[&str]) -> Row {
        Row {
            key: format!("r-{turn}"),
            turn_id: Some(turn.into()),
            kind: RowKind::Rail {
                open,
                hidden_tools: 0,
                items: tools
                    .iter()
                    .map(|id| RailItem::Reasoning {
                        id: (*id).into(),
                        part: pc_timeline::PartRef {
                            message_id: "m".into(),
                            slot: pc_timeline::PartSlot::Thinking,
                        },
                        liveness: Liveness::Settled,
                    })
                    .collect(),
            },
        }
    }

    fn assistant(key: &str, working: bool, footer: bool) -> Row {
        Row {
            key: key.into(),
            turn_id: Some("t".into()),
            kind: RowKind::Assistant(AssistantRow {
                message_id: key.into(),
                parts: vec![],
                error: None,
                working,
                liveness: Liveness::Settled,
                footer: footer.then_some(Footer {
                    facts: pc_timeline::FooterFacts {
                        model: None,
                        variant: None,
                    },
                    timestamp: None,
                }),
            }),
        }
    }

    #[test]
    fn history_and_newly_opened_rails_do_not_animate() {
        let mut a = Arrivals::default();
        let now = Instant::now();
        a.observe_at("s", &[header("t", true), rail("t", true, &["a"])], now);
        assert!(a.started.is_empty(), "first projection is history");
        a.observe_at("s", &[header("u", true), rail("u", true, &["x"])], now);
        assert!(
            a.started.is_empty(),
            "a rail that just opened shows its rows at once"
        );
    }

    #[test]
    fn rows_arriving_in_an_open_live_rail_step_in() {
        let mut a = Arrivals::default();
        let now = Instant::now();
        a.observe_at("s", &[header("t", true), rail("t", true, &["a"])], now);
        a.observe_at("s", &[header("t", true), rail("t", true, &["a", "b"])], now);
        assert!(a.started.contains_key("b"));
        assert!(!a.started.contains_key("a"));
        assert!(a.step_in("b") < 0.5);
        assert_eq!(a.step_in("a"), 1.);
    }

    #[test]
    fn settled_turns_do_not_step_in() {
        let mut a = Arrivals::default();
        let now = Instant::now();
        a.observe_at("s", &[header("t", false), rail("t", true, &["a"])], now);
        a.observe_at(
            "s",
            &[header("t", false), rail("t", true, &["a", "b"])],
            now,
        );
        assert!(a.started.is_empty());
    }

    #[test]
    fn the_footer_enters_when_the_turn_stops_working() {
        let mut a = Arrivals::default();
        let now = Instant::now();
        a.observe_at("s", &[assistant("m", true, false)], now);
        a.observe_at("s", &[assistant("m", false, true)], now);
        let (opacity, dy) = a.footer_in("m");
        assert!(opacity < 0.5 && dy > 2.);
        // A footer already there in history shows at once.
        let mut b = Arrivals::default();
        b.observe_at("s", &[assistant("m", false, true)], now);
        assert_eq!(b.footer_in("m"), (1., 0.));
    }

    #[test]
    fn the_chevron_turns_when_the_rail_opens() {
        let mut a = Arrivals::default();
        let now = Instant::now();
        let header = |toggle| Row {
            key: "h".into(),
            turn_id: Some("t".into()),
            kind: RowKind::Header {
                status: HeaderStatus::Reconnecting,
                toggle,
            },
        };
        a.observe_at("s", &[header(RailToggle::Closed)], now);
        assert_eq!(a.chevron_deg("h", false), 0.);
        a.observe_at("s", &[header(RailToggle::Open)], now);
        let deg = a.chevron_deg("h", true);
        assert!(deg < 45., "starts from closed: {deg}");
        assert!(a.animating());
    }

    #[test]
    fn a_new_session_drops_running_entrances() {
        let mut a = Arrivals::default();
        let now = Instant::now();
        a.observe_at("s", &[assistant("m", true, false)], now);
        a.observe_at("s", &[assistant("m", false, true)], now);
        a.observe_at("other", &[assistant("m", false, true)], now);
        assert!(!a.animating());
    }
}
