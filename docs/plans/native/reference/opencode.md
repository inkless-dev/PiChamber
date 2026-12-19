# OpenCode (Rune) desktop: implementation reference for PiChamber Native

Source: `/root/src/opencode/packages/desktop` (MIT). Paths below are relative to that directory. OpenCode is built on Rune, an in-house retained UI framework. Each Rune primitive is described here in framework-neutral terms, with a note on how to do the same thing in GPUI where it's not obvious. All numbers were read from the code. Knob defaults are the shipped values; OpenCode exposes them in a tuning panel.

Rune vocabulary used below:
- `Tx` is a per-commit transaction. A commit is `instant` (no motion), `animated` (layout changes spring), or `settle` (lands what is moving and carries stick-bottom viewports to their end).
- `memo(key, ver, build)` reuses a built subtree while `ver` is unchanged.
- `wake_at_key(key, due)` is a cancellable, deduplicated one-shot timer on the app clock.
- `Spring::new(d, bounce)` is a duration-parameterised spring. `bounce = 0` means critically damped, the same as Motion's `visualDuration`.

---

## 1. Ingest and threading (`pc-client`, `pc-stream`)

### 1.1 SSE reader
- **One shared poller thread for all SSE sockets.** It has a 1 MiB stack and exits when zero streams remain. Dials (2 s) and reconnect timers run on a task pool. Reads use a 16 KiB buffer, at most 32 `read()`s per socket per turn before yielding to siblings, and a minimum wait slice of 1 ms so OS waits never busy-spin. Source: `crates/opencode-kit/src/client/sse_reactor/mod.rs:34-43`. For us, one reader thread per server is fine, but cap reads per turn if several servers share a thread.
- **Framing.** `data:` lines accumulate until a blank line. The frame or line limit is 32 MiB (`FRAME_LIMIT`). Idle line buffers shrink back to 8 KiB once they pass 64 KiB (hysteresis). Malformed JSON counts as a stream error and triggers reconnect and resync, not a skip. Source: `client/sse/mod.rs:1-43`.
- **Borrowed fast path.** Hot events (`text.delta`, `reasoning.delta`, `step.streamed`, `tool.progress`, `heartbeat`) are deserialized zero-copy. Every other event type goes through a generic `serde_json::Value` path. Source: `client/sse/framing.rs:1-4`. Map this onto PiChamber's `assistant.message.delta`, `assistant.thinking.delta` and `session.tool.update`.
- **Tool name cache.** A bounded map of 512 entries, keyed `(session, message, call_id) -> tool_name`, because later frames omit the name. Source: `sse/mod.rs:49`.

### 1.2 Reconnect timings (`client/worker.rs`)

| Constant | Value | Meaning |
|---|---|---|
| `CONNECT_TIMEOUT` | 2 s | TCP, headers and the first `server.connected` event must all arrive within this (`:17`) |
| `RECONNECT_DELAY_MS` | 1000 | Flat retry for ordinary drops. A connection must stay up this long before `attempt` resets (`:20`) |
| loopback retries | 150, 150, 300, then 1000 ms | Unreachable: always 150 ms. A 503 drain: `250 << min(attempt-1, 2)`, capped at 1000 (`:262-295`) |
| remote 429/502-504 | `1000 << min(attempt-1, 5)`, capped at 30 s, plus jitter up to `base/4` | Honours `Retry-After` (`:244-283`) |
| `AUTH_RETRY_DELAYS_MS` | 5 s, 15 s, 30 s, 60 s | For 401/403, proxy redirects and HTML login walls. Prevents hammering at 1 req/s while locked (`:43`) |
| `EVENTS_IDLE` | 45 s | Silence before the stream is torn down and reopened. The server heartbeats every 15 s. A socket that died during sleep otherwise blocks forever, and sessions stay stuck "running" (`:348`) |
| `SEQUENCE_HANDOFF_MS` | 250 | A blocking `/shell` or `/command` POST releases the session's serial write lane after 250 ms (`:25`) |

- **Reconnect state machine:** `Initial → (handshake) Opened`, `Reconnecting{attempt,last_error} → Reconnected`, `AuthReconnecting`, `Waiting{attempt}`.
  - A *deliberate* resync interrupts any backoff and retries at 0 ms. Deliberate resyncs come from sign-in, the OS reporting it's online, a network change, or verification.
  - A `Reconnected` event (as opposed to `Opened`) triggers a resync.
- **UI "connection lost" label.** It shows only after the drop has lasted `QUIET = 2 s`. A drop shorter than that shows nothing. Source: `crates/opencode-kit/src/servers/link.rs:16`; `apps/desktop/src/workspace/lifecycle/reconnect.rs:1-35`.

### 1.3 Wake from sleep and network change (`client/streams.rs`)
- On wake or a network change, every stream is verified with a fresh `/info` request that has a **1 s** bound (`CHECK`). A server that doesn't answer is reported unreachable immediately and its stream is replaced.
- If the server answers, a stream is *kept* only when it heard bytes (events or heartbeats) within **20 s** (`RECENT_HEARD` is the 15 s heartbeat plus 5 s of jitter) on **both** the monotonic and the wall clock. The monotonic clock pauses during sleep on macOS and the wall clock does not. Otherwise the stream is replaced.
- Each stream carries an epoch. Advancing it wakes the poller so the old file descriptor closes at once.
- The resync machine (`crates/opencode-runtime/src/machines/resync.rs`) has modes `Live | Obstructed | Locked | Sleeping`.
  - A wall-clock jump greater than **5000 ms** relative to the monotonic clock (`WALL_JUMP_MS`) means the machine slept.
  - On wake, the backlog **is discarded and a resync runs**, rather than replaying the queued events as if they were live.
  - The resync settles or times out after 5 s.
  - Two or more unpolled gaps (`UNPOLLED_GAP_THRESHOLD = 2`) escalate to a full server resync.
  - Alerts reconcile to at most one notification per newly actionable session, and one sound per tick.
- **Paging on reconnect** (`machines/pages.rs:352`). On every reconnect the newest page is re-read. If it doesn't reach the loaded messages, older pages are read with sizes `BRIDGE = [20, 40, 140]` until it does, so the longest gap that can be closed costs three requests. After a longer absence only the newest messages are kept.

### 1.4 Coalescing (`client/hub/coalesce.rs`)
Coalescing happens in the queue between the reader and the UI, before the UI ever sees an event.
- **Scan window.** Only the newest `MAX_COALESCE_SCAN = 64` queued entries are scanned (`:10`), so every push is O(1).
- **Text and reasoning deltas.** They merge (`push_str`) into the newest earlier delta of the *same session* when kind, session, message, ordinal, part id and location all match (`:25-34`).
  - The merged entry keeps the **oldest** enqueue timestamp, so the "delta to paint" latency metric stays honest (`:115-118`).
  - Scanning walks back from the newest entry. The first entry for the same session decides: it either merges or returns `None`.
