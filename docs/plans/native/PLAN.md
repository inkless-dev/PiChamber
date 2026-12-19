# PiChamber Native: plan

A native desktop client for PiChamber, built in Rust on GPUI. It must look exactly like today's PiChamber. Streaming, sending, scrolling and transitions must be as smooth as OpenCode (Rune). The existing Node server (`packages/web`) stays as the backend.

Background research: [`docs/research/native-client.md`](../../research/native-client.md). Running log: [`PROGRESS.md`](PROGRESS.md).

## 1. Scope

**In scope**
- Full parity with the Electron desktop app on **Linux and Windows**.
- The app launches a bundled local `pichamber serve`, or connects to a remote server.
- Remote connections authenticate with a password or by pairing.

**Out of scope**
- **macOS:** the code stays portable, but there's no CI, packaging or verification.
- **Browser and phone UIs:** these stay React, served by `pichamber serve` and the Capacitor app.
- **Server changes:** none, except small additive endpoints when a native feature can't work without one. Each one is listed in §9 and kept upstreamable.

**Definition of done for a screen**
1. It matches the React screen in a visual diff (§6.2).
2. It meets the smoothness budgets (§6.3).
3. It has behaviour parity with the React screen, including keyboard shortcuts.
4. Its error, empty and loading states are covered.
5. It's listed as done in `PROGRESS.md`.

## 2. Stack

