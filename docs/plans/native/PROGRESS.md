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
| N0.2 CI + check.sh | done | `native-v0.0.1` passed on Linux and Windows |
| N0.3 reference env | done | Bun, Chromium, seed, dev server, reference shots |
| N0.4 recorder | done | 5 scenarios recorded |
| N0.5 pc-theme | done | 42 presets match the TS generator exactly (golden) |
| N0.6 pc-ui primitives | done | tokens, font-stack resolver, motion curves and springs, 201 icons |
| N1.1 pc-protocol | done | 43 events typed; all recorded traffic decodes |
| N1.2 pc-client | done | REST, SSE supervisor, coalescing inbox, local server spawn, keyring; 46 tests + live |
| N1.3 pc-sync | done | reducer, hydration, epochs, outbox, eviction; 98 tests |
| N1.4 pc-stream pacer | done | drives the live tail (`pc-app/src/reveal.rs`): 0.18 s word fade, timer wakes at word boundaries, instant when scrolled away; TODO: coalesce mode for software renderers, hold "Working" until the last word lands |
| N1.5 app shell | done | frameless chrome, sidebar, header, rail, static composer; 0.2–1.9% luminance diff per region |
| N1.6 sidebar | partial | live data from ui-settings projects and session lists; no virtualization, favicons pending (subagent) |
| N1.7 timeline | partial | rows, tools, thinking, errors within ~0.5–2% of React; virtual list (GPUI `list`, one item per Markdown block, diff-spliced, tail follow) done; jump-to-latest, load-earlier prepend compensation, scrollbar, incremental parse to do |
| N1.8 composer | partial | gpui-component textarea (auto-grow 1–5 lines, React's colours and insets), Enter sends through the outbox with an optimistic row, Shift+Enter newline; model picker (configured providers, search, collapse, arrow keys/Enter, check and per-row thinking) and thinking slider, both composer-local and committed before the prompt (`/model`, then `/thinking`) as `session-ui-message-routing.ts` does; plugin toggles (session values read first, optimistic flip with rollback) and extension controls (toggle, stepped cycle, action, and the list for menus and cycles past 3 options; the clicked value shows until `extension.control` confirms it, 8 s at most); TODO: favourites/recent and the star, Add new provider, tooltips, the narrow-footer icon-only mode, attachments, slash/@ autocomplete, drafts, steer/follow-up while busy |
| N1.9 replay/bench | partial | `tools/replay-server` done; bench harness to do |
| N1.10 parity pass | ongoing | |
| N2.10 pc-terminal core | done (core) | protocol, alacritty grid snapshots; no view yet |
| N2.7 pc-git | done (core) | REST client and panel view model; no view yet |
| N2.8 pc-diff | done (core) | parse + rows 4 ms for 20k lines; no view yet |

## Findings
- **Fonts.** PiChamber uses system stacks. Chrome on Linux resolves `system-ui` through fontconfig (DejaVu Sans here). GPUI's `.SystemUIFont` is IBM Plex Sans on Linux, so pc-ui walks the CSS stack itself.
- **Delta cadence.** Server deltas arrive every 17–57 ms. Plain concatenation equals the `message.end` text in every recording.
- **Delta overlap heuristic.** React's `applyAssistantTextDelta` accepts a 1-character overlap, which drops real bytes mid-stream (`"foo *"` + `"*bold"`). pc-sync requires 8 bytes of evidence; see its README.
- **Pacer on the 50 KB recording.** Visible updates go from 44% of frames to 86%, and the p95 pause between updates drops from 67 ms to 33 ms.
- **User message IDs.** The server echoes the user message as `user-<uuid>-<n>`, not the client `messageId`. pc-sync reconciles the two.
- **Themes.** There are 42 theme files, not 44.
- **CLI port.** `serve --port 0` is rejected; the client picks a free port.
- **Text layout.** GPUI's `StyledText` can't mix font sizes, and the web UI puts 13 px inline code in 14 px prose. `pc-ui::RichText` shapes runs separately, wraps like Chrome and aligns every run to one baseline per line.
- **Syntax scopes.** Syntect's bash grammar scopes differ from Shiki's; `pc-markdown` maps them (`variable.function`, arguments, options) to Shiki's colours.

- **Git API.** No live Git events exist; React refetches on open, after mutations, 15 s after stage/unstage and after file-editing tools. `GET /api/git/conflict-details` reports `operation: "merge"` even with nothing in progress (server bug), so call it only during a merge or rebase. Checkout's 409 carries `code` and `currentBranch`, which `ClientError` drops today; the composer's guarded checkout will need them.

- **Highlighting cost.** syntect with fancy-regex costs ~1 ms per TypeScript line (0.3 ms Rust). Settled code blocks now highlight on a background thread with a shared cache (plain until ready, like Shiki). Diffs highlight in 200-line chunks. Faster engine under evaluation.
- **Diff intraline.** The web UI disables intra-line highlighting (`lineDiffType: 'none'`); native matches that by default.

- **Virtual timeline.** GPUI's `ListState` (variable heights, lazy measurement, `FollowMode::Tail`). Assistant messages are split into one item per Markdown block, because the long fixture is one message: row-level virtualisation built it whole every frame (6–36 ms). Parsed Markdown is cached per part; updates splice only items whose content or margins changed. Bench, long fixture: scroll 5.8 → 46.7 fps (0 gaps >33 ms, was 22), stream-long 4x 28.9 → 58 fps (3 gaps, was 230); worst item build 99 µs. Remaining cost while streaming: re-parsing the growing part (~1.3 ms p50 per update), to make incremental. List items are layout roots, so each is wrapped in a full-width div for `mx_auto` centring. Footer actions use a shared hover state since a message spans items. React enters a session at the bottom, following; the bottom runway is `24 px + 10vh`.

- **Reveal.** React neither paces nor fades (`FADE_ANIMATION_ENABLED = false`, `useStreamingTextThrottle` snaps to the store); native paces with OpenCode's Drip and fades new words over 0.18 s, the intended smoothness difference. Ink is looked up at render time, so fading never splices list items. Bench with reveal on: stream 47.7 fps, stream-long 60.4 fps (dt p99 16.2 ms, 1 gap >33 ms); idle still 0 frames.

- **Incremental parse.** `pc_markdown::IncrementalParse` re-parses from the last top-level block that starts before the second-to-last complete line (proof and fuzz tests in the pc-markdown README); 30x faster on the long fixture (p50 10 µs vs 331 µs per update). Stream-long Shell render p50 1.34 → 0.66 ms, 0 gaps >33 ms.
- **Markdown parity gaps (TODO).** React renders math with KaTeX (`markdownCore.ts`, remark-math) and images (`decorate.ts`); native shows `$x$` as text and images as link-styled alt text. GFM tables can flip between paragraph and table while a delimiter row streams (`x\n|-\n-|`); the reveal's partial-table hold covers most of it.

- **Live recovery bug (fixed).** `Store::next_rehydrations` marks claims `Loading`; `live.rs` then called `fetch_detail`, whose `begin_hydrate` refuses `Loading`, so recovery fetches never ran and the session stayed `Loading` (sends refused `NotResident`). Claims are now fetched directly.
- **Caret blink.** 500 ms (Chrome) with a 5 s idle timeout, so the idle gate still sees 0 frames.
- **CI.** `native-v0.0.2` passed on Linux and Windows (Oniguruma builds from source with MSVC).

- **Local mode (default).** With no `--server`, the app supervises `pichamber serve` (`pc-app/src/local_server.rs`). Server lookup: `PICHAMBER_NODE`+`PICHAMBER_CLI`, bundled `resources/`, a source checkout, then an npm-installed `pichamber` (located only; the runtime is always a real executable, never a `.cmd` shim). The data directory is `PICHAMBER_DATA_DIR` or `~/.config/pichamber`, the same one Electron uses. The server dies with the app even on SIGKILL: `PR_SET_PDEATHSIG` on Linux (verified), a kill-on-close job object on Windows (compiled in CI only; console-flash and process-tree check still owed on a Windows machine).
- **Deviations from repo rules, chosen by the plan.** The desktop-shell skill forbids a sidecar server; that rule is for Electron, which hosts Node in-process, and a Rust client cannot, so the plan's bundled `pichamber serve` child stands. `pc-client` gained direct `libc` (Linux) and `windows-sys` (Windows) dependencies for the lifetime tie; both were already in the lockfile.

- **Popovers.** `pc-ui::popover` draws `oc-glass-popover oc-glass-floating` without backdrop blur: `surface-elevated` at the glass opacity over `background`, opaque, with all six shadow layers (blur radii halved: CSS blur is 2σ, GPUI's is σ). The composer's own shadow still uses the CSS value and needs the same halving check.
- **Replay server.** Its provider list now matches the recording server (label, context window, thinking levels); `/model` and `/thinking` publish `session.model`/`session.thinking` like the real server, and calls are logged to stderr for ordering checks.

- **Extension control order.** `pc-sync` keeps controls in server order like React's `Map` (an update keeps its place, a new control goes last); it was a `BTreeMap` sorted by id.
- **Replay server plugins.** Serves the Sub-agents plugin, remembers session plugin values, and answers control clicks with `ran: true` plus the `extension.control` event.

- **Session operations (`pc-sync/src/session_ops.rs`, `routing.rs`).** Create, rename, archive and delete with shadows and rollback; send routing while busy (`route_submit`); queued chips from `session.queue` plus unechoed local sends. Not wired to the UI yet. Deviation: rename and delete are optimistic (React awaits the request); the delete tombstone still lands only on success. Steer and follow-up no longer add an optimistic transcript row (React shows them as queued chips).
- **Composer data (`pc-app/src/composer_data/`, `pc-client/src/api_composer.rs`).** `/` and `@` trigger detection, command ranking, mention search and rows, attachment cards and raw-body upload. Not wired to the UI yet. Not ported: HEIC/HAR/ipynb/office conversions (refused as unsupported), Fuse long-pattern chunking.
- **Replay server `--extra-controls FILE`.** Appends controls to every session, for testing menus and long cycles the recordings lack.

- **Busy composer.** Send fills with `primary-base` when ready; a running agent turn shows Stop (`POST /abort`, nothing local) and the follow-up button above it. Stopgap: React's client-side queue (`messageQueueStore`, the default `queue` behaviour) is not ported yet, so a message sent while busy goes to the server as `followUp` and the server queues it.

- **`/` command palette (`pc-app/src/autocomplete.rs`).** React's desktop `CommandAutocomplete`: category chips, rows, key hints; ↑↓ wrap, Enter/Tab pick, Esc closes until the next edit. Keys are taken by a keystroke interceptor (GPUI runs bindings before key-down listeners, so the textarea's Enter would send otherwise). 1.29% pixel diff against React. Replay server serves `fixtures/recorded/commands.json`. `@` file mentions (`FileMentionAutocomplete`): 180 ms debounce, file and folder searches on a worker under a token so only the latest answer lands, rows kept while the next query searches, React's icons and middle-truncated paths; 0.71% pixel diff. A press outside closes either picker. TODO: `#` snippets, recent files (needs the Files view), the marquee on long selected paths.

- **Files data (`pc-files`).** `/api/fs/*` client, lazy tree with failure states, tabs, editor buffer with guarded save and conflict flow, viewer classification, go-to-line, search model. Not wired to a view yet. Deviations: list/search failures are errors (React returns `[]`); reads over 32 MiB are refused. Suggested pc-client change: expose response headers and keep error bodies so reads and 409s need no extra stat.
- **Extension UI data (`pc-ext`).** Declarative blocks, cards, tool views, panels and rail, dialogs and forms, command buttons, tones and icons, notices and open requests. Not wired yet. pc-sync gaps it found: panels are not reduced in `ExtensionState`; statuses and widgets sort by key (React keeps arrival order); no local `dismiss_dialog`.
- **Replay server `/api/fs/find`.** Walks the folder on disk, case-insensitive subsequence match.

- **Session row actions (`pc-app/src/session_menu.rs`).** Right-click menu on the glass surface at the pointer: Rename (inline field with Save/Cancel, Enter saves, Escape cancels), Copy session ID, Archive, Delete behind React's confirmation dialog ("Never ask" is persisted in `ui-preferences`); the row's hover Archive button works too. All optimistic through `pc-sync` session ops, calls on a worker. TODO: Pin, Snooze, Export Markdown, Mini Chat, the row's "more" button. Replay server accepts and logs rename, archive and delete.
- **pc-sync extension state.** Statuses, widgets and panels are insertion-ordered (`OrderedMap`), panels are reduced in pc-sync (`reduce_panel_event`, `panels_from_snapshot`), and `Store::dismiss_dialog` hides an answered dialog locally. pc-ext's `KeyOrder` workaround is no longer needed.
- **Client-side message queue (`pc-app/src/message_queue.rs`).** React's `messageQueueStore` and queued auto-send: 20/50 limits, claims, delivery attempts, failure labels, refused-send backoff, receipts, chips view model, persistence in React's v2 shape. Wired (`queue_wiring.rs`, `queue_chips.rs`): a busy submit or the follow-up button queues the draft with its model and thinking; a scan after each drain (and on wake timers) sends the next entry as `followUp` once the session is idle, hydrating cold sessions first and holding after a Stop; chips offer Edit, Steer, Check status (send receipt) and Remove. The `followUp`-to-server stopgap is gone. Persisted (below). Toasts: a full queue, a failed or uncertain auto-send (keyed per entry the way React dedupes with sonner ids), a steer with no epoch, and Check status coming back pending or unknown. TODO: attachments, drag to reorder, the SDK "N steering messages waiting" lines, the chip list's max height. Chips match React's (16 px button icons, as React's CSS resolves them).

- **Desktop rules (`pc-desktop`).** Client-side notifications (catalog diff plus live `session.input`), badge and tray view, `pichamber://` parsing (stricter than Electron: control characters, userinfo, traversal and oversize input rejected; pairing secrets redacted in `Debug`), window placement clamped to displays, single-instance argument forwarding. No OS calls yet.

- **Settings data (`pc-settings`).** Server key allowlist and sanitising, typed sections, shortcuts (combos, conflicts, editor), defaults, provider login flow (API keys redacted in `Debug`), sandbox drafts, 25 settings calls, and `SettingsModel`. Deviation: writes are serialised and a definitive refusal rolls a key back (only if nothing newer was written or read); React overlaps debounced writes and never rolls back. No UI yet.

- **Fix: send kinds.** `Live::send` sent every message to `/prompt`; steer and follow-up now use their own routes (`send_with_receipt(kind, ..)`).
- **Replay server:** steer and follow-up are accepted during a running turn (they no longer get `SESSION_BUSY`); `dump-layout --eval FILE` runs page script that may import dev-server modules (used to seed React's queue).

- **Local state (`pc-store`, `pc-app/src/persist.rs`).** Named JSON documents under `<data dir>/native-state` (atomic temp-and-rename writes, monotonic revisions, one background writer, flush on quit). The message queue (`message-queue-store`, React's v2 shape) is saved after every change, and a queued send waits on its worker until its delivery marker is on disk; survives `kill -9` (checked). `ui-preferences` holds "Never ask". Unreadable documents are moved aside; a queue from a newer build is left untouched.

- **Extension dialog dock (`pc-app/src/dialog_dock.rs`, N2.3 part).** pc-ext's `DialogDock` drawn above the composer (above the queue chips, as in React): header with fold toggle, `1 of N`, countdown and Esc; select and choose rows with radios and quick keys; confirm; input and editor with Cancel/Submit; the response error line. Keys: ↑ ↓ Home End 1–9 Enter Space Y N Esc, Ctrl+Enter in an editor. Answers go out on a worker; a dismissed dialog hides locally (`Store::dismiss_dialog`). Checked against the real dev server with the seed's demo extension (`!git log` permission select): 2.9% pixel difference from React's `extension-dialog` capture (dark); keys and a server-side dismiss verified. Form dialogs (`FormBody`): text, number, textarea (`rows={2}`, 54 px), select (32 px field with an anchored option list under it) and checkbox fields in the 240 px scrolling list. Required, number and range checks block Submit with React's alert line, and Enter in a line field submits. Checked live with a test extension: the field sizes match React's `<input>`/`<select>`/`<textarea>` boxes, the dock height matches, a blocked submit shows the alert, and a valid submit returns `{"dry":"true","level":"high","name":"scout","notes":"","workers":"2"}` to the extension. Other-sessions strip (`OtherSessionsNeedInputStrip`): sessions with open requests other than this one, oldest waiter first (`selectSessionsNeedingInput`), at most 3 plus "+N more", each with a needs-input dot, a request count and Open. It shows even when this session has no dialog. Sidebar rows show the same dot in place of their age. The dock column now always sits a `gap-2` (8 px) above the composer form, which earlier dialog captures were missing. Compared with React using four waiting sessions: identical edges, 0.96% (dark). Titles follow `getSessionDisplayTitle`: "Awaiting first prompt" for a session with zero messages, else "Untitled session" (the sidebar used to say "New session"). ANSI in dialog text (`AnsiText`): the header label, question (with OSC 8 http(s) links that open in the browser), message, option and choice rows, and form field labels draw SGR colours and styles. Placeholders and the collapsed one-line summary stay stripped, as in React. `pc_ext::ansi` ports `lib/pi/ansi.ts` (segments, `safeHyperlink`, `renderSegmentStyle`, the theme colour tables with their `--term-*` fallback chains; 28 tests ported from `ansi.test.ts` plus extra cases; Sonnet agent port, reviewed). `pc-app/src/ansi_text.rs` turns segments into `StyledText` highlight ranges, and colours resolve through the palette's fallback chain. Compared with React using a coloured select dialog: 0.57% (dark). Gaps: link underlines are solid (GPUI has no dotted underline). Italic segments draw upright on this VM: the system sans (Ubuntu) has only a variable italic file and GPUI doesn't synthesise oblique text. TODO: the needs-input label as a tooltip once native has tooltips.
- **Session load errors.** A session that fails to load shows ChatContainer's error state in place of the timeline: an icon, a title and text per code (`SESSION_IN_USE`, `SANDBOX_UNAVAILABLE`, unreadable JSONL, other), and Try again. `SESSION_IN_USE` also locks the composer (disabled, placeholder "Session is open elsewhere", sending blocked). `Hydration::Failed` now keeps the error code. Fixed in pc-sync: an event for a session whose first load failed created an empty skeleton that was never restored, because it went into `Changes::needs_rehydrate` but not the recovery queue Live claims from. It is queued now (regression test), and a failed load with only a skeleton still shows the error. Compared with React using a session held by a second server: 0.56% (dark). Loading state: a session loading with nothing to show draws `PiChamberLogo isAnimated`, centred, after 400 ms with a 200 ms fade (`loading_logo.rs`). The shimmer sweep is pre-rasterised with resvg, 54 frames per 1.8 s loop, eased like React. Frames are requested only while it shows, and the frames are dropped when loading ends. Checked through a proxy that delays session details by 4 s. Gap: the sandbox reason text (always the generic sentence).
- **Server compatibility (checked 2026-12-19).** Tested live against stable `v1.1.3`. Local mode starts it (port line, run file; no CLI token, which a server without a password doesn't need). Remote mode loads the sidebar, folders, git status, transcripts and extension controls, and shell commands run. Gaps: a local stable server *with* a UI password can't be used, because native has no password screen and `v1.1.3` writes no CLI token.
- **Empty-session layout.** A loaded session with no messages that isn't busy, retrying or interrupted centres the composer and the dialog dock (`flex-1 items-center justify-center pb-[6vh]`, ChatContainer). In that layout the dock gets React's extra 8 px (its own `mb-2` column). Compared with a pending form in a fresh session: 0.58% over the chat area (dark). Gap: the new-draft view (no session yet, `DraftWallpaper`), since native has no draft state.
- **pc-ui `Button`** (`text_button.rs`): React's `default` (primary tint), `outline`, `secondary`, `ghost` in `xs` and `sm`; `Palette::mix` is CSS `color-mix(in srgb, …)`.
- **Found against the real dev server:** (fixed) a session detail without a title erased the listed title (pc-sync now adopts only the message count from a detail for a known row, `applyDetailMessageCount`); (fixed) a session model the provider catalog does not list now reads "Select model" (`tryApplyModelSelection`). Shell rows are drawn now (below). (`--theme` takes an id such as `pichamber-light`.)

- **Shell rows (`BashExecutionRow`).** Recorded `pichamber.bash` entries and live executions draw as React does: icon, `Shell`, the command in mono, status / `Output truncated` / `Not sent to the model` marks, the truncation note, the output box (max 320 px, scrolls), the pending-record or failure note, and Stop on a running command (`POST …/bash/abort`, new in pc-client with `run_bash`). Against the dev server's `shell-transcript` page: 3.4% pixel difference over three rows (dark). The output box opens at its end and follows new output until the user scrolls up inside it (8 px tolerance), as React's does. - **Pending-changes bar (`PendingChangesBar`).** `N files changed +A -R` sits right-aligned above the composer when the open session's folder has uncommitted changes (`extractGitChangedFiles`). Status loads when that folder changes unless under 5 s old (`ensureStatus`), and again when an `edit`/`write`/`bash`/`apply_patch`/`patch` tool this client saw running completes (`requestGitRefresh`); hints during a call coalesce into one more; a failed call keeps the previous status. pc-app now depends on pc-git. Against React (dark): same layout, text about 3 px narrower. Pressing it opens the changed-files popover (`ChangedFilesList`: header with count, a row per file with its file-type icon, muted folder truncated from the start, name, `+A -R`; 260 px before scrolling; a press outside closes it). Against React (dark): 1.25% over the popover. TODO: a row opens the file's diff (waits for the native diff view; the press only closes the popover now).
- **Header branch and Git rail badge.** The header's branch (`useGitBranchLabel`, the folder status's `current`) and the rail Git button's count (`gitStatus.files.length` in a repository) come from the same git status as the changes bar.
- **File-type icons (`FileTypeIcon`).** `pc_ui::file_type_icon_id` ports `getFileTypeIconHref` (100-case fixture generated from the TS); `pc-ui/build.rs` packs `packages/ui/src/assets/icons/file-types/sprite.svg` (2,086 ids, `_light` aliases share documents, ~0.9 MB) into the binary; `pc-app/src/file_icons.rs` rasterises with resvg once per (icon, device size). Used by the changed-files popover and the rail's path tools (read/edit/write rows, replacing the `file-text` stand-in). TODO: attachments, and the other React users as their native views land (Files, Git, diff, command palette). Also fixed against `turn-activity-open`: a failed tool's icon and title are `status-error`, and message timestamps use `formatTimestampForDisplay` (`Oct 20, 6:00 AM` before today); 1.27% over the expanded turn (dark).
- **Toasts (`pc-app/src/toast.rs`).** Sonner as `components/ui/sonner.tsx` styles it, with the `toast.ts` wrapper's actions (OK on success and info; Copy on warning and error copies the description, else the title). Bottom right, 24 px in, 356 px wide, sonner's icons (MIT) and the elevated shadow from `SHADOW_DARK`/`SHADOW_LIGHT`. Collapsed, two older toasts peek 14 px above the front one, scaled 5% each about their centre; hovering expands the stack with 14 px gaps and holds every 4 s timer. 400 ms enter, 200 ms exit fade. Timers drive dismissal, so an idle stack draws no frames. `Reply::Notice` and `Live::notices` carry failures to the shell. `--toasts` queues the parity stack. React's capture uses `dump-layout.mjs --eval` calling `toast` plus the new `--hover X,Y`. Against React, dark: collapsed 3.9%, expanded 3.6% (text antialiasing). Callers: refused shell runs and the message queue. `toast_keyed` follows sonner's `id`: a live toast with the same key is updated in place. TODO: the other toast sites as their features land; swipe to dismiss; the close button sonner hides here.
- **Composer shell mode (`!cmd`).** A leading `!` enters shell mode and is consumed, `!!` keeps output from the model; Escape leaves (keeping the text), Backspace in an empty editor undoes one `!`. The banner, mono editor, `status-info` focus ring, Run button and shell placeholders match React; the model picker and toggles step aside; pickers don't open. Enter runs the command through `POST …/bash` whatever the turn is doing (never queued); opening another session leaves shell mode. Against `shell-composer` (dark): 1.33% over the card. A refused run toasts the server's message (soft network failures stay quiet, as in ChatInput) and puts the command back in an empty composer in shell mode. TODO: attachments are not refused yet (no attachments natively).

## Tools
- `pichamber-native --detail <rest.json> [--scroll px]` renders a recorded session without a server.
- `pichamber-native --server http://127.0.0.1:3902 [--session id]` runs live against a server.
- `tools/replay-server` serves the recorded fixtures as a fake API (`cargo run -p replay-server -- --port 4900`).
- `pixdiff … --native-dy <n>` compares a scrolled native capture with a taller reference.

## Next
1. Timeline rows from `pc-timeline`: tools rail, thinking, header status, error banners, then virtualization and the follow state machine.
2. Pacer and word fade on the live tail; drive it with replay-server.
3. Composer editor and sending through the outbox.
4. Local server mode as the default; favicons and provider logos once the asset service lands.

## Log
- **2026-12-19.**
  - Research and plan.
  - Stage 0 foundations, plus pc-theme, pc-protocol and the pc-stream pacer.
  - Recorded fixtures with the real server and fake provider.
  - CI `native-v0.0.1` triggered.
- **2026-12-19 (later).**
  - pc-client, pc-sync, pc-markdown, pc-timeline and replay-server committed.
  - Markdown and transcript rendering, matching React within ~1–2% per region.
  - Live mode against the dev server.