- **Tool progress.** These events carry cumulative metadata, so a new one **replaces** the older entry with the same `(session, message, call id)`.
  - Deltas between the two don't block the replacement.
  - The scan stops at any same-session step, part-lifecycle, usage or other event, and at `session.deleted` (`:185-250`).
- **Barriers.** Everything except deltas and tool progress is a hard barrier: tool called/succeeded/failed, step start/end, execution, revert, compaction, and any non-event status message (`:14-23`). Coalescing never crosses a barrier for the same session. It may skip past entries for *other* sessions.
- PiChamber mapping:
  - Merge consecutive `assistant.message.delta` or `assistant.thinking.delta` for the same message and part.
  - `session.tool.update` (cumulative snapshot) replaces the earlier update for the same call.
  - `*.start`, `*.end`, `session.tool.start`/`end`, `session.lifecycle` and errors are barriers.

### 1.5 Per-frame drain budgets (`crates/opencode-runtime/src/machines/stream_slice.rs:12-16`, `apps/desktop/src/session/events/incoming/batch.rs`)

| Constant | Value |
|---|---|
| `STREAM_SLICE` | **800 µs** per frame, shared by the active server, all parked servers, and same-frame re-polls |
| `MAX_REPLIES` | 12 HTTP replies per drain |
| `MAX_HEARD` | 16 SSE events per drain (visible window) |
| `OFFSCREEN_SLICE` / `OFFSCREEN_MAX_HEARD` | **4 ms / 256 events** when the window is hidden or alerts are held |

- **Slice state.** `Idle | Active{frame_clock_bits, budget, spent, items_applied}`.
  - It resets only when the frame clock value changes. Input frames poll twice, and the second poll reuses the remaining budget.
  - Every frame is guaranteed to apply at least one item (`is_exhausted` requires `items_applied >= 1`).
- **Per-server drain phase.** `Idle | HeardFirst | DrainingHeard{queued}`.
  - If replies use up the budget, SSE events go first next frame.
  - Overflow is held FIFO.
  - Leftover work wakes the next frame immediately.
- **Fast exit.** With an empty inbox, no backlog and no catch-up, the poll returns before reading the clock (`batch.rs:255-277`).
- Other budgets:
  - Background jobs: 2 ms per slice, or 500 µs and at most 2 jobs per frame during interaction (`workspace/lifecycle/jobs.rs:24-28`).
  - Session paging: the latest page is `LATEST = 12` messages, then the first history page brings it to 80 after `EXPAND_AFTER = 50 ms`, then older pages of `OLDER = 20` (`machines/pages.rs:21-190`).
  - A page load times out after 30 s, and a retry waits for a 2 s cooldown.

## 2. Transcript model and incremental change tracking (`pc-sync`)

- **Append proofs** (`crates/opencode-kit/src/model/transcript/append_proof.rs`).
  - A sidecar on the transcript tracks at most `MAX_TRACKED_SLOTS = 8` streaming text or reasoning slots, as `(msg_id, part_idx, epoch, part_gen, len, base_len, prev_len)`.
  - **Invariant:** a `TextAppendProof{epoch, prev_len}` is returned only if the part reached its current length purely through `push_str` appends since `epoch` began.
  - These all start a **fresh epoch** or drop the slot: part creation, overwrite, the `*.ended` full-text replacement, a snapshot merge, retry or restamp, revert, cold packing, and cloning the transcript.
  - Out-of-band part mutations bump `part_gen`, so the proof lookup fails.
  - Epochs come from a global atomic counter (`NonZeroU64`).
  - **Why:** the reveal pacer, the markdown prefix cache and the table cache all key on `(epoch, len)`. A retry or snapshot can never inherit an old cursor, even when message and part ids match (`line_reveal.rs:62-76`).
- **Versions.**
  - Each transcript has a `structural_rev` that bumps on structural changes (`transcript.rs`).
  - The host has a per-session edit ledger (`crates/opencode-runtime/src/transcript_edits/mod.rs`, with a ring of 32 entries per map) that answers three questions:
    - `own_transcript_version(session)`: a monotonic number that ignores sibling sessions and subagents.
    - `own_transcript_summary_version`: **invariant across pure text and reasoning deltas**. It advances on tool calls, step start/end, message count, and cold unpack.
    - `transcript_changed_from(session, since) -> Option<usize>`: the first message index that may have changed. `None` means "can't say", so everything gets re-compared.
  - `transcript_change_since` returns `(prepended, dirty_from)`, so a prepended history page shifts indices instead of invalidating everything (`apps/desktop/src/session/events/edits/versions.rs`).
  - **Rule:** gate per-frame systems on these narrow stamps. Never hash the whole transcripts map per token (AGENTS.md).
- **Echo reconciliation** (`crates/session-view/src/composer/attachments.rs:503`). A local echo `(session, id, body)` is dropped when the server copy with the same id arrives.
  - If the server returns a *different* id with the same trimmed body that isn't already known (a "twin"), the local message is removed. This handles servers that don't honour the client id.
- **Cold storage** (`model/cold_chunks.rs`, `model/prose.rs`). Older complete turns, cut only at user-message boundaries, pack into roughly 64 KiB zstd-fast chunks off the UI thread.
  - Settled text bodies of 512 B or more are stored compressed, with precomputed `(flags, hash)`.
  - Live and streaming text stays a plain `String`.
  - Probably unnecessary for us at first, but keep the hot and cold split in mind for the "<200 MB with 10 sessions" target.

## 3. Streaming reveal pacer: "Causal Adaptive Drip" (`pc-stream`)

Files: `crates/session-view/src/line_reveal.rs`, `line_reveal/drip.rs`, `snap.rs`, `wake.rs`, `watch.rs`.

### 3.1 Contract
It smooths server batches that arrive every 32 to 100 ms into a steady per-frame byte flow. The cursor never passes the bytes that have arrived (strictly causal), and it is strictly monotonic. Partial Markdown is never flashed. When the turn ends the remainder drains over 90 ms. Source: `line_reveal.rs:1-5`.

### 3.2 Constants (`drip.rs`)

| Name | Value | Line |
|---|---|---|
| `DRAIN` | 0.09 s, linear | :9 |
| `STALL_SNAP_SECS` | 0.25 s. Main-thread freeze → move to `Draining` | :11 |
| `TABLE_HOLD_MAX_SECS` | 0.18 s. A partial table row is released after this quiet time | :13 |
| `MAX_STREAM_DT` | 0.14 s per-step integration clamp | :15 |
| `MAX_BOUNDARY_WAIT` | 0.12 s, the longest sleep between word-boundary wakes | :19 |
| `EARLY_WAKE_GUARD` | 1e-4 s (`wake.rs:10`) | |
| `WAKE_MARGIN` | `EARLY_WAKE_GUARD + 0.5e-4` | :22 |
| `MAX_ARMED_SPAN` | 0.45 s. Covers a 0.4 s ink fade; longer spans are treated as clock jumps | :24 |
| `SOFTWARE_REVEAL_DT` | 1/30 s (software renderer path) | :28 |
| step | `1 / clamp(hz ?? 60, 60, 120)`. Hz below 30 or non-finite falls back to 60 | :31-34 |
| `SEEN_CAP` | 1024 epochs remembered (`line_reveal.rs:59`) | |
| initial rate | `clamp(len / 0.08, 90, 420)` B/s, and `ema_batch_dt = 0.065` | :197 |

