# PiChamber native client research

Status: research only, no code yet. Branch `rune-client` on the `inkless-dev/PiChamber` fork.

## Decision: GPUI, keeping PiChamber's look

We build the native client on [GPUI](https://github.com/zed-industries/gpui), not Rune. The UI must look exactly like PiChamber does today, so OpenCode's Rune crates, which carry OpenCode's look, lose most of their value.

- **Stack:** `gpui` and `gpui_platform` 0.3.0 from crates.io (Apache-2.0), plus [`gpui-component`](https://github.com/longbridge/gpui-component) 1.0 (Apache-2.0). The component library has virtual lists, input, markdown text, highlighter, diff, dock, sidebar, dialogs, a message scroller and a webview.
- **Smoothness:** we port OpenCode's streaming and motion techniques (described below) as algorithms, not as dependencies. That covers the per-frame event budget, delta coalescing, the reveal pacer, settled-prefix markdown caching, follow and anchor scrolling, and the send flight.
- **Look:** we port PiChamber's theme JSON and its token derivation (`cssGenerator.ts`, `inkStates.ts`, `contrast.ts`). We map its Tailwind spacing and type scale, use the same fonts, and check screens against `scripts/screenshots.mjs` captures.
- **Build:** verified on Linux. It needs `libxkbcommon-dev` and `libxkbcommon-x11-dev`, and GPUI pins Rust 1.100.0.

The Rune analysis below is kept as the reference for how OpenCode achieves its smoothness.

## Agreed scope (2026-12-19)

- **Goal:** full parity with the Electron desktop app, built natively on GPUI.
- **Platforms:** Linux and Windows. macOS is out of scope for now.
- **Browser and phone:** stay on the existing React UI served by `pichamber serve` and the Capacitor app. Only desktop goes native.
- **Server:** the app launches a bundled local `pichamber serve` by default, or connects to a remote server the user picks.
- **Sign-off:** the user tries a build at the end of each stage and signs off on smoothness. Between stages, work runs autonomously.
- **Stages:**
  1. Instant chat (about 4–6 days).
  2. Desktop daily driver (about 3–4 weeks total).
  3. Full desktop parity (about 2–3 months total).
- **Testing:** Linux runs here under software Vulkan (lavapipe) on X display `:0`. Windows needs CI or the user's machine.
- **Upstream:** pin PiChamber `21c7ce3` for stages 1–2, then merge upstream between stages.

## Goal

Build a native PiChamber desktop client on [Rune](https://github.com/anomalyco/rune), the GPU-rendered Rust UI framework that OpenCode Desktop was rewritten on (`anomalyco/opencode` `packages/desktop`). The aim is OpenCode-level smoothness for transitions, text streaming, sending and long transcripts. The existing Node server (`packages/web`) stays as the backend.

Rune is not Tauri. It has no webview or DOM. It runs one native process with its own renderer (wgpu: Metal, DX12, Vulkan, WebGPU), text shaping, Taffy layout and springs. Rune and all of `packages/desktop` are MIT.

## Local checkouts

| Path | What | Rev |
| --- | --- | --- |
| `/root/PiChamber` | fork (`origin` = inkless-dev, `upstream` = RyderAsKing) | `21c7ce3` |
| `/root/src/opencode` | OpenCode, shallow clone | `8fc3c8b9` |
| `/root/rune` | Rune `dev` | `70b8b650` |

OpenCode Desktop pins Rune to `9f48d24b`. If we embed OpenCode crates, we must use exactly that Rune rev.

Verified on this machine: the Rust 1.99.1 toolchain builds Rune, and `examples/hello --snap` renders headlessly. The old `/root/t3-rune-prototype` no longer compiles against current Rune (API drift).

## Why OpenCode Rune feels fast

- **Zero work at rest.** `poll` returns `true` only when visible state changed. Springs, scroll and reveals advance in the runtime without re-running `view`.
- **Event ingestion off the UI thread.** SSE runs on one shared poller thread, with typed borrowed decoding of hot delta events. Adjacent deltas for the same part are coalesced (`opencode-kit/src/client/hub/coalesce.rs`).
- **Bounded per-frame drain.** 800 µs and 16 events per frame; the rest carries over (`opencode-runtime/src/machines/stream_slice.rs`).
- **O(delta) streaming.** Append-only proofs, a fused incremental text scan, and settled-prefix Markdown in `rune::memo` mean only the trailing block re-parses (`session-view/src/timeline/stream_prefix.rs`).
- **"Causal Adaptive Drip" pacing.** Bursty server batches are smoothed into a per-frame flow that snaps to Markdown-safe word boundaries, with a 0.18 s word fade and a feathered bottom edge (`session-view/src/line_reveal.rs`).
- **Send flight.** An optimistic user message is inserted locally. `composer::land` then animates the composer text into the bubble as a shared-element flight (`tx.launch`), and the composer clears in the same frame.
- **Transcript scale.** `virtual_rows` with exact or estimated heights, a sticky-bottom follow state machine, cold-packing of old messages, and frozen row spans.
- **Motion.** Critically damped springs (about 0.30 s visual duration), 0.20 s disclosure folds, and instant tab switches, all tunable live with knobs.

## PiChamber today

- React UI (about 254k lines of non-test code), an Express server, and Electron, which imports the server in-process.
- Realtime goes over SSE at `GET /api/pi/events`. Events have an envelope `{name, sequence, streamEpoch, sessionId, payload}` and follow strict epoch and cursor resync rules (`packages/ui/src/sync/DOCUMENTATION.md`).
- Streaming events are `assistant.message.start/delta/end`, `assistant.thinking.delta` and `session.tool.start/update/end`. Tool updates are cumulative snapshots, and usage arrives on `message.end`. Text deltas must be merged with `applyAssistantTextDelta`, because they can be a suffix, a cumulative value or an overlapping tail.
- Auth uses an `oc_client_…` bearer token. Ways to get one:
  - the local CLI run-file token over loopback
  - `POST /auth/session` with `issueClientToken`
  - pairing redeem
  
  WebSockets need a short-lived URL token.
- Themes are JSON (`packages/ui/src/lib/theme/themes/*.json`), and the token derivation lives in `cssGenerator.ts`, `inkStates.ts` and `contrast.ts`.
- Most extension UI is declarative JSON blocks, so it can be ported. Two parts are not:
  - HTML tool views (Visuals plugin) need a webview.
  - `ctx.ui.custom()` sends ANSI grid frames, so it needs a terminal-style renderer.

## Proposed architecture

1. A new Cargo workspace under `native/` in this repo, pinned to OpenCode's Rune rev.
2. Git dependencies on OpenCode's embeddable crates: `opencode-ui`, `session-view`, `opencode-kit` (model only), and later `opencode-code-view`, `opencode-pickers` and `terminal`.
3. `pichamber-client`: HTTP and SSE on background threads, epoch and sequence cursors, resync, send receipts, and the auth flows.
4. `pi-adapter`: translates Pi events into `Transcript::apply_from` / `apply_delta_direct` so the fast paths stay on. It also renames tool args to OpenCode keys (`path` to `filePath`, with a synthesized diff for edits).
5. The app shell implements `TimelineHost`, the composer `land` flight, per-frame drain, `--fixture` playback and headless `--snap`.
6. Server lifecycle: attach to a running `pichamber serve`, or spawn the CLI and authenticate with the run-file token.

## MVP (chat feels instant)

1. Connect and authenticate.
2. Protocol core, with the sync invariants ported along with their tests.
3. Threads sidebar.
4. Timeline: streaming text, thinking, tool rows and usage.
5. Composer: prompt, steer, follow-up, abort, model and thinking pickers, slash commands and attachments.
6. Extension dialogs, forms and composer controls.
7. Themes.

Second wave: Git changes and diff, files, terminal, block-based extension panels, settings. Last or via a webview: GitHub views, marketplace, server browser, Visuals HTML, relay, mobile.

## Risks

- **Sync correctness:** epochs, resync, overlays while busy, and tombstones.
- **Coupling:** `session-view` is typed on OpenCode's model and tool names, and its host trait is large (about 150 methods, few required). Upstream changes often, so we must pin and plan upgrades.
- **HTML extension UI:** this needs a webview, and Rune's `native_view` has no Linux backend yet.
- **Protocol drift:** the wire types exist only in TypeScript.
- **Lost in-process hooks:** a spawned server loses Electron's in-process callbacks (notifications, focus).
- **Rendering parity:** KaTeX, mermaid, Shiki and ANSI all need native equivalents.
