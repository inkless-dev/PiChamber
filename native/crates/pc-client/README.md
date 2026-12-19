# pc-client

Transport for the native client: REST over blocking HTTP, the
`/api/pi/events` SSE stream, the coalescing inbox the UI drains per frame,
the reconnect state machine, attach and auth, and local-server supervision.
No UI framework dependency. Wire types come from `pc-protocol`; cursors,
epochs and transcript state belong to `pc-sync`.

## Sources

| Rust | Mirrors |
| --- | --- |
| `http.rs`, `api.rs` | `jsonRequest` and `PiClient` in `packages/ui/src/lib/pi/client.ts` |
| `send.rs` | `sendWithReceipt`, `getSendReceipt`, `isDefiniteSendRejection` (client.ts) |
| `error.rs` | `PiRequestError`, `PiSendUnconfirmedError`; error bodies from `routes.js` |
| `stream.rs` | `resolveStreamQuery` and the SSE reader in `packages/ui/src/lib/pi/transport.ts`; `GET /api/pi/events` in `server/lib/pi/routes.js`; heartbeats in `event-stream.js` |
| `framer.rs` | WHATWG SSE parsing; limits from OpenCode `client/sse` |
| `inbox.rs`, `text_delta.rs` | `stream-cadence.ts`, `text-delta.ts`; OpenCode `hub/coalesce.rs`, `stream_slice.rs` |
| `conn.rs` | OpenCode `client/worker.rs`, `servers/link.rs`, `machines/resync.rs` (`reference/opencode.md` §1) |
| `auth.rs` | `server/lib/ui-auth/DOCUMENTATION.md`, `server/lib/client-auth/DOCUMENTATION.md`, `core-routes.js` pairing redeem |
| `assets.rs` | `packages/ui/src/lib/projectIcon.ts`, `components/ui/ProjectIcon.tsx`, `GET /api/fs/project-icon` (`server/lib/fs/routes.js`, `project-icon.js`); `packages/ui/src/hooks/useProviderLogo.ts` |
| `local.rs` | `packages/web/bin/lib/DOCUMENTATION.md`, `commands-serve.js`, `cli-process.js` (run file), `cli-http.js` (shutdown) |

## API

```rust
// One client per server. Clone freely; every call blocks.
let http = HttpClient::new("http://127.0.0.1:3902", token);   // Option<Secret>
http.probe()?;                       // /health, /api/version, /auth/session
http.runtime()?;                     // 503 -> Ok(state: unavailable)
http.list_projects()?; http.select_project(dir)?;
http.list_sessions(Some(dir))?; http.create_session(&input)?;
http.session(id, Some(dir))?; http.session_messages(id, &MessagesQuery { before, limit, .. })?;
http.rename_session(id, title)?; http.delete_session(id, Some(dir))?;   // 404 = Ok
http.send_prompt(&prompt, Some(dir)) / send_steer / send_follow_up  -> Result<PromptResult, SendError>
http.send_receipt(id, &lookup, Some(dir))?;
http.abort(id)?; http.set_model(id, &model)?; http.set_thinking(id, &level)?;
http.providers()?; http.commands(Some(dir))?; http.ui_settings()?; http.put_ui_settings(&s)?;
http.login_password(&password, &device)? -> Secret      // issueClientToken, trustDevice
http.redeem_pairing(pairing_id, &secret, &device)? -> Secret
http.mint_url_token()? -> UrlToken                       // before each WebSocket
http.set_token(Some(token));

// Off the UI thread.
let workers = Workers::new(4);
workers.run_into(&inbox, move || http.list_sessions(None), Reply::Sessions);

// The inbox, generic over the app's reply type.
let inbox: Arc<Inbox<Reply>> = Arc::new(Inbox::new());   // or with_merge(DeltaMerge::TextDeltaRules)
inbox.set_waker(Box::new(move || request_frame()));
let (max, budget) = if visible { DRAIN_VISIBLE } else { DRAIN_OFFSCREEN };
let remaining = inbox.drain_with(max, budget, |item| apply(item));  // or drain(max, budget)
if remaining > 0 { request_frame() }

// The event stream.
let stream = EventStream::start(http.clone(), inbox.clone(), cursor_source, StreamConfig { server: Some(ServerId(1)), ..Default::default() });
stream.reconnect_now();             // after sign-in / token change / network change
stream.stop();

// Local mode.
let sup = LocalSupervisor::start(LocalServerConfig::new(node, cli_js, data_dir), |event| ...);
// Icons (project icons, provider logos). One cache per app.
let assets = Arc::new(AssetCache::new(assets::default_cache_dir().unwrap()));  // or in_memory()
workers.spawn({ let a = assets.clone(); move || { a.load_disk(); } });  // startup: stale disk entries
let peek = assets.peek_project_icon(http.base_url(), dir);   // UI thread, no IO
if peek.due { /* workers: assets.project_icon(&http, dir), then request a frame */ }
if let Some(d) = peek.retry_in { /* re-render after d (automatic failure retries) */ }
// peek.asset: Some(Asset { kind: Svg|Png|Jpeg|Webp|Gif|Other(mime), bytes }) or None -> letter mark
let logo = assets.peek_provider_logo(provider_id);           // bundled logos: ready, never due
if logo.due { /* workers: assets.provider_logo(provider_id) */ }
```