### 3.3 State per text part
`phase, cursor: f64, rate, arr_rate, last_len, last_arrival, ema_batch_dt, last_tick, origin: Snapshot | Append{epoch, prefix}, generation, shown: usize, reasoning`.

**Phases** (`:38-53`):
- `Streaming`.
- `HoldingTable{release_at}`.
- `SupersededFlush{at}`: later content superseded this part, so it shows the full length for one frame with fade on, then becomes `Done`.
- `Draining{started_at, from}`.
- `Inking{until}`: every byte has been laid out, but the last words are still fading. The same Markdown tree is kept.
- `AwaitingEnd`: stopped locally, but more deltas may still come. No wake is armed.
- `Done`.

### 3.4 Creation (`Drip::new`, `:187`)
- **Start position.** `start = len` (show everything at once) when the part isn't live, under reduced motion, in coalesce (software) mode, or when there's no history and `len > 256`. A big first chunk, such as a reopened session, is never dripped.
  - Otherwise, if there's an append-proven prefix, the reveal starts at that prefix.
  - Otherwise it starts at `initial_stream_seed(text)`.
- **`initial_stream_seed`** (`snap.rs:5`). Skip leading whitespace, then block-marker characters (`# - * + > 0-9 . )`), then spaces. Then take up to 18 bytes of the first word, and snap. This means a freshly mounted row never opens as an empty box.

### 3.5 Step algorithm (`Drip::step`, `:256`)
1. **Behind and stalled.** `was_behind` is true if streaming with `cursor < last_len`, or draining with `shown < last_len`. `stalled` is `was_behind && now - last_tick > 0.25`.
2. **Text shrank or `instant`:** snap to the end and return. Any shrink resets.
3. **Superseded:** snap to the end. If it wasn't coalescing and the text grew, enter `SupersededFlush{now}` and wake in `step_dt` so the flushed tail fades. Then `Done`.
4. **Coalesce (software):** go to `step_coalesced` (§3.9).
5. **Arrival estimator.** When `len > last_len`:
   - `gap = clamp(now - last_arrival, 0.016, 0.35)`
   - `inst = clamp(added / gap, 24, 2400)` B/s
   - `w = 1 - exp(-gap / 0.28)`, then `arr_rate += (inst - arr_rate) * w`
   - `ema_batch_dt = 0.65 * ema_batch_dt + 0.35 * gap`
6. **Phase.**
   - Stalled with bytes hidden → `Draining{now, shown}`.
   - Already `Draining` with bytes hidden → keep it.
   - Live → `Streaming`.
   - Not live while `Streaming` or `HoldingTable` with bytes hidden → `Draining{now, shown}`.
   - Otherwise `Done`.
7. **Time step.** `dt` is `clamp(now - last_tick, 0, 0.14)` if it was behind, otherwise `step_dt`.
8. **Streaming advance** (`advance_streaming`, `:383`), a leaky bucket:
   ```
   quiet = ema_batch_dt * 1.25
   dt_post = clamp((at - last_arrival) - quiet, 0, dt)        // only the post-quiet part decays
   arr = dt_post > 0 ? max(arr_rate * exp(-dt_post / 0.45), 24) : arr_rate
   backlog = len - cursor
   tau   = clamp(ema_batch_dt * 1.45, 0.075, 0.260)
   c_des = arr * clamp(ema_batch_dt * 0.65, 0.025, 0.140)      // desired cushion in bytes
   v_target = backlog >= c_des ? arr + (backlog - c_des) / tau
                               : max(arr * backlog / max(c_des, 8), backlog / tau, 18)
   smooth_tau = v_target > rate ? 0.065 : 0.140                // accelerate fast, decelerate slow
   rate += (v_target - rate) * (1 - exp(-dt / smooth_tau))
   cursor = min(cursor + rate * dt, len)
   ```
9. **Draining.** `cursor = from + (len - from) * clamp((now - started) / 0.09, 0, 1)`, never moving backwards. At `started + DRAIN` the cursor jumps to `len`.
10. **Snap.** `shown = max(snap_stream_slice_with(text, floor(cursor), allow_partial_table = quiet_release || draining), min(shown, len))`.
    - `quiet_release` is true when the target has reached `len` and at least 0.18 s has passed since the last arrival.
11. **Table hold.** If streaming has caught up to `len` but the snap is held back by a partial table row, enter `HoldingTable{release_at = last_arrival + 0.18}`.
12. **Next wake.**
    - Streaming: compute the next revealable boundary `next_k = next_reveal_offset(...)`. Then **bisect 10 times** over `[step_dt, 0.12]` for the earliest `dt` at which the simulated cursor reaches `next_k` (`wake_dt_to_boundary`, `:410`). The resolution is about 120 µs.
    - The point: **don't redraw on sub-word frames**. Sleep until the next word can actually appear.
    - New SSE arrivals bypass the wake through transcript version changes.

### 3.6 Ink tail (`advance`, `:223`)
- When not live and the fade is above 0, if `shown == last_len` and there's live ink (`shown > append prefix`), enter `Inking{until = now + fade}` and wake at `until`.
- After that, the phase becomes `AwaitingEnd` if the step is still open, otherwise `Done`.
- If more text arrives during `Inking` or `AwaitingEnd`, re-enter `Draining`.
- `draining()` is `shown < last_len || Inking`. The turn's "Working" status **waits until the last word lands** before handing over to Copy (`line_reveal.rs:111-120`). Reasoning parts are excluded from that check.

### 3.7 Markdown-safe snapping (`snap.rs:172`)
- **Word boundary.** Step back to a char boundary. If the next byte isn't whitespace, back up at most 16 bytes to the nearest word separator (`space \n \t . , ! ? ; : ) ]`). This only applies if the separator is within 16 bytes, so a long token isn't stuck forever.
- **Partial table row.** Unless partial rows are allowed, a trailing line starting with `|` that's shorter than **280 B** (`TABLE_LONG_ROW_BYTES`) is cut back to the previous line.
- **Bare block prefix.** Repeatedly drop the trailing line while it's a bare block prefix:
  - empty
  - all `#`, all `` ` ``, or all `~`
  - `- * + > | --- *** ___`
  - 1 to 4 digits followed by `.` or `)`
  - a table delimiter row `|-: `
  - an opening fence with no space
  - A first `|` row whose previous line isn't a table row is also dropped.
- **Mermaid floor.** Complete diagram lines and closing fences inside a Mermaid fence are committed as the cursor crosses them (`diagram_commit_floor`, `:109`).
- **Inline delimiters are handled elsewhere.** Closing `**`, `` ` `` and `[label](url` belongs to the markdown renderer's stream mode (`rune_kit::markdown::stream`), not to the pacer. We need the equivalent in `pc-markdown`: render an unclosed inline delimiter as plain text, or hide it, until it closes.
- **Next reveal offset** (`snap.rs:40`). Look ahead up to 4 candidates. Each one extends to the end of the next word (at most 16 B). Skip blank lines. Jump over partial table rows in 280 B probes. Used only to compute the wake time.

