//! Live tests against a running PiChamber server. Ignored by default:
//!
//! ```sh
//! PC_TEST_BASE=http://127.0.0.1:3902 cargo test -p pc-client --test live -- --ignored
//! ```
//!
//! The stream test creates a session in `PC_TEST_CWD` (default
//! `/root/pcdemo/folders/native-fixtures`) with the `fixtures/fixture-model`
//! model, prompts `markdown hi`, and deletes the session afterwards.
//! `live_local_spawn` also needs `PC_TEST_CLI` (path to
//! `packages/web/bin/cli.js`) and `node` on PATH; it uses a throwaway HOME
//! and data directory under `/tmp/opencode`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pc_client::{
    CursorSource, DeviceInfo, EventStream, HttpClient, Inbox, Item, LinkStatus, LocalServer,
    LocalServerConfig, ResumePoint, ServerId, StreamConfig,
};
use pc_protocol::rest::{
    MessagesQuery, PromptInput, SendReceiptInput, SendReceiptResult, SessionCreateInput,
};
use pc_protocol::{Event, EventEnvelope, ModelRef, SendKind, ThinkingLevel};

const S: ServerId = ServerId(1);

fn base() -> Option<String> {
    let base = std::env::var("PC_TEST_BASE").ok().filter(|b| !b.is_empty());
    if base.is_none() {
        eprintln!("PC_TEST_BASE not set; skipping");
    }
    base
}

fn unique(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{prefix}-{nanos:x}-{}", std::process::id())
}

/// Retry a read a few times on 503: right after a session is deleted the
/// dev server can briefly answer unrelated reads with
/// `SESSION_JSONL_UNREADABLE`. Logged so the quirk stays visible.
fn read<T>(what: &str, mut call: impl FnMut() -> Result<T, pc_client::ClientError>) -> T {
    for attempt in 0..5 {
        match call() {
            Err(error) if error.status() == Some(503) && attempt < 4 => {
                eprintln!("{what}: transient {error}; retrying");
                std::thread::sleep(Duration::from_millis(500));
            }
            other => return other.unwrap(),
        }
    }
    unreachable!()
}

/// Drains like a UI frame loop; items drained past a stop are kept for the
/// next call.
struct Pump<'a> {
    inbox: &'a Inbox,
    backlog: std::collections::VecDeque<Item>,
}

impl<'a> Pump<'a> {
    fn new(inbox: &'a Inbox) -> Self {
        Self {
            inbox,
            backlog: Default::default(),
        }
    }

