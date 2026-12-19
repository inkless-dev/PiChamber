# replay-server

A fake PiChamber server that replays real recorded traffic from
`native/tools/fixtures/recorded` (written by `tools/fixtures/record.mjs`).
Use it to drive the native client, benchmarks and parity runs without a
model, a Pi daemon or network access (plan N1.9).

There is one session per recorded scenario (`markdown`, `thinking`, `tools`,
`long`, `error`), titled `fixture <name>`, all in the fixtures' project
directory. Posting a prompt to a session streams that scenario's recorded
frames on every open event stream, at their recorded times.
The first recorded user echo carries the posted `text`, as a real server echoes what was
sent, so a client's optimistic row matches it. (The detail served after the replay still has
the recording's text.)

## Usage

```sh
cd native
cargo run -p replay-server -- --port 4900 [--speed 1.0] [--scenario-dir DIR] \
  [--host 127.0.0.1] [--heartbeat-ms 15000] [--stream-epoch HEX]
```

- `--speed 4` plays four times faster; `--speed 0.5` at half speed.
- `--scenario-dir` defaults to `native/tools/fixtures/recorded`.
- `--host 0.0.0.0` serves the LAN. There is no auth.
- `--stream-epoch` pins the epoch. Without it each start gets a fresh one,
  so a client resuming across a restart sees an epoch change and resyncs,
  as it would against a restarted daemon.

The startup output lists each fixture and its session id. Nothing is
persisted; every start begins at sequence 0 with no scenario replayed.

### Native client

Point `pc-client` at the server: `HttpClient::new("http://127.0.0.1:4900",
None)`, then use `EventStream` as usual. `pc-app` cannot attach to a server
URL yet; once it can, give it the same URL. The integration tests in
`tests/replay.rs` show the whole flow.

### React UI

The Vite dev server proxies `/api`, `/auth` and `/health` to
`127.0.0.1:$PICHAMBER_PORT` (`packages/web/vite.config.ts`), so you can run
Vite on its own against this server:

```sh
cd native && cargo run -p replay-server -- --port 4900 &
cd packages/web && PICHAMBER_PORT=4900 bun x vite --port 5180
```

Do not use `bun run dev`; it also starts the real API server. This setup has
not been checked in a browser. The React UI calls many routes this server
lacks (session folders, shelf, themes, settings, snippets, extensions,
plugins, Git, files, terminal WebSocket). Those answer 404, so expect error
toasts and empty panels around the chat. The session list, the session view
and streaming use only the routes below.

## Endpoints

| Route | Behaviour |
|---|---|
| `GET /health`, `GET /api/version` | Static `ok` bodies with `apiVersion: 1`. |
| `GET /auth/session` | `{ authenticated: true, disabled: true }` (no password). |
| `GET /api/pi/runtime` | `ready`, `events.streamEpoch` capability, the server epoch. |
| `GET /api/pi/projects`, `POST /api/pi/projects/select` | The fixtures' directory as the only project; select echoes its input. |
| `GET /api/pi/sessions[?directory=]` | One row per scenario, with `live` (idle/busy) and `inputState`. |
| `GET /api/pi/sessions/pending-input` | Empty list. |
| `GET /api/pi/sessions/:id` (and `/snapshot`) | Before a completed replay: the recorded `create` body. After one: the recorded `detail`. `lastSequence`, `streamEpoch`, `serverNow`, `isStreaming` and `lifecycle` are restamped. While a replay runs, `lastSequence` is the sequence just before it began. |
| `GET /api/pi/sessions/:id/messages?before=&limit=` | Pages of the same body (default 50, at most 100), with `hasMoreBefore` and `beforeCursor`. |
| `POST /api/pi/sessions/:id/prompt`, `/steer`, `/follow-up` | Validated as in `routes.js` (400 `INVALID_ARGUMENT`, 409 `STALE_STREAM_EPOCH`). Answers 202 `{ accepted, messageId }` and starts the replay. Repeating an `operationId` answers `deduplicated: true` without replaying. Sending while a replay runs answers 400 `SESSION_BUSY`. |
| `POST /api/pi/sessions/:id/send-receipt` | `accepted` with the receipt for a known `kind` + `operationId` under the current epoch, otherwise `unknown`. |
| `POST /api/pi/sessions/:id/abort` | Stops the replay and answers 204 once the interrupt frames are out (see below). A no-op when idle. |
| `POST .../model`, `.../thinking`, `PATCH /api/pi/sessions/:id` | 204, no effect. |
| `GET /api/pi/providers`, `/engines`, `/commands` | One `fixtures` provider with `fixture-model`; no engines; no commands. |
| `GET`/`PUT /api/pi/ui-settings` | An in-memory record; starts empty. |
| `GET /api/pi/events` | SSE; details below. |