### 3.8 Watch and gating (`line_reveal.rs:255`, `watch.rs`)
- The pacer runs **only for the visible window's displayed session**.
  - It doesn't run when the window is hidden, the timeline isn't visible, or the session is "far" (Jump to latest is showing).
  - Otherwise `reset_unwatched` retires every drip, so the next view paints the snapshot settled.
  - `settle()` after a resync does the same: "the first poll after resync paints the entire snapshot settled."
- **Sub-delta fast path.** When the transcript version, message count and the live/instant/coalesce flags haven't changed, only the 1 or 2 pending `(message, part)` entries are stepped in place, with zero allocations (`watch.rs:170-172`).
- **Wake timer machine** (`wake.rs`). `Disarmed | Armed{key, due}`.
  - Re-arming to the same due time within 1e-6 is a no-op.
  - Disarming cancels the key.
  - In GPUI, keep one cancellable `Task` per window, created with `cx.spawn` and `Timer::after`, and replace it on re-arm. Don't call `request_animation_frame` while waiting for a word boundary.
- **Stamp changes only on visible change.** The pacer's observable state only changes when the visible output changes (`Hold` is interior-mutable). Cursor sub-ticks don't dirty the views. In GPUI, call `cx.notify()` only when `shown_changed`.
- **Draining across Idle.** Already-active drips keep draining when an `Idle` notice is appended or `live` flips, so a turn end never snaps (`watch.rs:257-266`). A new user row can seal the previous turn before its last word has landed, so that one owner's pending work is kept across the user barrier.
- **Seed.** A page and a live suffix that arrive together paint the prefix first, with no fade (`watch.rs:445-446`).

### 3.9 Software renderer and reduced motion
- **Instant mode.** `instant = reduced_motion || pacer knob == Off`. Text is revealed immediately (`watch.rs:650`).
- **Coalesce mode.** `coalesce = !instant && software_decorative_reduced`. This is true only when the app has settled on a software renderer *and* the user hasn't forced smooth mode (`lib.rs:126-129`).
  - Updates are capped at **≤ 30 Hz** of latest content.
  - The first chunk and the final text show immediately.
  - No drain tail, no word fade, no feather (`drip.rs:437`, `experiments.rs:46`).
- **This matters for our lavapipe gate.** Detect software rendering, for example by GPU adapter name or a measured frame cost, and switch to coalesce mode.

### 3.10 Word fade and feather (`experiments.rs`)

| Knob | Default | Range |
|---|---|---|
| `WORD_FADE_S` | **0.18 s** | 0 to 0.36. Clamped to ≤ 0.4 |
| `FEATHER` (bottom-edge soft mask) | **14 pt** | 0 to 48 |
| `shrink` | 240 | |
| `PACER` | Drip | Drip or Off |

- New words between the previous `shown` and the new `shown` fade from 0 to 1 opacity over `word_fade`.
  - The fade applies only when the origin is `Append` and `shown > prefix` (`has_live_ink`).
  - Snapshots never fade.
- **Document fade guard** (`drip.rs` `Document::step`). When a late delimiter forces the split markdown back into one document (`Split → Joined`), the fade for that edit is 0. Otherwise settled blocks would re-fade.
- The idle frame rate for fade-only frames is capped at **30 Hz** (`REVEAL_FPS`, `apps/desktop/src/lib.rs:416`). Scrolling and springs stay at display rate.

## 4. Incremental Markdown (`pc-markdown`, `pc-stream`)

Source: `crates/session-view/src/timeline/stream_prefix.rs`.
- **Split.** Split the source at the **last safe top-level CommonMark blank-line boundary**. The settled prefix is one memoized subtree, keyed by a hash of theme, locale, scale, width, the row key and `(source_id, epoch, split)` when append-proven, or the prefix text otherwise. Only the tail is rebuilt per delta.
- **Minimum prefix.** `MIN_PREFIX_BYTES = 64`, and the source must be at least 66 B to split at all (`:37,144`).
- **Incremental line scanner** (`Cursor`). It keeps byte offsets only and resumes from `pos`.
  - **Never store decisions made while reading an unfinished line**, including table or setext lookahead.
  - It snapshots into scratch when the line is incomplete (`:112-160`).
  - States: `Normal | Unsupported | InFence{ch, len, lang, owner: TopLevel | List | Quote}`.
- **Falls back to single-pass** (the scanner goes `Unsupported` for good) on:
  - indented code blocks
  - link reference definitions anywhere outside fences
  - display math, or any math or Mermaid in the source
  - CommonMark §4.6 HTML blocks
  - active Find hits
  - images in both the prefix and the tail
  - code-block action plugins
  - RTL prose mixed with fences
  - more than 8 distinct fence languages (the checkpoint stops growing)
  - **any table** (once the previous block is a table, splitting stops, because "a table's last cells can still be revealing after a blank line")
  - Sources: `:1-10`, `:143-213`, `:556-580`.
- **Seam.** The tail gets a top margin (`seam_mt`) computed from the previous block kind and the next block kind, so the split render is pixel-identical to the single render.
- **Tail key.** The tail cache key mixes `epoch * 0x9e3779b97f4a7c15 ^ split`, so advancing the split resets the tail cache cleanly (`:627-632`). The prefix key is the source id XORed with a constant tag.
- **Tables while streaming** (`table_fmt/stream_cache.rs:1-26`). An LRU of 4 slots keyed `(doc_key, role: Full | Prefix | Tail | Unkeyed)`.
  - Each slot keeps the source prefix up to the last immutable newline or closed table, plus its edits.
  - Limits: 128 KiB per slot and 256 KiB total.
- **Code highlighting.**
  - In the timeline, the settled-prefix memo key includes `syntax::web_ready_generation()`, so highlighted blocks rebuild once when the highlighter becomes ready.
  - The code viewer does highlighting off-thread (§12).
  - For us: settled fences are highlighted on a background thread and cached by content hash. The live tail fence renders plain or keeps the last result, as PLAN §5.3 says.

## 5. Timeline virtualization and row heights (`pc-app` timeline)

- **Projection** (`timeline/projection.rs:1-34`).
  - A transcript projects into rows **by spans**. A span starts at a user prompt that a turn can't run past, holds at least `SPAN = 1500` messages, and the newest span re-projects only when its row structure changes.
  - Older spans re-project only when a message inside them changes, detected through a stamp.
  - A session's first build projects the newest `FIRST = 300` messages.
  - Inside a long turn, frozen prefix chunks of 64 steps (`turn_cache.rs:24`) are shared as immutable `Rc<[RowSpec]>`. Mutable per-turn `(end, live)` lives separately.
  - A turn chunk freezes when a non-empty, separately placed text part flushes the open tool groups (`turn_cache.rs:1-5`).
  - Hot projections are kept for 32 sessions, 16 at rest. Turn chunks: 64, 4 at rest.