`Item<R>` is `Event { server, event: EventEnvelope }`, `Opened { server,
reconnect }`, `Link { server, status: LinkStatus }`, `Resync { server, reason }`
or `Reply(R)`.

`CursorSource::resume_point()` is called at every connect and returns
`{ from_sequence, stream_epoch, cursor }`. `fromSequence` is sent only with an
epoch (the server answers 400 otherwise); `capabilities=events.streamEpoch` is
always sent.

### Assets

`assets.rs` module docs hold the full rules. In short:

- Project icons: `GET /api/fs/project-icon?directory=` with the server's
  auth. Found: fresh 10 min. 204/empty/non-image/oversized (> 1 MiB): `None`
  (letter mark), fresh 60 s. Failure: keeps any previous icon, due again
  after 2 s, 5 s, 15 s (`Peek::retry_in`), then 60 s. Same numbers as
  `projectIcon.ts`. 200 entries in memory (LRU), keyed by base URL +
  normalized directory.
- Provider logos: `useProviderLogo.ts` candidates and aliases; the bundled
  SVGs from `packages/ui/src/assets/provider-logos` (compiled in, a test
  checks the list) win, else `https://models.dev/logos/<first candidate>.svg`
  with no auth, 10 s deadline, 512 KiB limit. 404: `None` for 10 min;
  failure: `None` for 60 s unless a previous copy exists.
- Disk: `<dir>/<fnv1a128(key)>.{bin,json}` with mime, fetched-at, ETag and
  Last-Modified. Disk entries start stale and are revalidated once per
  session with `If-None-Match`/`If-Modified-Since` (both the server and
  models.dev answer 304). `load_disk` prunes entries older than 30 days.
- ICO bodies become PNG (largest frame, `ico` crate); the UI never sees ICO.

## Threading model

```
reader thread (one per connection attempt)        supervisor thread (one per server)
  ureq GET /api/pi/events                            ConnMachine::step(clock, input)
  read 16 KiB -> SseFramer -> parse_line              recv_timeout(next deadline, max 5 s)
  -> Inbox::push_delta / push_event  ----+            effects: Connect -> spawn reader
  reports Opened/Failed  -> mpsc ------->|                     Abort   -> bump generation
  sets "bytes seen" flag ---------------->|                     Status  -> Inbox Link item
                                          |                     Resync  -> discard + Resync item
HTTP workers (Workers pool)               v
  blocking calls -> done(result) -> Inbox::push_reply
                                          |
UI thread: waker -> frame -> drain_with(16 items / 800 µs, or 256 / 4 ms offscreen)
```

- JSON parsing and coalescing happen on the reader thread. The UI thread only
  pops items.
- A reader cannot be interrupted inside a blocking read. On abort its
  generation stops matching, so it pushes nothing more and exits at its next
  read; the 15 s heartbeat and the 20 s per-read timeout bound that.
- The supervisor wakes at least every 5 s so a wall-clock jump is noticed.
  Nothing else runs while idle.

## Connection state machine (`conn.rs`)

```
            Start                Opened (headers 200)
  Idle ───────────► Connecting ─────────────────────► Open
                     │   ▲  │ 2 s deadline              │ no bytes for 15 s + 5 s,
                     │   │  │ / network / 408,429,5xx   │ EOF, read error, 5xx
                     │   │  ▼                           ▼
                     │   └── Backoff ◄──────────────────┘
                     │ 401/403, other 4xx  ▲ ReconnectNow (skips the wait)
                     ▼                     │
                 AuthFailed ───────────────┘ (timer)
  any ── Stop ──► Closed
  any (not Idle/Closed) ── wall clock jumped > 5 s ──► Resync(Wake), Abort, Connecting
```

`LinkStatus` (what the UI shows) changes only through `Effect::Status`:
`Connecting` → `Connected`; a drop stays `Connected` for 2 s and becomes
`Disconnected` only if not recovered; `AuthRequired` (401/403) and
`Refused { status }` (other 4xx) show at once; `Stopped`. A 400 also emits
`Resync(CursorRejected)` so `pc-sync` can drop the resume cursor.

## Timings

