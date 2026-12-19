//! `TerminalConnection` + `TerminalApi` against an in-process server that
//! speaks the v3 protocol (WebSocket) and the terminal HTTP routes.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pc_client::{HttpClient, Secret};
use pc_terminal::protocol::{self, ErrorMessage, MAX_PAYLOAD_BYTES, Message, Snapshot};
use pc_terminal::{
    ConnectionConfig, CreateTerminalOptions, Terminal, TerminalApi, TerminalConnection,
    TerminalEvent, TerminalInbox, TerminalPalette, TerminalStatus,
};
use tungstenite::handshake::server::{Request, Response};
use tungstenite::protocol::WebSocketConfig;

#[derive(Default)]
struct Sess {
    cols: u16,
    rows: u16,
    seq: u64,
    history: String,
    running: bool,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Sess>,
    /// (Origin, Authorization) of every upgrade.
    upgrades: Vec<(Option<String>, Option<String>)>,
    /// Largest client frame seen.
    max_frame: usize,
}

type Shared = Arc<Mutex<State>>;

fn start_server() -> (String, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state: Shared = Arc::default();
    let s = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let s = s.clone();
            std::thread::spawn(move || {
                let mut head = [0u8; 24];
                let n = stream.peek(&mut head).unwrap_or(0);
                if head[..n].starts_with(b"GET /api/terminal/ws") {
                    serve_ws(stream, s);
                } else {
                    serve_http(stream, s);
                }
            });
        }
    });
    (base, state)
}