    /// Items up to and including the first one `stop` accepts.
    fn until(&mut self, timeout: Duration, mut stop: impl FnMut(&Item) -> bool) -> Vec<Item> {
        let deadline = Instant::now() + timeout;
        let mut seen = Vec::new();
        loop {
            while let Some(item) = self.backlog.pop_front() {
                let done = stop(&item);
                seen.push(item);
                if done {
                    return seen;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out after {} items",
                seen.len()
            );
            let drained = self.inbox.drain(16, Duration::from_micros(800));
            if drained.items.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.backlog.extend(drained.items);
        }
    }
}

#[test]
#[ignore = "needs PC_TEST_BASE"]
fn live_attach_and_rest() {
    let Some(base) = base() else { return };
    let http = HttpClient::new(base, None);
    let probe = http.probe().unwrap();
    assert_eq!(probe.health.status, "ok");
    assert!(probe.ready(), "dev server should need no password");
    let runtime = http.runtime().unwrap();
    assert!(runtime.has_capability(pc_protocol::STREAM_EPOCH_CAPABILITY));
    assert!(runtime.stream_epoch.is_some());
    read("projects", || http.list_projects());
    let sessions = read("sessions", || http.list_sessions(None));
    eprintln!("{} sessions listed", sessions.sessions.len());
    let providers = read("providers", || http.providers());
    assert!(!providers.providers.is_empty());
    read("commands", || {
        http.commands(Some("/root/pcdemo/folders/native-fixtures"))
    });
    read("ui-settings", || http.ui_settings());
    // Unknown session: typed 404/400 error, not a decode failure.
    let missing = http.session("does-not-exist", None).unwrap_err();
    assert!(missing.status().is_some(), "{missing:?}");
    // A password login on a server without a password is refused or
    // ignored, but never panics; URL token minting needs an identity.
    let device = DeviceInfo {
        device_name: "pc-client live test".into(),
        ..DeviceInfo::default()
    };
    let login = http.login_password(&pc_client::Secret::new("not-the-password"), &device);
    eprintln!(
        "password login without a configured password: {}",
        login.as_ref().map(|_| "token").unwrap_or("refused")
    );
    let url_token = http.mint_url_token();
    eprintln!(
        "url token: {}",
        if url_token.is_ok() {
            "minted"
        } else {
            "refused"
        }
    );
}

#[derive(Default)]
struct Cursor(Mutex<ResumePoint>);

impl CursorSource for Cursor {
    fn resume_point(&self) -> ResumePoint {
        self.0.lock().unwrap().clone()
    }
}

#[test]
#[ignore = "needs PC_TEST_BASE"]
fn live_stream_prompt_and_resume() {
    let Some(base) = base() else { return };
    let cwd = std::env::var("PC_TEST_CWD")
        .unwrap_or_else(|_| "/root/pcdemo/folders/native-fixtures".into());
    let http = HttpClient::new(base, None);
    let inbox: Arc<Inbox> = Arc::new(Inbox::new());
    let cursor = Arc::new(Cursor::default());
    let stream = EventStream::start(
        http.clone(),
        Arc::clone(&inbox),
        cursor.clone(),
        StreamConfig {
            server: Some(S),
            ..StreamConfig::default()
        },
    );
    let mut pump = Pump::new(&inbox);
    pump.until(Duration::from_secs(10), |item| {
        matches!(
            item,
            Item::Opened {
                reconnect: false,
                ..
            }
        )
    });

    let detail = http
        .create_session(&SessionCreateInput {
            cwd: cwd.clone(),
            model: Some(ModelRef {
                provider_id: "fixtures".into(),
                model_id: "fixture-model".into(),
            }),
            ..SessionCreateInput::default()
        })
        .unwrap();
    let session_id = detail.session.id.clone();
    let epoch = detail
        .stream_epoch
        .clone()
        .or_else(|| http.runtime().unwrap().stream_epoch)
        .expect("stream epoch");
    let operation_id = unique("op");
    let input = PromptInput {
        session_id: session_id.clone(),
        text: "markdown hi".into(),
        stream_epoch: epoch.clone(),
        operation_id: Some(operation_id.clone()),
        ..PromptInput::default()
    };
    let started = Instant::now();
    let accepted = http.send_prompt(&input, Some(&cwd)).unwrap();
    assert!(accepted.accepted);

    let mut deltas = 0;
    let mut text = String::new();
    let mut last_sequence = 0;
    let mut end_text = None;
    let items = pump.until(Duration::from_secs(60), |item| {
        let Item::Event { event, .. } = item else {
            return false;
        };
        if event.session_id != session_id {
            return false;
        }
        last_sequence = last_sequence.max(event.sequence);
        match &event.event {
            Event::AssistantMessageDelta(p) => {
                deltas += 1;
                text.push_str(&p.delta);
                false
            }
            Event::AssistantMessageEnd(end) => {
                end_text = end.text.clone();
                true
            }
            _ => false,
        }
    });
    eprintln!(
        "stream: {} items, {deltas} delta items, {} bytes, first reply in {:?}",
        items.len(),
        text.len(),
        started.elapsed()
    );
    assert!(deltas > 0);
    assert_eq!(
        text.trim_end(),
        end_text.unwrap_or_default().trim_end(),
        "concatenated deltas match message.end"
    );

    // The receipt proves the send.
    let receipt = http
        .send_receipt(
            &session_id,
            &SendReceiptInput {
                kind: SendKind::Prompt,
                operation_id: operation_id.clone(),
                stream_epoch: Some(epoch.clone()),
            },
            Some(&cwd),
        )
        .unwrap();
    assert!(
        matches!(receipt, SendReceiptResult::Accepted { .. }),
        "{receipt:?}"
    );
    // Replaying the same operation is deduplicated, never a second turn.
    let again = http.send_prompt(&input, Some(&cwd));
    eprintln!("same operationId again: {again:?}");

    // Wait for the turn to settle before paging.
    pump.until(Duration::from_secs(30), |item| {
        matches!(item, Item::Event { event: EventEnvelope { event: Event::SessionLifecycle(l), session_id: s, .. }, .. }
            if s == &session_id && l.state == pc_protocol::LifecycleState::Idle)
    });
    let detail = http.session(&session_id, Some(&cwd)).unwrap();
    assert!(detail.messages.len() >= 2);
    let page = http
        .session_messages(
            &session_id,
            &MessagesQuery {
                directory: Some(cwd.clone()),
                limit: Some(1),
                ..MessagesQuery::default()
            },
        )
        .unwrap();
    // The server pages whole turns, so `limit: 1` may answer a user + assistant pair.
    assert!(!page.messages.is_empty() && page.messages.len() <= detail.messages.len());
    http.rename_session(&session_id, "pc-client live test")
        .unwrap();
    http.set_thinking(&session_id, &ThinkingLevel::Low).unwrap();
    http.abort(&session_id).unwrap();

    // Resume from the cursor: no event at or below it is replayed.
    drop(stream);
    drop(pump);
    while inbox.drain(256, Duration::from_millis(4)).remaining > 0 {}
    let mut pump = Pump::new(&inbox);
    *cursor.0.lock().unwrap() = ResumePoint {
        from_sequence: Some(last_sequence.max(detail.last_sequence.max(0) as u64)),
        stream_epoch: Some(epoch.clone()),
        cursor: None,
    };
    let resumed_from = cursor.resume_point().from_sequence.unwrap();
    let stream = EventStream::start(
        http.clone(),
        Arc::clone(&inbox),
        cursor.clone(),
        StreamConfig {
            server: Some(S),
            ..StreamConfig::default()
        },
    );
    pump.until(Duration::from_secs(10), |item| {
        matches!(item, Item::Opened { .. })
    });
    http.rename_session(&session_id, "pc-client live test 2")
        .unwrap();
    let after = pump.until(Duration::from_secs(10), |item| {
        matches!(item, Item::Event { event, .. } if event.session_id == session_id && matches!(event.event, Event::SessionUpdated(_)))
    });
    for item in &after {
        if let Item::Event { event, .. } = item
            && event.session_id == session_id
        {
            assert!(
                event.sequence > resumed_from,
                "replayed {} <= {resumed_from}",
                event.sequence
            );
        }
    }
    assert!(!after.iter().any(|i| matches!(
        i,
        Item::Link {
            status: LinkStatus::Disconnected,
            ..
        }
    )));
    http.delete_session(&session_id, Some(&cwd)).unwrap();
    // Deleting again is still success (404 is "already gone").
    http.delete_session(&session_id, Some(&cwd)).unwrap();
    stream.stop();
}

#[test]
#[ignore = "needs PC_TEST_CLI"]
fn live_local_spawn() {
    let Ok(cli) = std::env::var("PC_TEST_CLI") else {
        eprintln!("PC_TEST_CLI not set; skipping");
        return;
    };
    let root = std::path::PathBuf::from("/tmp/opencode").join(unique("pc-local"));
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut config = LocalServerConfig::new("node", cli, root.join("data"));
    config.env = vec![
        ("HOME".into(), home.to_string_lossy().into_owned()),
        (
            "XDG_RUNTIME_DIR".into(),
            root.join("xdg").to_string_lossy().into_owned(),
        ),
    ];
    let started = Instant::now();
    let server = LocalServer::start(&config).unwrap();
    eprintln!(
        "local server on port {} in {:?}",
        server.port,
        started.elapsed()
    );
    assert!(
        server.token.is_some(),
        "run file carries the local CLI token"
    );
    assert!(!format!("{server:?}").contains(server.token.as_ref().unwrap().expose()));
    let http = server.http();
    assert!(http.probe().unwrap().ready());
    // The event stream authenticates with the local CLI token over loopback.
    let inbox: Arc<Inbox> = Arc::new(Inbox::new());
    let stream = EventStream::start(
        http.clone(),
        Arc::clone(&inbox),
        Arc::new(ResumePoint::default),
        StreamConfig::default(),
    );
    let mut pump = Pump::new(&inbox);
    pump.until(Duration::from_secs(10), |item| {
        matches!(item, Item::Opened { .. })
    });
    let pid = server.pid();
    // Stopping the server mid-stream: the drop is hidden for 2 s, then shown.
    let dropped = Instant::now();
    server.stop(Duration::from_secs(5), None);
    eprintln!("server stopped in {:?}", dropped.elapsed());
    pump.until(Duration::from_secs(10), |item| {
        matches!(
            item,
            Item::Link {
                status: LinkStatus::Disconnected,
                ..
            }
        )
    });
    let shown_after = dropped.elapsed();
    eprintln!("disconnected shown after {shown_after:?}");
    assert!(
        shown_after >= Duration::from_millis(1_900) && shown_after < Duration::from_secs(4),
        "{shown_after:?}"
    );
    stream.stop();
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists()
            || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|s| s.contains(") Z "))
                .unwrap_or(true)
    );
    let _ = std::fs::remove_dir_all(&root);
}
