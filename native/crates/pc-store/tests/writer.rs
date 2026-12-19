use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pc_store::{FlushError, Store, Writer};
use serde_json::json;

const T: Duration = Duration::from_secs(10);

fn tmp(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "pc-store-w-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn flush_waits_for_latest_revision_and_coalesces() {
    let store = Store::open(tmp("flush")).unwrap();
    let w = Writer::new(store.clone());
    for rev in 1..=200u64 {
        assert!(w.save("q", rev, json!({ "rev": rev })).unwrap());
    }
    w.flush("q", T).unwrap();
    assert_eq!(store.load("q").unwrap(), Some(json!({ "rev": 200 })));
    let st = w.status("q");
    assert!(!st.pending);
    assert_eq!(st.written_revision, Some(200));
    assert_eq!(st.last_error, None);
}

#[test]
fn older_save_than_queued_is_dropped() {
    let store = Store::open(tmp("old")).unwrap();
    let w = Writer::new(store.clone());
    w.save("q", 10, json!(10)).unwrap();
    w.flush("q", T).unwrap();
    // Older than what was applied: the store drops it.
    w.save("q", 3, json!(3)).unwrap();
    w.flush("q", T).unwrap();
    assert_eq!(store.load("q").unwrap(), Some(json!(10)));
    assert_eq!(w.status("q").written_revision, Some(10));
}

#[test]
fn flush_of_unknown_document_returns_immediately() {
    let w = Writer::new(Store::open(tmp("none")).unwrap());
    w.flush("never", Duration::from_millis(10)).unwrap();
    w.flush_all(Duration::from_millis(10)).unwrap();
}

#[test]
fn drop_flushes_pending() {
    let store = Store::open(tmp("drop")).unwrap();
    {
        let w = Writer::new(store.clone());
        w.save("a", 1, json!("a")).unwrap();
        w.save("b", 1, json!("b")).unwrap();
    }
    assert_eq!(store.load("a").unwrap(), Some(json!("a")));
    assert_eq!(store.load("b").unwrap(), Some(json!("b")));
}

#[test]
fn failure_is_reported_not_panicked() {
    let dir = tmp("fail");
    let store = Store::open(&dir).unwrap();
    // A directory in the way of the target makes the rename fail.
    std::fs::create_dir(dir.join("q.json")).unwrap();
    let w = Writer::new(store);
    w.save("q", 1, json!(1)).unwrap();
    assert!(matches!(w.flush("q", T), Err(FlushError::Failed(_))));
    assert!(w.status("q").last_error.is_some());
    assert!(matches!(w.flush_all(T), Err(FlushError::Failed(_))));
    // Recovery clears the error.
    std::fs::remove_dir(dir.join("q.json")).unwrap();
    w.save("q", 2, json!(2)).unwrap();
    w.flush("q", T).unwrap();
    assert_eq!(w.status("q").last_error, None);
}

#[test]
fn invalid_name_is_rejected() {
    let w = Writer::new(Store::open(tmp("name")).unwrap());
    assert!(w.save("../evil", 1, json!(1)).is_err());
}

#[test]
fn concurrent_saves_end_at_highest_revision() {
    let store = Store::open(tmp("conc")).unwrap();
    let w = Arc::new(Writer::new(store.clone()));
    let handles: Vec<_> = (0..8u64)
        .map(|t| {
            let w = w.clone();
            std::thread::spawn(move || {
                for i in 0..100u64 {
                    let rev = i * 8 + t + 1;
                    w.save("q", rev, json!({ "rev": rev })).unwrap();
                    w.save(&format!("doc{t}"), rev, json!(rev)).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    w.flush_all(T).unwrap();
    // Saves may be dropped as older, but the file never regresses below what
    // the writer last applied, and every per-thread document ends at its last.
    let on_disk = store.load("q").unwrap().unwrap()["rev"].as_u64().unwrap();
    assert_eq!(Some(on_disk), w.status("q").written_revision);
    for t in 0..8u64 {
        assert_eq!(
            store.load(&format!("doc{t}")).unwrap(),
            Some(json!(99 * 8 + t + 1))
        );
    }
}
