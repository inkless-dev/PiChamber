# pc-terminal

Terminal core for the native client, with no UI. It contains the
`/api/terminal/ws` v3 client, the terminal HTTP routes, and a VT model that
turns server output into grid snapshots. The GPUI view only paints those
snapshots and encodes input.

## Sources

| Rust | Mirrors |
| --- | --- |
| `protocol.rs` | `server/lib/terminal/terminal-ws-protocol.js` (+ its test vectors), message shapes in `runtime.js` |
| `connection.rs` | `TerminalTransport` in `packages/ui/src/lib/terminalApi.ts`; upgrade auth in `runtime.js`, `ui-auth/ui-auth.js`, `ui-auth/local-cli-auth.js`, `security/request-security.js` |
| `api.rs` | the HTTP functions in `terminalApi.ts`; routes in `runtime.js`; shell ids from `shells.js` |
| `model.rs` | xterm.js behaviour in `components/terminal/TerminalViewport.tsx` (replay vs live, `onData` replies, OSC 52 off) |

## Wire summary

- All frames, in both directions, are binary WebSocket messages: the byte `0x01`
  followed by a JSON object `{t, v: 3, ...}`.
- The client sends `hello`, `ping`, `attach{s}`, `detach{s}` and `write{s,d}`.
- The server sends `hello`, `pong`, `snapshot{s,q,history,status,exitCode,signal,runtime,ptyBackend}`,
  `output{s,q,d,r?}`, `exit{s,q,exitCode,signal}`, `restarted{s,q,history}` and
  `error{s?,code,message,fatal}`.
- `q` is a sequence number per terminal. Every attach, including the re-attach
  after a reconnect, starts with a snapshot. The client drops events whose `q`
  is not greater than the last sequence it saw for that terminal.
- `d` is the live output, byte for byte. `r` is the same output with
  terminal query exchanges removed, and it appears only when it differs from
  `d`. History is built from `r`.
- A frame can be at most 64 KiB. `write.d` can be at most 65,536 UTF-16 code
  units and must not be empty. `encode_write` splits input to stay within both
  limits.
- Create, resize, appearance, restart, close and force-kill use HTTP.

## Auth

- Send the bearer token as an `Authorization` header on the upgrade
  request (`WsAuth::BearerHeader`, the default). This works for both
  `oc_client_` tokens and the local CLI token over loopback.
- Don't mint a URL token from the CLI token. The server refuses such a token
  when the socket opens.
- Send `Origin` set to the server's own origin. The server requires this when
  UI auth is on and checks it for cross-site requests when UI auth is off.
- `WsAuth::UrlToken` (`?oc_url_token=`, minted before every attempt) is only
  for proxies that strip headers.

## Use

```rust
let inbox = Arc::new(TerminalInbox::new());
inbox.set_waker(Box::new(move || request_frame()));
let conn = TerminalConnection::start(ConnectionConfig::new(http.clone()), inbox.clone())?;
let info = http.create_terminal(&CreateTerminalOptions { cwd, session_id: Some(id.clone()), ..Default::default() })?; // worker thread
conn.attach(&id);

// UI frame
let left = inbox.drain_with(64, Duration::from_millis(2), |event| match event {
    TerminalEvent::Snapshot(s) => term.replace_with_history(&s.history),
    TerminalEvent::Restarted { history, .. } => term.replace_with_history(&history),
    TerminalEvent::Output { data, .. } => {
        term.feed(data.as_bytes());
        for reply in term.take_replies() { conn.write(&id, &reply) }
    }
    _ => {}
});
if left > 0 { request_frame() }
let snap = term.snapshot();   // paint only the rows where snap.damage.is_line_damaged(row) is true
// On resize: if term.resize(cols, rows, cw, ch) { http.resize_terminal(&id, cols, rows) }
```

Each `TerminalEvent::Output` merges consecutive output for one terminal, up
to 256 KiB. If `sync_deadline()` returns a time, call `tick()` at that time.
This flushes a synchronized update (`?2026`) that never finished.

## Tests

- `cargo test -p pc-terminal` runs:
  - the codec tests, using the server's test vectors;
  - the model tests, which feed byte streams covering colours, attributes,
    cursor movement, the alternate screen, wide and combining characters,
    reflow, damage, replies, sync, scrollback and selection;
  - an in-process server test covering shells, create, attach, echo, resize,
    sequence dedupe, a 100k-character paste split under the frame cap,
    reconnect and replay, exit, unknown sessions, the auth headers, backoff
    and 401 handling.
- `PC_LIVE_URL=http://127.0.0.1:3902 cargo test -p pc-terminal --test live -- --ignored`
  runs the live test. It opens bash in `/root/pcdemo/repo`, runs
  `echo pc-terminal-ok`, exits, and closes only the session it created.
