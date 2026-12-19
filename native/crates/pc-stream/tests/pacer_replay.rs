//! Replay recorded server traffic (native/tools/fixtures/recorded) through the pacer.
//!
//! Event-driven like the app: the pacer steps when a delta arrives and when its own wake timer
//! fires, both quantized up to the next 60 Hz frame.

use std::num::NonZeroU64;
use std::path::PathBuf;

use pc_stream::pacer::{Drip, Event, Origin, drip_step};

struct Delta {
    t: f64,
    delta: String,
}

struct Recording {
    deltas: Vec<Delta>,
    end_t: f64,
    final_text: String,
}

fn load(name: &str) -> Recording {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/recorded")
        .join(format!("{name}.events.jsonl"));
    let mut deltas = Vec::new();
    let mut end = None;
    for line in std::fs::read_to_string(&path).unwrap().lines() {
        let frame: serde_json::Value = serde_json::from_str(line).unwrap();
        let t = frame["t"].as_f64().unwrap() / 1000.0;
        let ev: serde_json::Value = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
        match ev["name"].as_str().unwrap() {
            "assistant.message.delta" => deltas.push(Delta {
                t,
                delta: ev["payload"]["delta"].as_str().unwrap().to_string(),
            }),
            "assistant.message.end" if ev["payload"]["text"].is_string() => {
                end = Some((t, ev["payload"]["text"].as_str().unwrap().to_string()));
            }
            _ => {}
        }
    }
    let (end_t, final_text) = end.expect("message end");
    Recording {
        deltas,
        end_t,
        final_text,
    }
}

const FRAME: f64 = 1.0 / 60.0;

fn frame_ceil(t: f64) -> f64 {
    (t / FRAME).ceil() * FRAME
}

struct Run {
    /// (time, shown, len) after each step.
    samples: Vec<(f64, usize, usize)>,
    steps: usize,
}

fn run(rec: &Recording, fade: f64) -> Run {
    let epoch = NonZeroU64::new(1).unwrap();
    let step_dt = drip_step(Some(60.0));
    let mut text = String::new();
    let mut drip: Option<Drip> = None;
    let mut wake: Option<f64> = None;
    let mut next = 0usize;
    let mut samples = Vec::new();
    let mut steps = 0;
    let mut ended = false;
    let mut now: f64;
    loop {
        let arrival = rec.deltas.get(next).map(|d| frame_ceil(d.t));
        let end = (next == rec.deltas.len() && !ended).then(|| frame_ceil(rec.end_t));
        now = match [arrival, wake, end].into_iter().flatten().reduce(f64::min) {
            Some(t) => t,
            None => break,
        };
        while next < rec.deltas.len() && frame_ceil(rec.deltas[next].t) <= now {
            text.push_str(&rec.deltas[next].delta);
            next += 1;
        }
        let live = next < rec.deltas.len() || now < frame_ceil(rec.end_t);
        ended |= !live;
        let d = drip.get_or_insert_with(|| {
            Drip::new(
                &text,
                true,
                Origin::Append { epoch, prefix: 0 },
                false,
                false,
                now,
            )
        });
        let fx = d.advance(
            Event {
                text: &text,
                live,
                superseded: false,
                instant: false,
                coalesce: false,
                now,
                step_dt,
            },
            fade,
            false,
        );
        steps += 1;
        samples.push((now, d.shown(), text.len()));
        wake = fx.next_wake.map(|dt| frame_ceil(now + dt.max(1e-6)));
        if !live && fx.next_wake.is_none() && !d.draining() {
            break;
        }
        assert!(steps < 1_000_000, "runaway");
    }
    assert_eq!(
        text, rec.final_text,
        "delta concatenation must equal message.end text"
    );
    Run { samples, steps }
}

fn check_invariants(rec: &Recording, r: &Run) {
    let mut prev = 0;
    for &(_, shown, len) in &r.samples {
        assert!(shown <= len, "causal: shown {shown} > len {len}");
        assert!(shown >= prev, "monotonic: {shown} < {prev}");
        assert!(rec.final_text.is_char_boundary(shown));
        prev = shown;
    }
    let &(t_last, shown, len) = r.samples.last().unwrap();
    assert_eq!(shown, len, "fully revealed at the end");
    assert!(
        t_last <= rec.end_t + 0.5,
        "finished {:.3}s after message end",
        t_last - rec.end_t
    );
}

/// What a reader sees over `[from, to)`: the share of 60 Hz frames whose visible text changed,
/// and the 95th-percentile pause between visible changes (seconds).
fn cadence(points: &[(f64, usize)], from: f64, to: f64) -> (f64, f64) {
    let mut changes = Vec::new();
    let mut prev = None;
    for &(t, v) in points {
        if prev.is_some_and(|p| v > p) && t >= from && t < to {
            changes.push(t);
        }
        prev = Some(v);
    }
    changes.dedup_by(|a, b| ((*a - *b) / FRAME).round() == 0.0);
    let frames = (to - from) / FRAME;
    let mut gaps: Vec<f64> = changes.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    let p95 = gaps[(gaps.len() as f64 * 0.95) as usize];
    (changes.len() as f64 / frames, p95)
}

#[test]
fn markdown_reply_reveals_causally_and_finishes() {
    let rec = load("markdown");
    let r = run(&rec, 0.18);
    check_invariants(&rec, &r);
}

#[test]
fn long_reply_is_smoother_than_raw_arrivals() {
    let rec = load("long");
    let r = run(&rec, 0.18);
    check_invariants(&rec, &r);

    let mut raw = Vec::new();
    let mut acc = 0;
    for d in &rec.deltas {
        acc += d.delta.len();
        raw.push((frame_ceil(d.t), acc));
    }
    let paced: Vec<(f64, usize)> = r.samples.iter().map(|&(t, s, _)| (t, s)).collect();
    let (from, to) = (rec.end_t * 0.2, rec.end_t * 0.8);
    let (share_raw, p95_raw) = cadence(&raw, from, to);
    let (share_paced, p95_paced) = cadence(&paced, from, to);
    let frames = (rec.end_t / FRAME) as usize;
    if std::env::var_os("PACER_DUMP").is_some() {
        let t0 = rec.end_t * 0.5;
        for &(t, s) in paced.iter().filter(|p| p.0 >= t0 && p.0 < t0 + 0.4) {
            eprintln!("paced {:.4} {s}", t - t0);
        }
        for &(t, s) in raw.iter().filter(|p| p.0 >= t0 && p.0 < t0 + 0.4) {
            eprintln!("raw {:.4} {s}", t - t0);
        }
    }
    eprintln!(
        "long: frames updated raw {:.0}% paced {:.0}%; p95 pause raw {:.0} ms paced {:.0} ms; {} steps for {frames} frames",
        share_raw * 100.0,
        share_paced * 100.0,
        p95_raw * 1000.0,
        p95_paced * 1000.0,
        r.steps
    );
    assert!(
        share_paced > share_raw * 1.8,
        "paced text should update on far more frames than raw batches"
    );
    assert!(
        p95_paced < p95_raw,
        "paced text should never pause longer than the raw stream"
    );
    // Word-boundary wakes: never more pacer steps than display frames.
    assert!(r.steps <= frames + rec.deltas.len());
}
