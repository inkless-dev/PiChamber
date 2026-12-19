# pc-sync

Client-side session sync for the native PiChamber client: a pure Rust port
of the web client's reducer and store rules. No I/O, no timers, no UI
framework. The caller feeds it decoded stream items and REST results and
schedules whatever the returned `Changes` ask for.

## What it mirrors

| Module | TypeScript source |
|---|---|
| `text_delta.rs` | `lib/pi/text-delta.ts` (`applyAssistantTextDelta`) |
| `reducer.rs`, `tools.rs` | `lib/pi/reducers/streamReducers.ts`, the stream half of `reducerHelpers.ts`, `markHydratedLiveActivity` in `sessionProjection.ts` |
| `events.rs` | the event switch of `lib/pi/event-reducer.ts` (`applyPiEvent`), `extensionReducers.ts`, `bashReducers.ts`, `session.snapshot` |
| `hydrate.rs` | `hydrateSessionFromDetail` and `mergeHydratedSession` (`sync/pi-session-store-helpers.ts`), older-page merge |
| `transcript.rs` | the per-session reducer state plus `recoveredErrorIdsFor` (`visible_messages`) |
| `store.rs` | sequencing in `applyPiEvent`, `PiSessionStore.commitEvents`, `streamCursor` |
| `lifecycle.rs` | `commitHydratedSession`, `loadOlderMessages`, `resetForEpochChange`, `queueSyncRecovery`, `commitDeletion`, `evictIdleTranscripts`, directory lists |
| `outbox.rs` | the send half of `PiSessionStore.prompt` and the receipt rules in `lib/pi/DOCUMENTATION.md`; the optimistic row is new (PLAN §5.5) |
| `catalog.rs` | the metadata the chat MVP needs from `sync/pi-session-catalog.ts` |

## API in one screen

```rust
let mut store = Store::new();              // or Store::with_clock(..)
store.establish_epoch(&health.stream_epoch);
store.apply_detail(&detail)?;              // hydrate (create, getSession, recovery)
let changes = store.apply(&parse_line(line)?); // fast delta or full envelope
let cursor = store.cursor_for_reconnect(); // ?fromSequence= & streamEpoch
store.on_epoch_changed(&new_epoch);        // after a health-verified restart
for id in store.next_rehydrations() { /* fetch, then apply_detail / on_detail_failed */ }
let (body, _) = store.begin_send(request)?; // optimistic row + POST body
store.on_send_result(&op_id, outcome);
store.evict_idle();                        // deferred, after a commit
```

`Changes` names, per session, the earliest dirty message index, whether
the change was text-only growth (summary version unchanged), the new
`version`/`summary_version`; plus catalog changes, sessions to re-hydrate,
deletions, dropped transcripts, open-URL requests and directories to re-list.
A rejected input says why in `Changes::outcome` (`Duplicate`, `Tombstoned`,
`Draft`, `ForeignEpoch`, `Unstamped`).

## State machines

- `StreamEpoch`: `Unknown` → `Established(id)`. The first stamped event or
  detail establishes it. A different epoch is rejected (`ForeignEpoch`),
  never adopted silently; the caller verifies with a health probe and calls
  `on_epoch_changed`. Project daemons have their own epochs per stream.
- `Hydration`: `NotLoaded` → `Loading` → `Resident` | `Failed { error }`.
  A failure keeps whatever was resident; it never reads as an empty
  transcript.
- `Lifecycle`: `Idle | Busy { command } | Retry(info) | Error | Interrupted`
  (the TypeScript `lifecycle` + `retry` + `runningCommand` fields folded).
- `SendState`: `Pending → Accepted | Failed | Unconfirmed`; an unconfirmed
  send is resolved only by an `accepted` receipt, an echo or a hydration
  that holds it. Nothing is resent.

## Invariants

- Events apply only when `sequence > cursor` for their session; the cursor
  advances before reduction and survives eviction.
- The reconnect cursor is the highest sequence this client applied for a
  main-daemon session, never a snapshot's or detail's `lastSequence`.
- A deleted session is tombstoned first (4096 kept, oldest dropped); no
  event, detail, selection or hydration resurrects it.