- **Settled-row stamp cache** (`timeline/stamp_cache.rs:1-50`). The virtual list calls the row builder for every mounted row on each delta. Invariant context is hoisted once per frame.
  - Settled historical rows cache `(shape, ver_hash)`, keyed on `transcript_changed_from` bounds. Unchanged rows short-circuit to the memo.
  - Limits: 256 rows per session, 64 at rest, 32 sessions.
  - **Key on the displayed session, never the "active" one.**
- **Overscan** (`timeline/mod.rs:271-279`).
  - `BOTTOM_OVERSCAN = 0.75` viewport heights on each side, with a 0.25-viewport refill edge. This doubles uninterrupted scroll travel between refills while bounding Markdown shaping per refill.
  - `TAIL = 92 pt` of padding under the last row: a 36 pt Working lane, a 14 pt gap, a 32 pt activity pill (44 pt on touch) and a 10 pt composer gap.
  - The **Working lane is part of the turn's tail row**, so it never pushes rows.
- **Height estimates** (`timeline/row_height.rs:20-35`). Cold estimates use conservative per-line floors that are **strictly below** the real typography, so estimates lean low:
  - prose, code and table rows: 18 pt; user lines: 19 pt; user bubble padding: 12 pt
  - a folded user bubble is capped at `SHOW * 19 + 20`
  - `MAX_ESTIMATE = 4096`
  - estimation bails out below a 160 pt column
  - Seeds are **opt-in per row**: prose and settled user prompts get seeded heights. Tool, footer and Working rows use the list's generic estimate until measured.
  - Never key a historical row on the transcript revision or on another tab's disclosure state (`row_height.rs:1-3`).
  - Estimate caches: 2048 rows and 1024 user rows, 128 KiB.
- **Turn tail row** (`timeline/tail.rs:1-10`). There is one tail row per turn, keyed `tail-{turn}`, for the session's whole life.
  - While the turn runs it is the status line. It then **seals in place as the footer (Copy and meta, or Interrupted) at the same height**.
  - A later prompt opens its own tail. A tail never moves across a prompt.

## 6. Scroll (`pc-app` timeline, `pc-ui`)

- **Follow machine** (`crates/session-view/src/follow.rs:20-86`):
  ```
  state: Following | Detached{far} | Anchored{key, far}
  AtEnd(true)                      -> Following            (from any state)
  Following + AtEnd(false)         -> Detached{far:false}
  Following + Far(true)            -> Detached{far:true}
  Detached/Anchored + Far(f)       -> same, far = f
  Following + Disclosure           -> Following, no effect (the end holds; opening grows upward)
  Detached/Anchored + Disclosure{opening,row,header}
                                   -> Anchored{key = opening ? row : header}, Effect::Keep(key)
  ```
  - `Keep` means "hold this element's on-screen y across the commit". Opening keeps the opened row's top. Closing keeps the pressed header.
- **Far.** The view counts as far when more than one viewport height *and* at least **400 pt** up from the end (`jump.rs:38`, measured against the full pane height). Jump to latest shows only when far.
- **Not rebuilding on threshold crossings.** Crossing the threshold moves only the button's animation tracks. The `far` set lives in a separately tracked cell, so crossing it never rebuilds the timeline (`jump.rs:54-76, 441-466`).
- **Jump button motion** (`knobs.rs:66-68, 365-370`).
  - Showing: 0.15 s `cubic(0.2, 0.8, 0.2, 1)`.
  - Hiding: 0.11 s `cubic(0.4, 0, 1, 1)`.
  - It rises 4 pt on enter, with no rise under reduced motion or the software renderer.
  - The rise is split over two layers, so repeated crossings never drift. A crossing mid-move reverses from the current position.
  - The default position is centred above the composer.
  - Pressing it glides to the end, then the view follows again.
- **Composer fade.** The timeline fades over **20 pt** above the composer (`COMPOSER_FADE`) and 16 pt under the header (`TOP_FADE_HEIGHT`).
- **Reading-position restore.**
  - `recall.rs`: a place is `(first row visible under the viewport top, offset)`. It's written from the draw pass at no cost to scrolling.
  - `returning.rs` states:
    - `Idle`
    - `Due{session, row, at, started}`
    - `Waiting{since, started}`
  - The timeline **holds its loading look until the transcript contains the row, then lands the place in the same commit**, so nothing moves after the first frame.
  - If the row is missing, older pages are read on. The wait gives up after `PAGE_WAIT = 1.5 s` with no new page, or `WAIT = 3.0 s` in total, which can't be reset. Giving up means it follows the end.
  - A session that was read at its end has no place and opens at its end (`returning.rs:1-30`).
  - Places persist across restarts.
  - State for closed sessions is bounded (`retain_bounded`).
- **Settle with a held place** (`jump.rs:389-421`). A change landing while the user is scrolled up commits `instant` and re-applies `scroll_key_to(row, at)` in the same commit.
  - "Motion has a cause: the reader, never a change landing."
  - The place is held with 1 pt hysteresis, so repeated holds land on the same pixel.