fn serve_http(stream: TcpStream, state: Shared) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        if header == "\r\n" || header.is_empty() {
            break;
        }
        if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let mut st = state.lock().unwrap();
    let (status, reply) = match (method.as_str(), path.as_str()) {
        ("GET", "/api/terminal/shells") => (
            200,
            serde_json::json!([
                { "id": "auto", "name": "Auto", "supportsLogin": true },
                { "id": "bash", "name": "bash", "supportsLogin": true },
                { "id": "weird", "name": "x", "supportsLogin": false },
            ]),
        ),
        ("POST", "/api/terminal/create") => {
            let id = json["sessionId"].as_str().unwrap_or("generated").to_owned();
            let cols = json["cols"].as_u64().unwrap_or(80) as u16;
            let rows = json["rows"].as_u64().unwrap_or(24) as u16;
            st.sessions.insert(
                id.clone(),
                Sess {
                    cols,
                    rows,
                    history: "welcome\r\n".into(),
                    running: true,
                    ..Default::default()
                },
            );
            (
                200,
                serde_json::json!({ "sessionId": id, "cols": cols, "rows": rows, "status": "running" }),
            )
        }
        ("POST", p) if p.ends_with("/resize") => {
            let id = p
                .trim_start_matches("/api/terminal/")
                .trim_end_matches("/resize");
            match st.sessions.get_mut(id) {
                Some(sess) => {
                    sess.cols = json["cols"].as_u64().unwrap() as u16;
                    sess.rows = json["rows"].as_u64().unwrap() as u16;
                    (200, serde_json::json!({ "success": true }))
                }
                None => (
                    404,
                    serde_json::json!({ "error": "Terminal session not found" }),
                ),
            }
        }
        ("DELETE", p) => {
            let id = p.trim_start_matches("/api/terminal/");
            match st.sessions.remove(id) {
                Some(_) => (200, serde_json::json!({ "success": true })),
                None => (
                    404,
                    serde_json::json!({ "error": "Terminal session not found" }),
                ),
            }
        }
        _ => (404, serde_json::json!({ "error": "not found" })),
    };
    drop(st);
    let body = reply.to_string();
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn serve_ws(stream: TcpStream, state: Shared) {
    let seen = state.clone();
    let callback = move |req: &Request, res: Response| {
        let get = |name: &str| {
            req.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        seen.lock()
            .unwrap()
            .upgrades
            .push((get("origin"), get("authorization")));
        Ok(res)
    };
    // The real server's `maxPayload`.
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_PAYLOAD_BYTES))
        .max_frame_size(Some(MAX_PAYLOAD_BYTES));
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(stream, callback, Some(config)) else {
        return;
    };
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, m: &Message| {
        ws.send(tungstenite::Message::Binary(protocol::encode(m).into()))
    };
    let _ = send(&mut ws, &Message::Hello);
    loop {
        let raw = match ws.read() {
            Ok(tungstenite::Message::Binary(b)) => b,
            Ok(tungstenite::Message::Text(_)) => {
                let _ = send(
                    &mut ws,
                    &Message::Error(ErrorMessage {
                        session: None,
                        code: Some("BAD_FRAME".into()),
                        message: "Binary control frame required".into(),
                        fatal: false,
                    }),
                );
                continue;
            }
            Ok(_) => continue,
            Err(_) => return,
        };
        {
            let mut st = state.lock().unwrap();
            st.max_frame = st.max_frame.max(raw.len());
        }
        let Ok(message) = protocol::decode(&raw) else {
            continue;
        };
        let mut out = Vec::new();
        {
            let mut st = state.lock().unwrap();
            match message {
                Message::Ping => out.push(Message::Pong),
                Message::Attach { session } => match st.sessions.get(&session) {
                    Some(sess) => out.push(Message::Snapshot(Snapshot {
                        session,
                        seq: sess.seq,
                        history: sess.history.clone(),
                        status: if sess.running {
                            TerminalStatus::Running
                        } else {
                            TerminalStatus::Exited
                        },
                        exit_code: None,
                        signal: None,
                        runtime: Some("node".into()),
                        pty_backend: Some("fake".into()),
                    })),
                    None => out.push(Message::Error(ErrorMessage {
                        session: Some(session),
                        code: Some("SESSION_NOT_FOUND".into()),
                        message: "Terminal session not found".into(),
                        fatal: true,
                    })),
                },
                Message::Write { session, data } => {
                    let Some(sess) = st.sessions.get_mut(&session) else {
                        continue;
                    };
                    let output = |sess: &mut Sess, text: String| {
                        sess.seq += 1;
                        sess.history.push_str(&text);
                        Message::Output {
                            session: session.clone(),
                            seq: sess.seq,
                            data: text,
                            replay: None,
                        }
                    };
                    match data.as_str() {
                        "drop\r" => return,
                        "size\r" => {
                            let text = format!("{}x{}\r\n", sess.cols, sess.rows);
                            out.push(output(sess, text));
                        }
                        "dup\r" => {
                            // A stale sequence must be ignored by the client.
                            out.push(Message::Output {
                                session: session.clone(),
                                seq: sess.seq,
                                data: "DUP".into(),
                                replay: None,
                            });
                            out.push(output(sess, "after-dup\r\n".into()));
                        }
                        "exit\r" => {
                            out.push(output(sess, "exit\r\n".into()));
                            sess.seq += 1;
                            sess.running = false;
                            out.push(Message::Exit {
                                session: session.clone(),
                                seq: sess.seq,
                                exit_code: Some(0),
                                signal: None,
                            });
                        }
                        _ => out.push(output(sess, data.replace('\r', "\r\n"))),
                    }
                }
                _ => {}
            }
        }
        for m in out {
            if send(&mut ws, &m).is_err() {
                return;
            }
        }
    }
}

/// Collect inbox events until `done` holds for everything seen so far.
fn collect(
    inbox: &TerminalInbox,
    seen: &mut Vec<TerminalEvent>,
    done: impl Fn(&[TerminalEvent]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        seen.extend(inbox.drain_all());
        if done(seen) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out; seen {seen:#?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn output_text(events: &[TerminalEvent], session: &str) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            TerminalEvent::Output {
                session: s, data, ..
            } if s == session => Some(data.as_str()),
            _ => None,
        })
        .collect()
}

