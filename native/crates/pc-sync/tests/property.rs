//! Property: streaming deltas one by one or coalesced (as the stream layer
//! batches them) gives the same text, and a part's append epoch never moves
//! while it only grows. Seeded xorshift instead of a property-test crate.

mod common;

use common::*;
use pc_sync::{AppendEpoch, Store};
use serde_json::json;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const ATOMS: [&str; 8] = ["a", "é", "日本", "😀", "**", "\n", "`x`", "- "];

/// Tokens start with a numbered marker so no delta is a suffix-overlap of
/// the text before it (overlap merging is covered in `text_delta.rs`).
fn deltas(rng: &mut Rng, count: usize) -> Vec<String> {
    (0..count)
        .map(|i| {
            let mut d = format!("<{i}>");
            for _ in 0..rng.below(6) {
                d.push_str(ATOMS[rng.below(ATOMS.len() as u64) as usize]);
            }
            d
        })
        .collect()
}

fn stream(chunks: &[String], thinking: bool) -> (Store, Vec<AppendEpoch>) {
    let mut s = store();
    apply(&mut s, &[assistant_start(1)]);
    let (name, part) = if thinking {
        ("assistant.thinking.delta", "m1:thinking")
    } else {
        ("assistant.message.delta", "m1:text")
    };
    let mut epochs = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let changes = s.apply_event(&ev(
            name,
            i as u64 + 2,
            json!({"messageId": "m1", "contentIndex": 0, "delta": chunk}),
        ));
        let change = changes.session(SID).expect("change");
        assert!(
            i == 0 || change.text_only,
            "a pure append is a text-only change"
        );
        epochs.push(common::part(&s, part).text().expect("text").epoch());
    }
    (s, epochs)
}

#[test]
fn one_by_one_and_coalesced_deltas_give_the_same_text() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for case in 0..200 {
        let thinking = case % 2 == 1;
        let count = 1 + rng.below(40) as usize;
        let parts = deltas(&mut rng, count);
        let expected: String = parts.concat();
        let mut coalesced = Vec::new();
        let mut i = 0;
        while i < parts.len() {
            let take = 1 + rng.below(5) as usize;
            coalesced.push(parts[i..(i + take).min(parts.len())].concat());
            i += take;
        }
        let part = if thinking { "m1:thinking" } else { "m1:text" };
        let (one, epochs_one) = stream(&parts, thinking);
        let (many, epochs_many) = stream(&coalesced, thinking);
        assert_eq!(
            part_text(&one, part).as_deref(),
            Some(expected.as_str()),
            "case {case}"
        );
        assert_eq!(
            part_text(&many, part).as_deref(),
            Some(expected.as_str()),
            "case {case}"
        );
        for epochs in [&epochs_one, &epochs_many] {
            assert!(
                epochs
                    .windows(2)
                    .all(|w| w[0].epoch == w[1].epoch && w[1].generation > w[0].generation)
            );
        }
        // Message summaries are rebuilt at `message.end`, not per delta.
        assert_eq!(
            one.transcript(SID).unwrap().summary_version(),
            many.transcript(SID).unwrap().summary_version()
        );
    }
}

#[test]
fn a_rewrite_starts_a_new_append_epoch() {
    let (mut s, epochs) = stream(&["Hello".into(), " world".into()], false);
    let before = epochs[1];
    apply(
        &mut s,
        &[ev(
            "assistant.message.end",
            10,
            json!({"messageId": "m1", "text": "Goodbye"}),
        )],
    );
    let after = common::part(&s, "m1:text").text().unwrap().epoch();
    assert_ne!(after.epoch, before.epoch);
}