- **Paging prepend.** History pages prepend with `(prepended, dirty_from)` index shifting (§2), and the anchor is the row key plus its offset.
- **Disclosure keep-on-screen rules** (AGENTS.md, Motion invariants; `disclosure/ops.rs`).
  - When closing at the pinned end, request keep-on-screen **only if the sticky header is actually stuck** at its sticky top. On-screen folds request nothing, so stick-bottom stays pinned.
  - Collapse travel at the pinned end above `FOLD_TRAVEL_CAP = 1000 pt` makes a non-sticky fold snap shut instead of springing (#1795, #1809).
  - **Opening a tall group at the end** (`tail_skip_by`, `ops.rs:282`):
    - Mount only the trailing rows that cover `vh + 64 pt` (`STICK_BUFFER`), using 32 pt per unmeasured row.
    - Rise for `2 * ROW_GROWTH` seconds.
    - Then prepend the withheld rows above in one instant commit (`SettlingTail`).
    - Always keep at least the last row mounted.

## 7. Send flow

Sources: `apps/desktop/src/session/inbox/send.rs`, `crates/session-view/src/composer/mod.rs`, `composer/attachments.rs`.

1. **Client id.** `Prompt.id = message_id()` is generated on the client. "The server's user message takes this id, so it replaces the local copy" (`send.rs:381-383`).
2. **Busy session.** The prompt is admitted to the inbox as `Steer` or `Queue`.
   - **Alt+Enter** always queues first.
   - **Enter** follows the follow-up setting, and **Mod+Enter** does the opposite.
   - With an empty draft, Mod+Enter steers the first queued item.
   - **Shift+Click or Ctrl+Enter** submits without scrolling to the bottom (`InPlace`).
   - With no run in progress, every send behaves like a steer.
   - Prompts still waiting to steer after a stop keep their ordering: a new send waits behind them (`send.rs:687-692`).
3. **Optimistic insert** (`send.rs:590-608`). In the same handler:
   - push `Message::User{id: local}` into the transcript
   - call `land` or `land_in_place`
   - **`composer.clear()`**
   - Before admission, the draft is journaled, so a crash before the outbox commits loses nothing (`send.rs:331-334`).
4. **`land`** (`composer/mod.rs:306-343`).
   - **Not at the end:** with smooth scroll, glide to the end (`scroll_to`); otherwise set `at_end` and jump.
   - **Not smooth (reduced motion or the setting is off):** commit instant. But if a scroll glide is running, commit animated, because an instant commit would cancel the glide.
   - **Smooth:** commit animated with the `SLIDE` spring (0.36 s, no bounce) and follow the edge.
   - **The shared-element flight runs only if** the view is at the end **and** `can_launch_prompt` (at the end, with no activity lane showing).
   - Flights use unclipped layers, from the source element `"prompt"` (the editor) to `u-{local}/bubble`.
5. **Flight gating** (`attachments.rs:444-500`).
   - Non-image attachment chips and path references fly to their slots in the bubble.
   - Image attachments start their own launch fade.
   - **Working gate.** When a real flight exists, the turn's "Working" status is held behind it (`launch_gated`). After the first flight frame, `reveal_when_clear` polls the drawn rectangles each frame: Working is released only once `bubble.bottom + 4 <= status.top`. This stops the status line overlapping the flying bubble.
6. **Steer while scrolled up** (`land_steer`, `:244-300`). If the view isn't at the end and the prompt is plain single-line text:
   - glide to the end with **`Spring(0.225, 0)`**
   - launch a rising flight with a 106 pt rise, but only when there is horizontal travel and the previous bubble is at most 72% of that travel
   - skip the flight for RTL text, or if it would cross the Jump button
7. **Server confirmation.** Echoes reconcile by id, or by twin text (§2).
8. **Arrivals** (`arrivals.rs`). Prompts that land below what the user had seen (from another client, or a delivered steer) *glow*. Rows from a first load land in place, settled, and history never glows.
   - The glow curve, from `knobs.rs:324`:
     - rise: cubic ease-out over `GLOW_RISE = 0.07 s`
     - then `0.78 * 0.5^(d/0.11) + 0.22 * 0.5^(d/0.2)`
     - multiplied by a smoothstep fade-out between 0.7 s and `GLOW_LENGTH = 0.9 s`
   - States: `Idle | Tracking{session, growing: id → t0, landing: Moving | Settling}`.

## 8. Session switching

- **Rule: 0 ms visible switch.** Never debounce visible tab switching, on a single tap or on held-key repeats. Never evict open tabs into loading spinners: pack and deduplicate instead (AGENTS.md "Memory & performance"; `docs/memory-and-performance.md:66-76`).
- **Open modes** (`apps/desktop/src/session/meta/open.rs:8-60`).
  - `Immediate` defers non-visual background fan-out to the tick *after* the switched frame presents (wake after 0).
  - `RapidRepeat` (held keys) switches route and timeline immediately but coalesces invisible HTTP and RPC side effects until **100 ms** (`ROUTE_SIDE_EFFECTS_DELAY_SECS`) after the last repeat. It also cancels abandoned foreground fetches.
- **Commit kind.** `OpenCommit::Settle` for switches lands every in-flight motion. `KeepMotion` is only used when the first send from a draft creates the session, because the echo is still flying.
- **Resident session:** paints in the same commit.
  - **Non-resident session:** the previous page is *held*. The `Opening{id, from}` machine keeps the old route until the first page can paint.
  - A loading state shows only if the page takes longer than `HOLD = 150 ms`, so a fast page never shows a loading frame (`machines/pages.rs:36`).
  - The first page is 12 messages, and the first history read happens 50 ms later.
  - Tab hover prefetches the session with a 120 ms debounce.
- **Reconnect order.** The active tab reconnects first, and background tabs are staggered.

## 9. Motion catalogue

| What | Value | Where |
|---|---|---|
| Layout slide, status-word and digit roll | `Spring(0.36, 0)`. Width runs at 0.78×, about 0.28 s | `crates/opencode-ui/src/roll.rs:14-19` |
| Roll word fade pad / trailing edge ramp | 8 pt / 12 pt | `roll.rs:27,31` |
| Clause enter hold / heading stagger / separator swap | 0.07 / 0.03 / 0.12 s | `roll.rs:35-41` |
| Row growth (rows growing in, finished content opening) | `Spring(0.32, 0)` | `knobs.rs:62` |
| Turn tail (Working → actions) | `Spring(0.34, 0)` | `knobs.rs:64` |
| Tool group fold | `Spring(0.20, 0)`, range 0.08 to 0.5. 24 pt feather on the moving edge | `disclosure.rs:30-34` |
| Shut keeps the body mounted for | `2 × FOLD_SPEED` (0.40 s) | `disclosure.rs:370` |
| Staged tall open rise | `2 × ROW_GROWTH` (0.64 s) | `disclosure.rs:377` |
| Thought fold fallback deadline | `4 × max(fold, 0.32 × sqrt(max(vh, 900) / 300))`, or 0 under reduced motion or software | `disclosure/ops.rs:477` |
| Working fades | out 0.09 s (exit easing), in 0.14 s (ease-out), handoff delay 0.09 s, 230 ms total | `working/fade.rs:1-22` |
| Copy handoff stall fallback | 0.28 s with no size change | `working/handoff.rs:12` |
| Status settle / dwell | 0.25 s / 0.5 s | `knobs.rs:284-286`, `working/steady.rs` |
| Working sweep | 145 pt/s, 140 pt band, intensity 0.85, softness 1, 0 pause. Waiting: 190 pt/s. Sheen runs at the 30 fps icon rate | `knobs.rs:261-280`, `working/sweep.rs:85-87` |
| Jump to latest | in 0.15 s `cubic(.2,.8,.2,1)`, out 0.11 s `cubic(.4,0,1,1)`, rise 4 pt | `knobs.rs:66-68,365` |
| Steer glide to end | `Spring(0.225, 0)` | `composer/mod.rs:284` |
| Send/Stop glyph swap | in `Spring(0.2)`, out `Spring(0.14)` | `composer/mod.rs:386` |
| Dialog | scale 0.96, in `Spring(0.2)`, out `Spring(0.15)` | `opencode-ui/src/dialog.rs:77` |
| Toast | enter `Spring(0.3)`, exit `Spring(0.25)` | `opencode-ui/src/toast/view.rs:32` |
| Image viewer flight | `Spring(0.20)` | `knobs.rs:70` |
| Attachment chip move | 0.35 s `cubic(.65,0,.35,1)` | `composer/attachments/chips.rs:320` |
| Compaction | op 0.36 s ease-out; out 0.2 s `cubic(.4,0,1,1)`; in 0.28 s `cubic(.2,.8,.2,1)` after a 0.08 s delay | `compaction.rs:490-554` |
| Arrival glow | §7 | `knobs.rs:56-60,324` |
| Word fade / feather | 0.18 s / 14 pt | `experiments.rs:12-17` |

- **Disclosure states** (`disclosure.rs:53-75`):
  - `Open`
  - `Opening{until}` (a thought fold)
  - `OpeningTail{session, until, skip, end}`
  - `SettlingTail{end}`
  - `Shut`
  - `Shutting{until, default_open, skip, end}`
- An untoggled disclosure isn't stored and follows its default.
- Events: `Open`, `OpenFold`, `SettleOpen`, `OpenTail`, `Shut`, `Fold`, `Forget`, `Tick{now}`.
- Effects: `WakeAt`, `StartTail`, `SettleTail`, `ClearTail`.
- **Folding is done by clipping, not painting.** The row's height springs while its clip reveals or hides the body, so a tall block never wipes a mask down the timeline. Body content mounts with **no** transition (`disclosure.rs:1-12, 364`).
- Springs run only when the smooth timeline is on, motion isn't reduced, the renderer isn't software, and the fold-motion knob isn't set to Instant (`ops.rs:204`).
- **motion-check guardrail** (`scripts/guardrails/motion-check.mjs:1-20`). These rules are about zero drift and no first-frame snap:
  1. Zero-height collapse wrappers must lay out along the main axis (`col`), or children cross-stretch on the first frame.
  2. Animated growth combined with virtual rows needs whole-point row stacking, to avoid sub-pixel drift.
  3. A rolling-text drum inside a 28 pt trigger uses a 6 pt vertical pad (16 + 2×6 = 28), and headers have no negative top margins.
  4. Every sticky header has an **opaque fill**.
  5. Disclosure parents have no `gap`, and `if open` branches must not change header or wrapper padding or margins. Overhang trims live inside the body slot, so sibling spacing stays constant across Open, Shutting and Shut.
- **Port these as review rules,** or as a clippy-style lint script, for `pc-ui`.

## 10. Idle and frame policy

- **Frame caps** (`apps/desktop/src/lib.rs:410-422`).
  - `AMBIENT_FPS = 60`: unsteered background motion, such as a long streaming reply or a loader, in a focused window. Live input and focus gain lift the rate to the full display rate immediately.
  - `REVEAL_FPS = 30` for frames that are only fading words.
  - `UNFOCUSED_FPS = 30` for visible unfocused windows.
  - 15 fps for unfocused settings windows.
  - Ambient decorative loops (sheens, icon spinners) are capped at 30 fps.
  - **Never throttled:** interactive spinners, scroll, drag, and springs (AGENTS.md).
- **Zero work at rest.**
  - Timers are keyed one-shot wakes, never intervals.
  - The 1 Hz clock is demand-driven (`SecondClock`). It publishes only while a visible region reads whole seconds (`features/tick-cadence/src/second_clock.rs`).
  - Window placement comes from an OS callback, never a poll.
- **Tick cadence** (`features/tick-cadence`).
  - A four-phase tick: Ingest → Derive → React → Persist (`apps/desktop/src/tick.rs`).
  - Poll modes: `Full | Quiet | Drag | SameFrame`.
  - 34 `SKIP_*` bits mark systems that skip on quiet frames (`skip_flags.rs`).
  - Quiet animation frames run a full poll at most every 80 ms (`QUIET_FULL_INTERVAL_SECS`).
  - Parked servers are polled at 10 Hz.
  - Same-frame follow-ups flush after 16 ms.
  - `QUIET_DYNAMIC_CLEAR_MASK`: if an earlier stage changed state (for example, an SSE event arrived mid-scroll), the UI-coupled systems (timeline, line reveal, panels and so on) run in **the same tick**. Only housekeeping stays throttled.
  - A fast exit before any work requires that every skip bit is set, and **fails closed** for unknown systems.
- **For GPUI:**
  - Drive the drain from an executor wake when the queue goes non-empty, never from a timer.
  - Request animation frames only while a spring or pacer is active.
  - Cap ambient work by scheduling the next frame with a `Timer` instead of `request_animation_frame` when the window is unfocused or the work is decorative.

## 11. Tool rendering and status line

- **Phases** (`crates/session-view/src/tools/mod.rs:183-232`, `tools/chrome.rs:28-45`):
  - `Pending` (the model is still writing the call; only while live)
  - `Running` (only while live)
  - `Stopped` (pending or running when the turn ended, so it never finished)
  - `Completed`
  - `Errored`
  - `busy` means Pending or Running, and a busy row's title shimmers.
  - Fold state is `Collapsed | Expanded`, plus `shutting` (the body stays mounted under the clip until the fold lands).
- **Defaults.**
  - Shell rows are open by default when the "Timeline detail" setting expands shells.
  - A failed script report is open by default, and so is a failure in a hidden category.
  - Error cards stay **shut** until pressed.
  - Only shell and execute rows can be opened while running (`allowOpenWhilePending`).
- **Elapsed time:** "3s", "1m 5s", "1h 2m" (`turns/mod.rs:755`).
  - A subagent timer snaps on each whole second.
  - Activity labels roll digits through an odometer and hold a settle grace before reverting to static text, so a roll is never cut off mid-way (`turns/label_settle.rs`).
- **Steady status line** (`working/steady.rs:1-60`). Real runs flip Thinking ↔ Working within 3 to 30 ms, about 20 times an hour. So a new activity shows only after it has held steady for **0.25 s**, and a shown one stays at least **0.5 s**. States: `Idle | Showing{shown, since} | Settling{shown, next, first}`.
  - Things that show immediately: anything waiting on the user, "Preparing", "Retrying", and Thinking when it's a separate row.
- **Turn-end handoff.** Working fades out over 90 ms, then Copy, Interrupted and Sources fade in over 140 ms. Copy waits for the owning reply row to finish draining (§3.6), with a 0.28 s stall fallback.

## 12. Code, diff viewer and terminal

- **Code view** (`crates/opencode-code-view`).
  - Virtualized, with incremental syntax sessions in **128-line chunks**, so 50,000-line files stay smooth at 120 Hz.
  - Bands of 18 lines (`prepared.rs` `BAND_LINES`).
  - Unchanged prefix and suffix line identities survive edits, so shifted rows keep their memos.
  - Highlighting budgets:
    - The UI thread opens sources of at most 16 KiB synchronously, and catches up at most 256 lines or 16 KiB in the viewport.
    - Everything else goes to a background worker in 512-line or 256 KiB slices.
    - Prewarm runs 8192 lines or 2 MiB.
    - The pool holds 16 sessions and 12 MiB, sweeping at 1.5 MiB.
    - A queue of at most 8 jobs. Viewport scroll preempts background drains on the next pop.
  - Pending lines render plain or keep their previous spans (`highlight/mod.rs:1-9`, `highlight/worker.rs:20-50`, `highlight/pool.rs:18-30`).
  - Clipped paths fade with `.truncate_fade()` instead of "…", and hovers are instant.
- **Terminal** (`crates/terminal`). Uses `libghostty-vt` v1.4.0 with an off-main-thread PTY worker.
  - **Publish machine** (`publish.rs:1-60`). The worker extracts a snapshot **only after the UI has read the previous one**, so it extracts at most once per drawn frame. A hidden terminal costs one extraction and then nothing. The emulator keeps consuming bytes.
    - Slot states: `READ | UNREAD | WANTED`.
    - Under pressure (unread lag above 18 ms, exiting below 12 ms; samples over 250 ms ignored), visual snapshots coalesce into a 16 to 33 ms window. Input stays immediate.
    - The foreground echo window after keyboard input is 150 ms.
    - Synchronized-output (`?2026`) holds time out after 1 s.
  - **Row cache** keyed by `RowId`: 256 rows while scrolled into history, 64 while pinned. Scratch buffers are capped (`render_extract.rs`).
  - Hidden PTYs detach after 90 s idle. The active workspace plus 4 most-recently-used ones stay mounted.
  - For `alacritty_terminal`, port the same read/unread handshake and the row cache.

## 13. Memory and performance targets

- **Memory.** At most **200 MB** private memory when active and about **100 MB** idle.
  - Measure Linux `RssAnon` (never `VmRSS`) and Windows `Private WS`.
  - Allocators: Windows uses the System allocator (SegmentHeap). Linux uses patched mimalloc, because glibc `malloc_trim` pauses broke 180 Hz frames (AGENTS.md; `docs/memory-and-performance.md`).
- **Caches.** Every cache has a byte cap, eviction both while active and at rest, shrink hysteresis, and a row in a breakdown export. Hot structs carry compile-time `size_of` asserts.
  - Evicted buffers are dropped on a background thread (`bg-drop`), never on the UI thread.
- **Benches** (`perf/`, using the Strobe harness).
  - `streaming.bench.ts`: a deterministic **50 KB** reply (Markdown, fences, GFM tables, reasoning) plus usage and subagent updates, from a mock server in a separate process so its CPU is excluded.
    - Primary metric: `ui.cpu`.
    - Secondary: `frames.dropped.pct`, `frames.interval.p95`, `memory.app.host`, `cpu.wakes`, `cpu.work`.
  - `interactions*.bench.ts`: `interaction.p95`, `frame_p95_ms`, and frames over the 8.3 ms budget.
  - `launch.bench.ts`: the primary is `launch.first_frame`. Profiles range from small (12 sessions) to big (4800 sessions, a 10k-message session open).
  - Tab-switch benches are kept as JSONL before/after files.
  - **Pre-release gate:** any `worse` series blocks the release, and inconclusive results are re-run.
  - Benches are never run on shared CI runners.
- **Story pacing presets** (`apps/desktop/src/session/events/stream/pace.rs`).
  - Steady at 3.3 words/s.
  - `Burst`: 6 words per 60 Hz frame.
  - `Bursty`: runs of 4 to 12 words 12 ms apart, with 0.1 to 0.9 s pauses.
  - Reuse these as `tools/bench` and replay fixtures.

## 14. Top 25 rules to keep in mind

1. **The reveal cursor never runs ahead of arrived bytes and never moves backwards.** The text shrinking or being replaced is the only thing that resets it.
2. **Key the pacer, the prefix cache and the table cache on an append-proof epoch.** Any non-append mutation gets a fresh epoch. Never reuse a cursor because ids match.
3. **Don't pace a first chunk over 256 B, a snapshot, a reopened session, reduced motion, or software rendering.** Show the text immediately. On software, cap updates at 30 Hz with no fade.
4. **Drain over 90 ms at turn end, and snap-drain after a 0.25 s main-thread stall.** Hold "Working → Copy" until the last word lands.
5. **Snap to word boundaries (16 B lookback).** Drop bare block markers and partial table rows (under 280 B, released after 0.18 s quiet). Inline delimiters are the Markdown renderer's job.
6. **Sleep until the next visible word boundary,** found by bisection, capped at 0.12 s. Notify views only when `shown` changes.
7. **Pace only the visible, displayed session that isn't scrolled far up.** Everything else settles instantly.
8. **Coalesce deltas per part and replace cumulative tool updates.** Never cross a same-session barrier. Scan at most 64 queued entries.
9. **Drain at most 800 µs or 16 events per frame (4 ms or 256 offscreen),** always at least one item, and wake the next frame when work remains.
10. **Reconnect timings.** 2 s connect timeout, 1 s retry (150 ms on loopback), 45 s idle teardown, 5 s → 15 s → 30 s → 60 s for auth failures, exponential with a 30 s cap for 429 and 5xx. Show "disconnected" only after 2 s.
11. **On wake from sleep (wall clock jumped over 5 s vs monotonic), discard the backlog and resync** rather than replaying. Verify streams with a 1 s probe and a 20 s heard-recently window on both clocks.
12. **Track the earliest dirty message index,** plus a summary version that ignores text deltas. Re-project only from there. Never hash whole stores per token.
13. **Split streaming Markdown at the last safe blank-line boundary** (prefix at least 64 B). Memoize the prefix. Fall back to single-pass for tables, math, HTML blocks, reference definitions and indented code.
14. **Virtualize with 0.75 viewports of overscan per side** and conservative low height estimates. The Working lane lives inside the turn's tail row. The tail seals in place as the footer.
15. **Follow machine:** `Following | Detached{far} | Anchored{key}`. Reaching the end always resumes following. "Far" means more than one viewport and more than 400 pt.
16. **A change landing while the user is scrolled up commits instantly and re-pins the reading place in the same frame.** Motion is caused only by the reader.
17. **Restore reading position by row key and offset.** Keep the loading look until the row exists, then land it in one commit. Give up after 1.5 s with no new page, or 3 s in total.
18. **A disclosure while following holds nothing. While detached, keep the opened row's top, or the pressed header when closing.** Request keep-on-screen only for headers that are actually stuck.
19. **Folds spring the row height under a clip (0.20 s) and keep the body mounted for 2× that.** Bodies mount with no transition. Tall opens at the end mount only one viewport plus 64 pt.
20. **Send:** client id, optimistic insert, composer clear and land all happen in one frame. Fly the editor text into the bubble only when the view is at the end. Gate "Working" until the bubble clears it by 4 pt.
21. **While busy:** Enter follows the steer or queue preference, Mod+Enter does the opposite, Alt+Enter queues first, Shift+Click sends in place. Journal the draft before handing it off.
22. **0 ms visible session switch, no debounce.** Coalesce only invisible fan-out (100 ms after held repeats). Keep the old page up to 150 ms before showing a loading state. Land motion on switch.
23. **No work at rest:** keyed one-shot timers only, a demand-driven 1 Hz clock, 60 fps ambient, 30 fps for fade-only, unfocused and decorative frames. Never throttle input, scroll, drag or springs.
24. **Disclosure layout invariants:** main-axis collapse wrappers, whole-point row stacking, opaque sticky headers, no gaps or padding changes between open and closed states.
25. **Every cache has a byte cap, active and rest eviction, and a memory-breakdown row. Drop large buffers off the UI thread.** Measure `RssAnon` and `Private WS` against the 200 MB target.