fn apply(term: &mut Terminal, conn: &TerminalConnection, session: &str, event: &TerminalEvent) {
    match event {
        TerminalEvent::Snapshot(s) if s.session == session => term.replace_with_history(&s.history),
        TerminalEvent::Restarted { history, .. } => term.replace_with_history(history),
        TerminalEvent::Output {
            session: s, data, ..
        } if s == session => {
            term.feed(data.as_bytes());
            for reply in term.take_replies() {
                conn.write(session, &reply);
            }
        }
        _ => {}
    }
}

#[test]
fn create_attach_echo_resize_reconnect_exit() {
    let (base, state) = start_server();
    let http = HttpClient::new(base.clone(), Some(Secret::new("test-token")));

    let shells = http.terminal_shells().unwrap();
    assert_eq!(
        shells.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["auto", "bash"]
    );
    let info = http
        .create_terminal(&CreateTerminalOptions {
            cwd: "/tmp".into(),
            session_id: Some("t1".into()),
            cols: Some(80),
            rows: Some(24),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        (info.session_id.as_str(), info.status.as_str()),
        ("t1", "running")
    );

    let inbox = Arc::new(TerminalInbox::new());
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    inbox.set_waker(Box::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    }));
    let conn =
        TerminalConnection::start(ConnectionConfig::new(http.clone()), inbox.clone()).unwrap();
    let mut term = Terminal::new(80, 24, TerminalPalette::default());
    let mut seen = Vec::new();

    // Attach: connected, then the authoritative snapshot.
    conn.attach("t1");
    collect(&inbox, &mut seen, |e| {
        e.iter().any(|e| matches!(e, TerminalEvent::Snapshot(_)))
    });
    assert_eq!(seen[0], TerminalEvent::Connected { reconnect: false });
    assert!(wakes.load(Ordering::SeqCst) >= 1);
    for e in &seen {
        apply(&mut term, &conn, "t1", e);
    }
    assert_eq!(term.snapshot().text()[0], "welcome");

    // Input echo.
    seen.clear();
    conn.write("t1", "hello\r");
    collect(&inbox, &mut seen, |e| {
        output_text(e, "t1").contains("hello")
    });
    for e in &seen {
        apply(&mut term, &conn, "t1", e);
    }
    assert_eq!(term.snapshot().text()[..2], ["welcome", "hello"]);

    // Resize: model first, then the PTY over HTTP.
    assert!(term.resize(100, 30, 8, 16));
    http.resize_terminal("t1", 100, 30).unwrap();
    seen.clear();
    conn.write("t1", "size\r");
    collect(&inbox, &mut seen, |e| {
        output_text(e, "t1").contains("100x30")
    });

    // Stale sequences are dropped.
    seen.clear();
    conn.write("t1", "dup\r");
    collect(&inbox, &mut seen, |e| {
        output_text(e, "t1").contains("after-dup")
    });
    assert!(!output_text(&seen, "t1").contains("DUP"));

    // A large paste is split under the server's frame cap and arrives whole.
    let paste: String = "0123456789\"é😀".chars().cycle().take(100_000).collect();
    seen.clear();
    conn.write("t1", &paste);
    collect(&inbox, &mut seen, |e| {
        output_text(e, "t1").len() >= paste.len()
    });
    assert_eq!(output_text(&seen, "t1"), paste);
    assert!(state.lock().unwrap().max_frame <= MAX_PAYLOAD_BYTES);

    // The server drops the socket: reconnect, re-attach, fresh snapshot.
    seen.clear();
    conn.write("t1", "drop\r");
    collect(&inbox, &mut seen, |e| {
        e.iter().any(|e| matches!(e, TerminalEvent::Snapshot(_)))
    });
    assert!(matches!(
        seen[0],
        TerminalEvent::Reconnecting { attempt: 1, .. }
    ));
    assert!(seen.contains(&TerminalEvent::Connected { reconnect: true }));
    let TerminalEvent::Snapshot(snapshot) = seen.last().unwrap() else {
        panic!()
    };
    assert!(snapshot.history.contains("hello"));
    for e in &seen {
        apply(&mut term, &conn, "t1", e);
    }
    // The screen was rebuilt from history (ending with the paste).
    let tail: String = paste
        .chars()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    assert!(term.snapshot().text().join("").contains(&tail));

    // Exit.
    seen.clear();
    conn.write("t1", "exit\r");
    collect(&inbox, &mut seen, |e| {
        e.iter().any(|e| matches!(e, TerminalEvent::Exit { .. }))
    });
    assert!(seen.iter().any(|e| matches!(
        e,
        TerminalEvent::Exit { session, exit_code: Some(0), signal: None, .. } if session == "t1"
    )));

    // Unknown terminals get a fatal error.
    seen.clear();
    conn.attach("missing");
    collect(&inbox, &mut seen, |e| {
        e.iter().any(|e| matches!(e, TerminalEvent::Error(_)))
    });
    let TerminalEvent::Error(error) = &seen[0] else {
        panic!("{seen:?}")
    };
    assert_eq!(
        (error.code.as_deref(), error.fatal),
        (Some("SESSION_NOT_FOUND"), true)
    );

    http.close_terminal("t1").unwrap();
    conn.close();
    assert_eq!(inbox.drain_all().last(), Some(&TerminalEvent::Closed));

    // Both upgrades carried the server's own origin and the bearer header.
    let upgrades = state.lock().unwrap().upgrades.clone();
    assert_eq!(upgrades.len(), 2);
    for (origin, auth) in upgrades {
        assert_eq!(origin.as_deref(), Some(base.as_str()));
        assert_eq!(auth.as_deref(), Some("Bearer test-token"));
    }
}