Anything else answers 404 `{ error: { code: "NOT_FOUND" } }`. An unknown
session id answers 404 `INVALID_SESSION`.

### Event stream

- Query handling follows `routes.js`. `fromSequence` must be a safe
  non-negative integer and needs `capabilities=events.streamEpoch` plus
  `streamEpoch`, otherwise 400 `DAEMON_PROTOCOL_MISMATCH`. `sessionId`
  filters frames to one session. `cursor` is accepted and ignored.
- Every session shares one sequence space, like a daemon. A resume with the
  current epoch and a cursor inside the retained log replays only the logged
  frames after it. Any other cursor, including one from another epoch, gets a
  `session.snapshot` with `resync: true` for each matching session; the
  snapshot takes the next sequence, as `publishSnapshot` does. A fresh attach
  filtered by `sessionId` gets that session's snapshot. A fresh unfiltered
  attach gets no backlog.
- After the backlog comes one immediate `event: heartbeat` / `data: {}`,
  then live frames, with a heartbeat after every idle `--heartbeat-ms`.
- Replayed frames keep their recorded bytes except for three rewrites: the
  envelope `sequence` (next in the shared space), `streamEpoch`, and
  sequence-derived ids such as `assistant-<sessionId>-<seq>`, which are
  renumbered so a second replay gets fresh message ids whose `parentId`
  links still match.
- Abort publishes what the daemon emits when `sessions.abort` stops a
  streaming turn: `assistant.message.end` for the open assistant message
  (its text so far), then `session.interrupted` (`user-abort`, not
  streaming), `session.lifecycle` `idle`, and `session.interrupted`
  (`user-abort`, streaming).

## Tests

`cargo test -p replay-server` starts the server in-process on an ephemeral
port. REST calls go through `pc-client` and SSE through a raw socket, and
everything is decoded with `pc-protocol`. The tests cover:

- every REST route decodes with `pc-protocol`;
- a `markdown` prompt: the concatenated deltas equal the `message.end` text
  and the recorded final text, and sequences strictly increase;
- a second replay continues the sequence with fresh message ids, receipts
  work, a duplicate `operationId` is deduplicated, and a stale epoch is
  refused;
- a resume with `fromSequence` gets exactly the unseen frames, another epoch
  gets a resync snapshot, and a cursor without the capability gets 400;
- abort sends its frames in order, a send while busy is refused, and the
  session can be prompted again afterwards;
- heartbeats;
- all five scenarios replay completely and every frame decodes.

## Limitations

- The detail and messages bodies are recorded snapshots. The user text in
  the stream and in the detail is the recorded prompt, not the text you
  sent. After any number of replays the detail still holds one turn. A
  detail fetched mid-replay holds the pre-prompt state; the turn arrives
  only on the stream.
- Timestamps in payloads (`startedAt`, `runStartedAt`, `serverNow`) are the
  recorded ones; only the REST `serverNow` is live. Tool call ids are not
  renumbered, so a second `tools` replay repeats them, while `partId`s
  differ.
- Abort does not end open tool calls. Steer and follow-up replay the same
  scenario as a prompt rather than queueing.
- Directory filters on the event stream and the `cursor` parameter are
  ignored. The replay log keeps the newest 50,000 frames.
- HTTP is minimal: one request per connection (`Connection: close`),
  `Content-Length` bodies only, no TLS, no compression, no WebSockets.
