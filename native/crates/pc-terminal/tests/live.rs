//! Against a running dev server (no password). Run with
//! `PC_LIVE_URL=http://127.0.0.1:3902 cargo test -p pc-terminal --test live -- --ignored`.
//! Optional: `PC_LIVE_TOKEN` (bearer), `PC_LIVE_CWD` (default /root/pcdemo/repo).

use std::sync::Arc;
use std::time::{Duration, Instant};

use pc_client::{HttpClient, Secret};
use pc_terminal::{
    ConnectionConfig, CreateTerminalOptions, ForceKillOptions, Terminal, TerminalApi,
    TerminalConnection, TerminalEvent, TerminalInbox, TerminalPalette, ThemeMode,
};

/// Closes the PTY even if the test panics.
struct Cleanup {
    http: HttpClient,
    id: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.http.close_terminal(&self.id).is_err() {
            let _ = self.http.force_kill_terminals(&ForceKillOptions {
                session_id: Some(self.id.clone()),
                cwd: None,
            });
        }
    }
}

#[test]
#[ignore = "needs a running dev server"]
fn live_shell_echo() {
    let base = std::env::var("PC_LIVE_URL").unwrap_or_else(|_| "http://127.0.0.1:3902".into());
    let cwd = std::env::var("PC_LIVE_CWD").unwrap_or_else(|_| "/root/pcdemo/repo".into());
    let token = std::env::var("PC_LIVE_TOKEN").ok().map(Secret::new);
    let http = HttpClient::new(base, token);

    let shells = http.terminal_shells().expect("shells");
    assert!(shells.iter().any(|s| s.id == "auto"));

    let id = format!("pc-terminal-live-{}", std::process::id());
    let info = http
        .create_terminal(&CreateTerminalOptions {
            cwd,
            session_id: Some(id.clone()),
            cols: Some(100),
            rows: Some(30),
            theme_mode: Some(ThemeMode::Dark),
            terminal_background: Some("#1e1e1e".into()),
            terminal_foreground: Some("#cccccc".into()),
            shell: Some("bash".into()),
            login_shell: Some(false),
        })
        .expect("create");
    let _cleanup = Cleanup {
        http: http.clone(),
        id: id.clone(),
    };
    assert_eq!(info.session_id, id);

    let inbox = Arc::new(TerminalInbox::new());
    let conn = TerminalConnection::start(ConnectionConfig::new(http.clone()), inbox.clone())
        .expect("start");
    let mut term = Terminal::new(100, 30, TerminalPalette::default());
    conn.attach(&id);

    let mut sent = false;
    let mut exited = false;
    let mut found = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !exited {
        for event in inbox.drain_all() {
            match event {
                TerminalEvent::Snapshot(s) if s.session == id => {
                    term.replace_with_history(&s.history)
                }
                TerminalEvent::Output { session, data, .. } if session == id => {
                    term.feed(data.as_bytes());
                    for reply in term.take_replies() {
                        conn.write(&id, &reply);
                    }
                }
                TerminalEvent::Exit { session, .. } if session == id => exited = true,
                TerminalEvent::Error(e) => panic!("terminal error {e:?}"),
                TerminalEvent::AuthRejected { status } => panic!("auth rejected {status}"),
                _ => {}
            }
        }
        if !sent && !term.snapshot().text().iter().all(String::is_empty) {
            // Something (the prompt) is on screen; bash buffers early input anyway.
            conn.write(&id, "echo pc-terminal-ok\r");
            sent = true;
        }
        if !found
            && term
                .snapshot()
                .text()
                .iter()
                .any(|line| line.trim() == "pc-terminal-ok")
        {
            found = true;
            conn.write(&id, "exit\r");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let screen = term.snapshot().text().join("\n");
    assert!(found, "output not seen; screen:\n{screen}");
    assert!(exited, "shell did not exit; screen:\n{screen}");
    eprintln!("live screen:\n{screen}");
    conn.close();
    http.close_terminal(&id).expect("close");
    // Already closed: the guard's close fails and force-kill finds nothing.
}