| Constant | Value | Notes |
| --- | --- | --- |
| Connect timeout | 2 s | TCP connect and response headers |
| Retry after a drop | 1 s remote, 150 ms loopback | flat |
| Healthy connection | 1 s | failure ladders reset after this |
| Auth backoff (401/403, other 4xx) | 5 → 15 → 30 → 60 s | last value repeats; reset by a successful open |
| 408 / 429 / 5xx | `1 s << min(n-1, 5)`, cap 30 s, + jitter ≤ 25 % | `Retry-After` honoured when longer (≤ 5 min) |
| Loopback 503 | 250, 500, 1000 ms | daemon starting or draining |
| Stale stream | no bytes for 15 s + 5 s | server heartbeats every 15 s |
| Disconnected label | after 2 s down | shorter drops show nothing |
| Wake from sleep | wall − monotonic > 5 s | discard backlog, resync, reconnect now |
| REST default deadline | 30 s; 60 s for create/detail/messages/sends | `client.ts` |
| REST transient retry | once after 300 ms | network error or 503 `DAEMON_UNAVAILABLE`/`DAEMON_TIMEOUT`; never for sends |
| Local server restart | 1, 2, 4, 8, 16, 30 s | reset after 60 s of uptime |
| Drain budget | 16 items / 800 µs; 256 / 4 ms offscreen | at least one item per frame |
| Coalesce scan | newest 64 entries | |

## Inbox coalescing

- Text and thinking deltas fold into the newest queued delta of the same
  `(server, stream, session, kind, messageId, partId, contentIndex)` when it is
  the first queued entry of that session, scanning back past other sessions.
- `session.tool.update` replaces the queued update for the same
  `(messageId, partId, toolCallId)`; same-session deltas and other tools'
  updates in between do not block it.
- Everything else is a barrier for its session; `Link`, `Resync`, `Opened`
  and `Reply` items are barriers for all.
- The merged entry moves to the tail with the newest envelope, so sequences
  stay in arrival order per session and a cursor never runs ahead.
- `DeltaMerge::Concat` (default) appends. `DeltaMerge::TextDeltaRules` folds
  with `applyAssistantTextDelta` like the React `stream-cadence.ts`.

The fixture replay shows the server sends plain suffix deltas (concatenation
reproduces `assistant.message.end`), while `applyAssistantTextDelta` applied
per delta drops repeated characters at chunk boundaries (`**bold` becomes
`*bold`, ```` ``` ```` becomes ```` `` ````) until `message.end` replaces the
text. That heuristic lives in the reducer (`pc-sync`); `Concat` keeps the
inbox byte-exact.

## Server lifecycle

- **Attach:** `probe()` (`/health`, `/api/version`, `/auth/session`); when
  not `ready()`, `login_password` or `redeem_pairing` returns an
  `oc_client_…` token; store it in a `TokenStore` and `set_token`. HTTP never
  sends `Origin`.
- **WebSockets:** `mint_url_token()` before each connection. Tokens minted
  with the local CLI token never establish a connection (server rule).
- **Local:** `LocalServer::start` runs
  `<node> <cli.js> serve --foreground --port <free port> --quiet` with
  `PICHAMBER_DATA_DIR`, reads the port from stdout and the local CLI token
  from `<data_dir>/run/pichamber-<port>.json`, then waits for `/health`. The
  CLI rejects `--port 0`, so the client picks a free loopback port.
  `stop()` posts `/api/system/shutdown`, then SIGTERM (Unix), then kills.
  `LocalSupervisor` restarts with backoff and reports `LocalEvent`s; the
  port and token change on each start.

## Secrets

`Secret` redacts in `Debug` and has no `Display`. Tokens, passwords, pairing
secrets and the CLI token are only exposed for the `Authorization` header, a
request body to their own endpoint, or a `TokenStore`. Logs never include
tokens, URLs with queries, or frame contents. `KeyringTokenStore` (feature
`keyring`) uses Windows Credential Manager and the Linux Secret Service
(libdbus vendored).

## Tests

- Unit: framer (line endings, splits, BOM, comments, heartbeat, limits),
  inbox (folding, barriers, scan window, tool replacement, drain budgets,
  waker), state machine timings on a simulated clock, wake detection,
  error mapping, send rejection rules, query building.
- `tests/replay.rs`: every recorded fixture through SSE bytes (heartbeats,
  CRLF, random chunking), framer, `parse_line` and inbox with random drains;
  checks barrier order, per-session sequence order, tool snapshots and
  concatenated text.
- `tests/live.rs` (ignored): `PC_TEST_BASE=http://127.0.0.1:3902 cargo test -p
  pc-client --test live -- --ignored` probes, lists, creates a session in
  `PC_TEST_CWD`, streams a prompt, checks the receipt and dedupe, pages,
  renames, resumes from a cursor and deletes. With
  `PC_TEST_CLI=<packages/web/bin/cli.js>` it also spawns a local server in a
  throwaway HOME, streams with the CLI token, stops the server and checks
  that `Disconnected` appears after 2 s.