#[test]
fn no_connection_until_attach_and_reconnect_backoff() {
    // Nothing listens on this port: attempts fail and back off.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let inbox = Arc::new(TerminalInbox::new());
    let conn = TerminalConnection::start(
        ConnectionConfig::new(HttpClient::new(base, None)),
        inbox.clone(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(inbox.is_empty(), "idle connection must not dial");
    conn.attach("t1");
    let mut seen = Vec::new();
    collect(&inbox, &mut seen, |e| {
        e.iter()
            .filter(|e| matches!(e, TerminalEvent::Reconnecting { .. }))
            .count()
            >= 2
    });
    let attempts: Vec<_> = seen
        .iter()
        .filter_map(|e| match e {
            TerminalEvent::Reconnecting { attempt, retry_in } => Some((*attempt, *retry_in)),
            _ => None,
        })
        .collect();
    assert_eq!(attempts[0], (1, Duration::from_millis(500)));
    assert_eq!(attempts[1], (2, Duration::from_millis(1000)));
    // Detaching everything stops retrying.
    conn.detach("t1");
    std::thread::sleep(Duration::from_millis(1500));
    seen.clear();
    seen.extend(inbox.drain_all());
    assert!(
        seen.iter()
            .filter(|e| matches!(e, TerminalEvent::Reconnecting { .. }))
            .count()
            <= 1,
        "{seen:?}"
    );
    drop(conn);
}

#[test]
fn auth_rejection_is_reported() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let inbox = Arc::new(TerminalInbox::new());
    let conn = TerminalConnection::start(
        ConnectionConfig::new(HttpClient::new(base, None)),
        inbox.clone(),
    )
    .unwrap();
    conn.attach("t1");
    let mut seen = Vec::new();
    collect(&inbox, &mut seen, |e| {
        e.iter()
            .any(|e| matches!(e, TerminalEvent::Reconnecting { .. }))
    });
    assert_eq!(seen[0], TerminalEvent::AuthRejected { status: 401 });
}