- An epoch change drops resident transcripts, cursors and project cursors,
  keeps the catalog, selection and unechoed sends (pending ones become
  unconfirmed), and queues every former resident for recovery.
- Recovery runs selected-first, then most recently used, two at a time;
  a failure keeps the obligation.
- Hydration overlays live state: a busy resident turn and newer resident
  sequences win; a settled fetch at or past the local cursor settles a
  missed turn unless this client has a send in flight.
- Eviction keeps at most 16 transcripts and never evicts the selected,
  busy/retry, sending, waiting-for-input, open-dialog or open-surface
  sessions. Catalog rows and cursors outlive eviction; an event for an
  evicted session asks for a restore.
- Text and thinking deltas only append. Each text/thinking part carries an
  `AppendEpoch { epoch, generation }`: pure appends bump the generation;
  any other change (rewrite, shorter text) takes a new, process-unique
  epoch. A hydration whose text extends the shown text keeps the epoch.
- Live and persisted ids are reconciled through aliases: the daemon's
  synthetic `assistant-<sid>-<seq>` / `user-<sid>-<seq>` ids resolve to the
  persisted entry when one exists.

## Send reconciliation

The client message id is `msg_<operationId>`. The server echoes a plain
prompt as `assistant.message.start` with `role: user` and its own id
(`user-<sessionId>-<seq>`). The echo is matched to the oldest unechoed send
in the session with the same text (exact, then trimmed); the row is re-keyed
to the server id, keeps `row_key` = client id (stable view identity) and the
client id stays an alias. A hydration before the echo keeps the row on top
unless the detail holds an unclaimed user message with that text created no
earlier than the send minus 60 s.

## Deliberate differences from TypeScript (`NOTE(diff)`)

- A terminal lifecycle settles part streaming flags too, not just message
  flags (`reducer::settle_all`).
- `session.error` keeps errors earlier failed retry attempts already carry;
  TypeScript clears them. The server keeps them (recorded `error` fixture).
- Overlap search in `merge_delta` is bounded at 256 bytes on char
  boundaries; TypeScript counts 256 UTF-16 units.
- The stale-snapshot and tail-overlap rules need at least
  `MIN_HEURISTIC_MATCH` (8) bytes; TypeScript accepts 1. A 1-byte match
  dropped bytes from real suffixes (`"foo *"` + `"*bold"`) until
  `message.end` rewrote the part, which paced reveal shows as a jump.
- The optimistic user row is native-only; TypeScript waits for the echo.
- Extension panels, custom-surface frames and editor operations only
  advance the cursor and track open dialogs/surfaces (later tickets).

## Tests

| File | Covers |
|---|---|
| `tests/text_delta.rs` | port of `text-delta.test.ts` + UTF-8 and bound cases |
| `tests/reducer.rs` | port of `event-reducer.test.ts` (`applyPiEvent`, `applyPiEvents`, extension model choice, usage) and `event-reducer-running-command.test.ts` |
| `tests/reducer_tools.rs` | the tool, `session.error` and `session.interrupted` cases of `event-reducer.test.ts` |
| `tests/hydrate.rs` | `hydrateSessionFromDetail` / `projectSession` cases of `event-reducer.test.ts` |
| `tests/merge.rs` | `mergeHydratedSession` cases of `pi-session-store-helpers.test.ts`, append-epoch inheritance |
| `tests/store.rs` | `reconnect.test.ts` cursor/epoch rules, `snapshot.test.ts`, resync recovery queue, tombstones, eviction, send reconciliation |
| `tests/recorded.rs` | replays `native/tools/fixtures/recorded/*` (markdown, thinking, tools, long, error) through the fast and full decoders, with and without an optimistic send, and compares with the final detail |
| `tests/property.rs` | one-by-one vs coalesced deltas give equal text; append epochs constant during pure appends |

Recorded comparisons ignore message/part ids (live synthetic vs persisted
entry ids), `createdAt`, `durationMs` (the detail omits it), tool timestamps,
and treat an empty tool `metadata` object as absent.

Verify:

```sh
cargo test -p pc-sync && cargo clippy -p pc-sync --all-targets -- -D warnings && cargo fmt -p pc-sync
```