| Concern | Choice |
| --- | --- |
| UI framework | `gpui` + `gpui_platform` **0.3.0** (crates.io, Apache-2.0); features `font-kit`, `x11`, `wayland` |
| Components | `gpui-component` **1.0** (Apache-2.0): list/virtual list, input/editor, text (Markdown), highlighter (syntect/tree-sitter), diff, dock, dialog, popover, menu, sidebar, table, tabs, tooltip, notification, webview (`gpui-webview`, wry) |
| HTTP | `reqwest` (rustls, blocking) on GPUI's background executor |
| SSE | Hand-rolled line framer on a dedicated reader thread per server |
| WebSocket | `tungstenite` (terminal, STT, server browser) |
| JSON | `serde`, `serde_json`, with borrowed fast-path structs for hot delta events |
| Markdown | `pulldown-cmark` (GFM tables, task lists, strikethrough) feeding our own block renderer; see §5.3 |
| Code highlight | syntect, via gpui-component's highlighter, with themes derived from PiChamber's syntax tokens |
| Terminal | `alacritty_terminal` for VT state, plus our own GPUI grid renderer |
| Diff | gpui-component `Diff` ("inspired by Diffs from Pierre", the library PiChamber's React UI uses), fed patches generated with `similar` (histogram diff). Word-level highlights only for small equal-line hunks. Extend or replace it if parity fails. |
| Secrets | `keyring` crate (Windows Credential Manager, Linux Secret Service) |
| Toolchain | Rust 1.100.0 (GPUI's pin) |

Pin exact versions in `native/Cargo.lock`. Upgrade GPUI and gpui-component only together, at a stage boundary.

## 3. Repository layout

```
native/
  Cargo.toml                 workspace
  crates/
    pc-protocol/   wire types mirroring packages/ui/src/lib/pi/protocol.ts + types.ts (serde)
    pc-client/     server discovery/launch, auth, HTTP, SSE reader, WS, reconnect state machine
    pc-sync/       event reducer, epoch/sequence cursors, resync, transcript store, outbox/receipts,
                   eviction, catalog; pure and fully unit-tested
    pc-stream/     per-frame ingest budget, delta coalescing, reveal pacer, incremental Markdown blocks
    pc-theme/      theme JSON loader + port of cssGenerator/inkStates/contrast into a typed Tokens struct
    pc-ui/         PiChamber design system on GPUI: buttons, inputs, menus, dialogs, icons, motion helpers
    pc-markdown/   Markdown -> styled blocks, code blocks, tables, ANSI text
    pc-terminal/   VT core + renderer (terminal panel and extension custom() frames)
    pc-app/        the binary: shell, layout, screens, feature modules
  tools/
    fixtures/      recorded SSE streams + REST responses (JSON) used by tests and replay mode
    parity/        screenshot capture + pixel diff (Node + Playwright for React, xwd for native)
    bench/         streaming/scroll/switch benchmarks, frame-time collection
```

Each crate has a `README.md` covering its purpose, its invariants, and which TypeScript files it mirrors. Keep files under about 600 lines.

## 4. Architecture

### 4.1 Threads and data flow
```
[SSE reader thread] --parse--> typed events --> lock-free queue --> UI thread (per-frame drain)
[HTTP worker pool]  --------> replies -------> same queue
UI thread: drain(budget) -> pc-sync reducer -> transcript store (versioned) -> views notify -> paint
```
- JSON parsing and delta merging run off the UI thread.
- The UI thread drains at most **800 µs or 16 events per frame**, or **4 ms or 256** when the timeline is offscreen. It always drains at least one item, and requests another frame while work remains. These are OpenCode's `stream_slice.rs` values.
- Adjacent text and thinking deltas for the same part are coalesced in the queue, which stops at barrier events. Tool updates keep only the newest cumulative snapshot. These mirror `stream-cadence.ts` and OpenCode's `hub/coalesce.rs`.
- Every store mutation bumps a per-session version and records the **earliest dirty message index**. Views re-project only from that index.

### 4.2 State
- One `AppState` GPUI entity owns the cross-cutting state: servers, catalog, the selected session and settings.
- Each session gets its own `SessionModel` entity, so a token in session B never re-renders session A. This mirrors PiChamber's topic-scoped notifications.
- View-local state (scroll, disclosure open/closed, hover) lives in view entities keyed by stable IDs, and survives session switches.

### 4.3 Server lifecycle
- **Local mode**
  - Spawn the bundled Node runtime with `packages/web/bin/cli.js serve --foreground --port <free> --quiet` and a private run directory. The CLI rejects `--port 0`, so the client picks a free loopback port and reads the CLI token from `<data>/run/pichamber-<port>.json`.
  - Read the run file for the port and the local CLI token, then connect over loopback.
  - Supervise and restart it with backoff. On quit, stop it cleanly.
- **Remote mode**
  - Probe `/health`, `/api/version` and `/auth/session`.
  - Log in with a password (`issueClientToken`) or a pairing redeem.
  - Keep the `oc_client_` token in the OS keychain.
- **WebSockets:** mint a URL token before each connection and send the server's own `Origin`.
- **Electron in-process hooks we lose:** notifications are derived client-side from `session.lifecycle` and `session.error`, and window focus is known locally.

## 5. Smoothness design

These are the OpenCode techniques we're porting. Source paths are in `docs/research/native-client.md`.

### 5.1 Zero work at rest
- No timers run while idle. Animation frames are requested only while a spring or reveal is active.
- **Gate:** an idle window must draw 0 frames per second and use under 1% CPU.

### 5.2 Streaming text pacing
Port OpenCode's "Causal Adaptive Drip" (`session-view/src/line_reveal.rs` + `drip.rs`):
- The reveal cursor follows the bytes that have arrived. It never runs ahead of them.
- It moves at a rate adapted to the arrival rate, aiming for the display's refresh rate.
- It snaps to Markdown-safe word boundaries, so a half-written `**`, `` ` ``, link or list marker never flashes.
- When a stall exceeds 0.25 s it snaps straight to what has arrived.
- When the message ends it drains over about 90 ms.
- Each new word fades in over about 0.18 s.

Two things in the experience are tuning knobs (§8): whether PiChamber's current behaviour of no pacing is kept as an option, and the exact fade timing.

### 5.3 Incremental Markdown
- Split each message at the last safe top-level block boundary. Settled blocks are parsed, laid out and cached by `(message, block index, content hash, width, theme)`.
- Each delta re-parses only the live tail block.
- Code blocks render plain while streaming and are highlighted on a background thread when they settle. This is the same rule as today's Shiki-on-settle.
- Tables stream with a small cache of finished rows.

### 5.4 Long transcripts
- Use a virtualized list with measured heights cached per row and estimated heights for rows that haven't been measured.
- Older pages load with `?before=` paging, keeping the viewport anchored by row key and offset.
- Scrolling follows an explicit state machine with three states:
  - **Following:** stuck to the bottom.
  - **Detached:** the user scrolled up, and a "jump to latest" pill appears.
  - **Anchored:** a disclosure toggle keeps its header in place.
- Restore each session's reading position by row key.

### 5.5 Send and switch
- **Send**
  - Insert the user message optimistically with a client UUID, and clear the composer in the same frame.
  - If the view is at the bottom, animate the composer text up into the new bubble as a shared-element flight, reusing PiChamber's motion feel. Otherwise glide to the bottom.
  - POST in the background, keep an outbox, and recover from a lost reply with `send-receipt`.
- **Switch**
  - Switching to a resident session is instant: it paints in the next frame with no debounce.
  - A non-resident session keeps the old timeline visible until the new one hydrates, then crossfades.

### 5.6 Motion vocabulary
Take PiChamber's existing durations and easings from its CSS and `motion` usage so the feel stays PiChamber's. Implement them as springs and tweens in `pc-ui::motion`:
- critically damped about 0.30 s for layout moves
- 0.20 s for disclosure folds
- 0.15/0.12 s fades

## 5a. Implementation rules

These are distilled from [`reference/opencode.md`](reference/opencode.md) (MIT source, with exact constants) and [`reference/zed.md`](reference/zed.md) (GPL, behaviour notes only). Read the reference sections before building the matching ticket. Every rule here is binding unless a measurement shows it is wrong; if one is overturned, record why in `PROGRESS.md`.

**Rendering and state (GPUI)**
1. **Idle draws zero frames.** No repeating timers. Animation frames run only while something moves. Clocks are demand-driven: a 1 Hz tick exists only while an elapsed-time label is visible.
2. **`notify` re-renders the whole window except clean `.cached(style)` views.** Every heavy fixed-size region gets its own entity and is cached: sidebar, header, context panel, terminal, git panel, composer chrome. Rows with intrinsic height are never cached views.
3. **Each session has its own model entity.** Views subscribe only to their session. Per-row UI state (open or shut, scroll positions) lives in a separate view-state entity keyed by stable IDs, so it survives switches and re-projection.
4. **Background threads reach the UI only through channels.** These are drained by the per-frame budget (§4.1). Debounce by replacing a stored `Task`.
5. **Track the earliest dirty message index**, plus a summary version that ignores text deltas. Re-project from there only. In the list, use `splice` for inserts and removes and `remeasure_items` for the growing row; never `reset` while streaming.
6. **Keep text runs stable while streaming.** Apply highlights when a block settles, not on each delta. Hold the shaped lines of settled blocks, because GPUI's line-layout cache only lives two frames.
7. **Off-thread work has one job in flight per target, plus a dirty flag.** Render the last completed result and never block a frame on parsing or highlighting.

**Ingest**

8. **Coalescing.** Merge text and thinking deltas per part, and replace tool updates with the newest cumulative snapshot. Never merge across a same-session barrier (start, end or lifecycle events), and scan at most the last 64 queued entries.
9. **Reconnect.** 2 s connect timeout. Retry after 1 s, or 150 ms on loopback. Auth failures back off 5 → 15 → 30 → 60 s. 429 and 5xx back off exponentially with a 30 s cap. Show "disconnected" only after 2 s.
10. **Wake from sleep.** If wall-clock time jumped more than 5 s relative to the monotonic clock, discard the backlog and resync instead of replaying. This sits on top of PiChamber's own epoch and cursor rules.

**Streaming reveal (pacer)**

11. **The reveal cursor never runs ahead of the bytes that have arrived, and never moves backwards.** Only a non-append change resets it, and that change also gets a new append epoch. Key the pacer and Markdown caches on that epoch, never on message ID alone.
12. **Show immediately, without pacing,** in these cases: a first chunk over 256 B, a snapshot or resync, a reopened session, reduced motion, an offscreen or hidden session, and a reader scrolled far up. Pace only the visible session.
13. **Snap the cursor to word boundaries** (16 B lookback). Hide bare block markers and partial table rows, which are released after 0.18 s of quiet. Between boundaries, sleep until the next visible word (capped at 0.12 s), and notify only when the shown length changes.
14. **At the end of a turn, drain over 90 ms. After a 0.25 s main-thread stall, snap.** Keep the "Working" state until the last word lands.
15. **Software renderers cap reveal updates at 30 Hz with no fade.** Our dev box is software-only, so add a `--force-hw-motion` flag. Benchmarks and parity captures must exercise the hardware path too.

**Markdown**

16. **Split a streaming message at the last safe blank-line boundary** (prefix of at least 64 B). The settled prefix is cached; only the tail re-parses. Tables, display math, HTML blocks, reference definitions and indented code fall back to a full parse.
17. **Code blocks render plain while streaming** and highlight off-thread on settle. Keep heights provisional (`set_item_measurement_readiness`) until the highlight lands, so the row doesn't jump.

**Timeline and scroll**

18. **`ListState` in follow-tail mode, with about 0.75 viewports of overscan on each side.** Height estimates are conservative (low). The Working and typing indicator is part of the last row, so follow-tail includes it.
19. **The follow machine has three states: `Following`, `Detached { far }` and `Anchored { key }`.** Reaching the end always resumes following. "Far" means more than one viewport and more than 400 pt.
20. **Changes that land while the user is scrolled up commit instantly and re-pin the reading position in the same frame.** Only the reader causes motion. Call `pause_following_tail()` before any expansion the user starts, and defer state changes inside scroll handlers (`cx.defer`).
21. **Restore reading position by row key plus offset.** Keep the loading look until the row exists, then land it in one commit. Give up after 1.5 s without a new page, or 3 s in total.
22. **Disclosures.** Spring the row height under a clip (0.20 s), and keep the body mounted for twice that after closing. While detached, keep the opened row's top, or the pressed header when closing, in place. The layout must not shift between states: no gap or padding changes, and sticky headers are opaque.

**Send and switch**

23. **Send happens in one frame:** client ID, optimistic insert, composer clear and land. The composer-to-bubble flight runs only when the view is at the end, built as a root overlay with keyed springs. The "Working" state appears only once the bubble is 4 pt clear. Journal the draft before handing it off.
24. **Switching sessions takes 0 ms, with no debounce.** Coalesce only the invisible side effects, at 100 ms after held-key repeats. Keep the old page for up to 150 ms before showing a loading state.

**Budgets**

25. **Every cache has a byte cap and eviction**, and large buffers are dropped off the UI thread. Hold to §6.3, and measure memory as `RssAnon` on Linux and Private Working Set on Windows.

**Things we build ourselves** (no GPUI or gpui-component equivalent): the composer-to-bubble flight, the word-fade reveal and feathered bottom edge, the follow machine, append-epoch tracking, and the pacer. gpui-component provides `MessageScroller` (jump-to-latest and prepend anchoring), `MotionReveal` (height reveal), `Presence` (exit fades) and `with_spring`. Use these as building blocks where they fit, after checking each against the 1.0.0 crate at N0.1.

## 6. Verification

### 6.1 Correctness
- **Port the TypeScript tests** for `event-reducer`, `text-delta`, `stream-cadence`, `reconnect`, `transport`, the sync catalog, eviction and tombstones into `pc-sync`/`pc-stream` Rust tests, with the same fixtures.
- **Contract fixtures.** Run the real `pichamber serve` with Pi's `fauxProvider` (as `scripts/screenshots.mjs` does) and record real SSE and REST traffic into `tools/fixtures/`. Tests replay those recordings, so the wire format is checked against the real server.
- **Fault injection** against a live server:
  - kill and restart the daemon mid-stream (epoch change)
  - drop the SSE connection
  - delay responses
  - revoke the token
  
  In each case, assert that no message is lost, nothing is duplicated, and no session is stuck busy.

### 6.2 Visual parity
- **React reference:** run `scripts/screenshots.mjs`-style demo data and capture each screen at fixed sizes (1280×800 and 1600×1000) in two themes (default dark and default light).
- **Native capture:** load the same data in the native app (replay mode), size the window the same, and capture with `xwd` on display `:0`.
- **Compare:** a per-screen pixel diff with a heatmap. The threshold is a mean ΔE under about 2, plus manual review of any hot region. Fonts must match exactly. PiChamber uses system font stacks, so the native client resolves the same CSS stacks on each platform (fontconfig on Linux; Segoe UI, Cascadia Mono and Consolas on Windows) rather than bundling fonts. The diff uses luminance because Chrome renders grayscale anti-aliasing and GPUI renders sub-pixel.

### 6.3 Smoothness budgets
These are measured on Linux software rendering here. The release gate is a re-check on the user's hardware.

| Metric | Budget |
| --- | --- |
| UI-thread CPU per frame while streaming a 50 KB reply | p95 < 4 ms (hardware), tracked as a trend under lavapipe |
| Dropped frames during streaming and scrolling | 0 at 60 Hz on hardware |
| Send keypress to bubble visible | next frame |
| Switch to a resident session | next frame |
| Idle | 0 fps, under 1% CPU |
| Memory, idle with 10 sessions | under 200 MB (app only, excluding the server) |
| Cold start to first frame | under 400 ms (excluding server boot) |

`tools/bench` drives scripted runs with `fauxProvider` streams, logs per-frame timings, and fails CI on regressions above 20%.

### 6.3a Replay mode
`pc-app --replay <fixture>` plays a recorded session with its original timings and needs no server. It's used for parity captures, benchmarks and motion tuning.

### 6.4 Check cadence and CI

Checks are tiered so that work never waits on them.

| When | What | Where | Blocks work? |
| --- | --- | --- | --- |
| Every edit loop | `cargo check` on the touched crates | local | yes, seconds |
| Every commit | `cargo fmt`, `clippy` on the touched crates, unit tests of the touched crates | local | yes, under about a minute |
| Every push | nothing extra; pushes don't trigger CI | — | no |
| End of each ticket group (about daily) | full workspace tests, the fault-injection suite, a quick benchmark | local | no, findings become tickets |
| Milestones and checkpoints, or on request | GitHub Actions `native-ci`: Linux and Windows release builds, tests, Windows artifact, parity captures, full benchmarks | CI, `workflow_dispatch` or a `native-v*` tag | no, it runs in the background |

- The CI workflow triggers only on `workflow_dispatch` and `native-v*` tags, never on plain pushes.
- Long jobs run in the background while work continues. A red milestone build becomes the next ticket. Work does not stop to wait for it.
- Windows-specific code (paths, process spawning, credentials) is kept behind small modules that also compile on Linux, so most Windows breakage shows up locally as a type error.

## 7. Stages and tickets

Each ticket is one commit or a small PR-sized series on `native-client`, with a line in `PROGRESS.md`. "AC" means acceptance criteria.

### Stage 0: Foundations (day 1)
- **N0.1 Workspace.** `native/` workspace, crate skeletons, pinned versions, `cargo run` opens an empty window. *AC:* builds on Linux, and on Windows in CI.
- **N0.2 CI.** One `native-ci` workflow (Linux and Windows, Windows artifact uploaded), triggered only by `workflow_dispatch` and `native-v*` tags (§6.4). Add a `native/check.sh` for the fast local per-commit checks.
- **N0.3 Reference environment.** Install Bun, run `bun install`, boot `pichamber serve` with `fauxProvider` demo data, and capture the React reference screenshots for chat, sidebar and composer.
- **N0.4 Recorder.** A tool that records SSE and REST traffic from a live server into fixtures. Record at least three sessions: a plain chat, a tool-heavy chat, and a long chat of 300+ messages.
- **N0.5 Theme port.** Port `pc-theme` from the theme JSON, `cssGenerator`, `inkStates` and `contrast`. *AC:* for all 44 presets, the generated token values match those the TypeScript generator produces (run through Node).
- **N0.6 Fonts and design primitives.** `pc-ui` with typography scale, spacing, radii, shadows, icons (same SVG set) and the motion helpers.

### Stage 1: Instant chat (~4–6 days)
- **N1.1 `pc-protocol`.** Every event and REST type the chat needs, round-trip tested against the fixtures.
- **N1.2 `pc-client`.**
  - local spawn and attach
  - password login and keychain storage
  - SSE reader with heartbeat timeout and reconnect from cursor and epoch
  - HTTP worker
- **N1.3 `pc-sync`.**
  - reducer, `applyAssistantTextDelta` port, epoch and sequence rules
  - hydration and paging, resync handling
  - outbox and send receipts
  - eviction and tombstones
  - ported tests
- **N1.4 `pc-stream`.** Frame drain budget, coalescing, reveal pacer, incremental Markdown block cache.
- **N1.5 App shell.** Custom titlebar like Electron's, main layout, header, resizable sidebar and context-panel frames, keyboard routing.
- **N1.6 Session sidebar, Threads view.**
  - busy, unread and needs-input states
  - create, rename, delete and archive
  - session search
- **N1.7 Timeline.**
  - user and assistant messages
  - Markdown with code highlight-on-settle
  - collapsible thinking
  - tool rows: name, state, elapsed time, ANSI render lines, expand
  - usage and cost
  - errors and interruption notices
  - virtualization, follow state machine, jump-to-latest, paging
- **N1.8 Composer.**
  - prompt, steer and follow-up, abort
  - model and thinking pickers
  - slash command autocomplete, attachments (pick, drop, paste)
  - queued message chips
  - send flight animation
- **N1.9 Replay mode and benchmarks.** `--replay`, `tools/bench` streaming and scroll runs, frame-time report.
- **N1.10 Parity pass.** Visual diffs for every stage 1 screen in both themes. Fix until under threshold.
- **Checkpoint 1.** The user tries a Linux or Windows build and gives notes on feel. Tune from those notes before stage 2.

### Stage 2: Desktop daily driver (~3–4 weeks total)
- **N2.1 Remaining sidebar views.** Workspace and By folder views; projects, folders and drag-to-reorder; snooze and shelf; the session switcher.
- **N2.2 Session operations.** Fork, clone, tree navigation, compaction, bash mode and output, timeline dialog, pending-changes bar.
- **N2.3 Extension UI.**
  - dialogs and forms (`extension.dialog` → `/extensions/respond`)
  - composer controls
  - status widgets, notices, `openUrl`
  - declarative block renderer (markdown, kv, table, progress, badges, list, code, steps, section, items, actions) for cards, rail panels and tool views
- **N2.4 HTML extension views.** Visuals plugin and extension pages in `gpui-webview`, with the `window.pichamber` bridge ported. On Linux this needs WebKitGTK; ship a fallback that opens the view in the browser.
- **N2.5 Plugin UIs.** Native rewrites of the Sub-agents panel and the Visuals chart and choices renderers.
- **N2.6 Context panel and rail.** Panel switching, resize, panel slide motion.
- **N2.7 Git.** Status, stage and unstage, apply hunk, commit, branches, checkout, stash, push, pull and fetch, log, worktrees.
- **N2.8 Diff viewer.** Split and unified views, virtualized, highlighted, with sticky headers and scroll anchoring.
- **N2.9 Files.** Tree, viewer, editor (gpui-component editor, Vim mode later), go to line, Markdown and image previews.
- **N2.10 Terminal.** `pc-terminal` VT and renderer, v3 WebSocket protocol, tabs, resize, shell picker. Reuse it for `extension.custom.frame`.
- **N2.11 Core settings.** Appearance (themes and sidebar view), defaults, behaviour, keyboard shortcuts, notifications, providers (list, config, OAuth login and logout), projects and sandbox, Git settings.
- **N2.12 Desktop integration.**
  - notifications derived client-side, taskbar badge, tray
  - single instance, deep links (`pichamber://`), window-state persistence
  - local server supervision, quit ordering
- **N2.13 Packaging.**
  - Linux: AppImage and `.deb`, with Node and server assets bundled.
  - Windows: an installer (MSI or NSIS) with the same bundle.
  - Updater against GitHub Releases.
- **N2.14 Parity, performance and fault-injection pass** over everything in stage 2.
- **Checkpoint 2.**

### Stage 3: Full parity (~2–3 months total)
- **N3.1 GitHub.** PRs, issues, checks views.
- **N3.2 Marketplace and packages browser.** Plugin settings and impact.
- **N3.3 Remaining settings pages.** Snippets, prompt templates, skills, servers, session retention, command triggers, browser, network and instance URLs, update channel, about.
- **N3.4 Remote access.**
  - device list and revoke
  - pairing QR generation and redeem
  - tunnel and Tailscale settings
  - relay end-to-end-encrypted client (Rust port of `relay/*`, cross-tested against the JS host)
- **N3.5 Browser panel.** Server browser (WebSocket frame stream rendered as textures, with input), "This device" browser via webview, dev servers and downloads.
- **N3.6 Dictation.** Microphone capture with `cpal`, `/api/stt/ws`, dictation settings.
- **N3.7 Visual extras.** Wallpapers (animated, GPU), draft welcome, preset chips, diagram view (mermaid via webview or pre-rendered), KaTeX math.
- **N3.8 Mini-chat window, archive view, update UI, auth and unlock screens, multi-server switching.**
- **N3.9 Accessibility (AccessKit roles and labels) and IME verification on Linux and Windows.**
- **N3.10 Final parity sweep** across every screen in light and dark, then an upstream merge to current PiChamber `main`.
- **Checkpoint 3: release candidate.**

## 8. Tuning knobs

Motion constants live in one `pc-ui::motion::Knobs` struct, overridable through `PICHAMBER_NATIVE_KNOBS=path.toml` and hot-reloaded in debug builds. That way, notes from each checkpoint ("streaming feels slow", "fade too long") turn into constant changes without a rebuild.

## 9. Server changes (keep minimal, keep upstreamable)

None are planned for stage 1. Candidates if needed later:
- nothing for the run file: `<data>/run/pichamber-<port>.json` already carries the CLI token, and the client chooses the port
- a server-pushed notification event, if deriving notifications client-side proves insufficient

## 10. Working process

- **Branch:** `native-client` on `inkless-dev/PiChamber`. Commit per ticket once `native/check.sh` passes, and push right away without waiting on CI. No co-author lines.
- **PiChamber base:** pinned at `21c7ce3` for stages 1–2. Merge `upstream/main` at checkpoints, then update protocol fixtures and types.
- **Subagents:** at most two at a time, given self-contained tickets that are fully specified: protocol types, test ports, settings pages, theme port, fixture tooling. UI and motion work stays with the lead agent.
- **`PROGRESS.md`:** updated at the end of every ticket with the state, decisions, the next ticket and blockers. This is the restart point after any context reset.
- **Repo rules:** PiChamber's `AGENTS.md` and project skills apply to anything touched outside `native/`.

## 10a. Reference sources and licensing

The native client stays **MIT**, like PiChamber.

| Source | License | How we use it |
| --- | --- | --- |
| `gpui`, `gpui-component` | Apache-2.0 | Dependencies; copying and adapting code is fine, with attribution kept in `THIRD_PARTY_NOTICES.md` |
| OpenCode `packages/desktop` (Rune) | MIT | Port logic freely (pacer, streaming Markdown, scroll follow, diff and code view, terminal); keep attribution |
| Zed app crates (`git_ui`, `buffer_diff`, `editor`, `terminal_view`, `markdown`, `agent_ui`, …) | **GPL-3.0-or-later** | **Reference only.** Study behaviour, UX and architecture, then write our own implementation. Never copy or line-by-line translate code. |

When Zed informs a design, the commit message or code comment names the behaviour that was referenced, not code.

## 11. Risks

| Risk | Mitigation |
| --- | --- |
| Sync bugs: lost or duplicate messages, sessions stuck busy | Ported tests, real recorded fixtures, fault injection against a live server (§6.1) |
| GPUI text and layout cost on very long Markdown | Block cache plus virtualization; a long-session benchmark from stage 1; profile early |
| CSS effects with no GPUI equivalent (backdrop blur, layered shadows, gradients) | Inventory during N0.6; use GPUI shadows and gradients, or custom shaders where needed |
| Exact font rendering differs from Chromium | Bundle the same fonts; set the parity threshold per screen; manual review |
| Linux webview (WebKitGTK) availability and look | Browser fallback for HTML extension views |
| No GPU here, so smoothness can't be fully judged | Frame-time budgets here; user checkpoint on real hardware |
| Windows-only bugs found late | Windows CI from day 1; a Windows artifact at every checkpoint |
| Upstream protocol drift | Pin the base; a fixture-recorder rerun at each merge; `protocolVersion` and capability checks at connect |
| Scope creep in stage 3 | "Open in web UI" fallback per surface until it's ported |
