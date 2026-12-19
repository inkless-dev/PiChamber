# PiChamber Native: progress log

Restart point after any context reset: read [`PLAN.md`](PLAN.md), then this file, then continue the "Next" items.

## Environment
- **Repo:** `/root/PiChamber`, branch `native-client`. `origin` is the `inkless-dev` fork, `upstream` is `RyderAsKing`.
- **Reference sources:**
  - `/root/src/opencode` (`packages/desktop`)
  - `/root/src/gpui`
  - `/root/src/gpui-component`
  - `/root/src/zed` (GPL: reference only)
  - `/root/rune`
- **Tools:**
  - Rust: `export PATH=$HOME/.cargo/bin:$PATH` (1.100.0).
  - Bun: `$HOME/.bun/bin` (1.4.2).
  - Node 22.
  - Playwright Chromium in `~/.cache/ms-playwright`.
- **Linux deps:** `libxkbcommon-dev`, `libxkbcommon-x11-dev`.
- **Display:** X `:0` with lavapipe (software Vulkan), no GPU. `native/tools/parity/capture-native.sh out.png [wait]` captures the app window (title "PiChamber").
- **Demo data:** `/root/pcdemo`, seeded by `bun run screenshots --seed /root/pcdemo`.
  - Dev server: `HOME=/root/pcdemo/home PICHAMBER_DATA_DIR=/root/pcdemo/data bun run dev` (UI on `:5180`, API on `:3902`, no password).
  - React reference shots are in `/root/pcdemo/shots/ref-{dark,light}/`, made with `THEME=… OUT_DIR=/root/pcdemo/shots bun run screenshots ref-<theme> <pages>`. The desktop viewport is 1440×900.
- **Fixtures:**
  - `node native/tools/fixtures/record.mjs [scenarios]` records `markdown`, `thinking`, `tools`, `long` and `error` into `native/tools/fixtures/recorded/`.
  - The fixture project is `/root/pcdemo/folders/native-fixtures`, which uses the scripted `fixtures/fixture-model`.
- **CI:** `native-ci.yml` runs on `native-v*` tags only.
- **Pushing:** pushing to `origin` is pre-authorized.

## Status
| Ticket | State | Notes |
| --- | --- | --- |
| N0.1 workspace | done | gpui-kit 1.0.0 (GPUI 0.3.0); first build 7 min |
| N0.2 CI + check.sh | done | first run `native-v0.0.1` in progress |
| N0.3 reference env | done | Bun, Chromium, seed, dev server, reference shots |
| N0.4 recorder | done | 5 scenarios recorded |
| N0.5 pc-theme | done | 42 presets match the TS generator exactly (golden) |
| N0.6 pc-ui primitives | done | tokens, font-stack resolver, motion curves and springs, 201 icons |
| N1.1 pc-protocol | done | 43 events typed; all recorded traffic decodes |
| N1.4 pc-stream pacer | partial | pacer and snapping ported and replay-tested; ingest budget and coalescing live in pc-client's inbox (N1.2); incremental Markdown still to do |
| N1.2 pc-client | in progress (subagent) | |
| N1.3 pc-sync | in progress (subagent) | |
| N1.5 app shell | next (lead) | |

## Findings
- **Fonts.** PiChamber uses system stacks. Chrome on Linux resolves `system-ui` through fontconfig (DejaVu Sans here). GPUI's `.SystemUIFont` is IBM Plex Sans on Linux, so pc-ui walks the CSS stack itself.
- **Delta cadence.** Server deltas arrive every 17–57 ms. Plain concatenation equals the `message.end` text in every recording.
- **Pacer on the 50 KB recording.** Visible updates go from 44% of frames to 86%, and the p95 pause between updates drops from 67 ms to 33 ms.
- **User message IDs.** The server echoes the user message as `user-<uuid>-<n>`, not the client `messageId`. pc-sync must reconcile the two.
- **Themes.** There are 42 theme files, not 44.

## Next
1. N1.5 app shell: window, titlebar, layout frames, theme wiring, sidebar and header chrome matching the reference shots.
2. Review and commit pc-client and pc-sync when the subagents report.
3. Incremental Markdown (`pc-markdown`) and the timeline.

## Log
- **2026-12-19.**
  - Research and plan.
  - Stage 0 foundations, plus pc-theme, pc-protocol and the pc-stream pacer.
  - Recorded fixtures with the real server and fake provider.
  - CI `native-v0.0.1` triggered.
