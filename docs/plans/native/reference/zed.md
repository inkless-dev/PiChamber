# Zed and GPUI reference for PiChamber Native

Implementation notes taken from Zed and GPUI, for building PiChamber Native on `gpui` 0.3.0 and `gpui-component` 1.0. Read [`../PLAN.md`](../PLAN.md) first.

**Licensing.** Zed's app crates (`agent_ui`, `acp_thread`, `markdown`, `terminal*`, `git_ui`, `editor`, `buffer_diff`, `streaming_diff`, `ui`, `theme`, `workspace`, `picker`) are GPL-3.0-or-later. This document describes their behaviour, numbers and structure in our own words, and links to file and line so we can look again. **Do not copy code from those crates into `native/`.** GPUI (`/root/src/gpui`) and gpui-component (`/root/src/gpui-component`) are Apache-2.0. We can use them freely and quote them briefly.

**Sources and versions.**
- `/root/src/zed` is a shallow clone of latest Zed. Zed now pulls GPUI from the separate `zed-industries/gpui` repo (`zed/Cargo.toml:508`).
- `/root/src/gpui` is that repo at a commit **after** 0.3.0, with an `Unreleased` section in `release_notes/`.
- I checked the APIs named below against docs.rs for `gpui 0.3.0`, and they exist there: `ListState` (follow-tail, `remeasure_items`, `set_item_measurement_readiness`), `AnimationExt::{with_animation, with_animations, with_spring}`, `sampled_easing`, `AnyView::cached`, `Window::{request_animation_frame, on_next_frame, refresh}`, `ForegroundExecutor::spawn_when_idle` and `BackgroundExecutor::{timer, scoped}`.
- Some internals cited from the local checkout may differ in 0.3.0. These are marked *(main)*: `Entity::cached`, `BackgroundExecutor::spawn_blocking`, and the "keep held layouts" rule in the line-layout cache.
- `/root/src/gpui-component` (GPUI Kit) pins `gpui = "=0.3.0"` (`Cargo.toml:63`).

Paths below are relative to `/root/src/zed/crates`, `/root/src/gpui/crates/gpui/src` or `/root/src/gpui-component/crates`.

---

## 1. GPUI performance model and idioms

### 1.1 When GPUI draws
- **Demand-driven frames.** The platform frame callback (`window.rs:1959-2110`) draws only when there is demand: the invalidator is dirty, a forced render, `on_next_frame` callbacks, a present that's still pending, high-rate input, or a scene animation. An idle window draws nothing. That's the 0 fps idle gate in PLAN §5.1.
- **Throttling.**
  - `minimum_frame_interval` (`window.rs:1422`) takes the largest of three optional intervals: inactive window, low-power mode, and thermal state Serious/Critical.
  - `FramePacer` (`window.rs:1393`) holds a 1 ms tolerance. It corrects late callbacks by up to ¼ interval, and restarts the cadence after longer stalls, so there are no catch-up bursts.
  - After high-rate input (at least 60 inputs/s measured over a 100 ms window) it keeps presenting for 1 s, so the display doesn't downclock (`InputRateTracker`, `window.rs:1449`).
- **`cx.notify()`** (`app.rs:3348`) marks every window currently showing that entity as dirty. The next frame then **re-renders the whole window tree from the root**: every view's `render()` runs again, except for *cached* views that weren't notified (§1.2). Notify is cheap, but the frame it triggers is as expensive as everything visible. Granularity comes from cached view boundaries, not from notify.
- **`window.refresh()`** (`window.rs:2762`) dirties the whole window and is a no-op during a draw. `window.request_animation_frame()` (`window.rs:3016`) is only `on_next_frame(notify(current_view))`, so it re-renders the **current view** next frame. Keep animated elements inside small views. `on_next_frame` also wakes the platform frame source explicitly (`window.rs:2996`).
- **Re-entrancy (Windows).** A frame request that arrives while a draw is on the stack (a nested Win32 message pump) is deferred, not nested (`window.rs:1986-2010`). Don't pump platform events from inside render or paint.

### 1.2 Cached views: the main tool for limiting re-render
- `AnyView::cached(style)` (`view.rs:42`), and `Entity::cached(style)` *(main)* (`view.rs:249`), wrap an entity-backed view.
  - When it isn't dirty, GPUI skips its render, layout and prepaint and **replays last frame's paint**.
  - It's invalidated by `notify` on that entity. `mark_view_dirty` also dirties the dispatch-tree ancestors (`window.rs:2594`).
- **Caveat** (doc comment on `view.rs:249-257`): a cached view is laid out from the supplied `style` and **is not measured from its contents**. It needs a definite size, such as `size_full()` or `flex_1()`. You can't cache intrinsic-height rows such as chat bubbles this way.
- **Zed's use:**
  - Every dock panel is cached with `v_flex().size_full()` (`workspace/src/dock.rs:1356`).
  - Every pane item is cached (`workspace/src/pane_group.rs:536`).
  - So a streaming agent panel doesn't re-render the editor panes, and the reverse.
- **For us:** cache the sidebar, the session list, the terminal panel, the git panel and the title bar as separate entities. The transcript re-renders every frame while streaming, so its cost must be bounded by the virtual list (§1.4).

### 1.3 Text layout caches
- **Two-frame cache.** `LineLayoutCache` (`text_system/line_layout.rs:1028`) keeps two maps, previous frame and current frame, for both shaped lines and wrapped lines. It's keyed by text, font size, runs and wrap width.
  - A line used in frame N can be reused in N+1.
  - A line not used in N+1 is dropped at `finish_frame` (`line_layout.rs:1176`). The only exception *(main)* is a layout whose `Arc` is still held elsewhere (strong count > 1), which is kept.
  - Text that scrolls out of the overdraw and comes back is **reshaped**.
  - `reuse_layouts` and `truncate_layouts` (`line_layout.rs:1133/1163`) let cached views carry their ranges forward.
- **Keeping it warm:**
  - Hold `ShapedLine`/`WrappedLine` Arcs for settled content you expect to repaint.
  - Keep the text and run splits stable. Any change to runs, such as a highlight span moving, is a new key.
  - Don't rebuild a `SharedString` with different run boundaries every frame.
- **Shaping cost** grows with text length and run count. For a paragraph, every new delta reshapes the whole paragraph (a new key). That's why PLAN §5.3 splits messages into settled blocks plus a live tail.
- **Taffy layout** has its own cache, cleared on font or scale changes (`taffy.rs:235`).

### 1.4 `list` vs `uniform_list`
- **`uniform_list`** (`elements/uniform_list.rs:23`) measures one item and assumes every row is that height.
  - Use it for pickers, file lists and the git panel (Zed uses it in `git_ui/src/git_panel.rs:8320,8865`).
  - `UniformListScrollHandle::scroll_to_item(ix, ScrollStrategy)` and `scroll_to_bottom`.
- **`list(ListState, render_item)`** (`elements/list.rs:23`) handles variable heights. It keeps a `SumTree<ListItem>` of measured or unmeasured heights.
  - `ListState::new(count, ListAlignment, overdraw)`. `ListAlignment::Bottom` is the chat-log mode.
  - Each frame it renders **only visible items plus overdraw** and calls `render_item` for each of them. It does not cache elements between frames, only heights.
  - Mutations:
    - `splice(range, count)` and `splice_focusable` (keeps an off-screen focused row rendered).
    - `remeasure_items(range)` re-measures and keeps the absolute anchor. Use it for streaming growth.
    - `remeasure()` is proportional. Use it for font or width changes.
    - `reset` drops scroll events until the next paint.
  - Hints: `with_uniform_item_height(h)` pre-sizes unmeasured rows for the scrollbar. `measure_all()` measures everything on the first frame, which is expensive.
  - Scroll API:
    - `scroll_to(ListOffset{item_ix, offset_in_item})`.
    - `scroll_to_reveal_item`, which pauses follow.
    - `scroll_to_end()`, which anchors at `item_count`, so the bottom of a still-growing last item stays visible.
    - `logical_scroll_top()` for saving position.
    - `bounds_for_item`, `item_is_above_viewport` and `item_is_below_viewport`.
  - Scrollbar drags: call `scrollbar_drag_started`/`ended`, which freezes max offset while overdraw items get measured.
- **Follow-tail** (`list.rs:100-140`, `set_follow_mode(FollowMode::Tail)`):
  - The state is `Tail{is_following}`.
  - Any scroll with a positive delta (the user scrolling up) stops following (`list.rs:921`).
  - Explicit `scroll_to` before the end stops it.
  - Layout restarts following when the view reaches the bottom and the anchor isn't provisional (`list.rs:1274`).
  - Dragging the scrollbar to the frozen end resumes it (`list.rs:1451`).
  - `pause_following_tail()` freezes position but resumes at the bottom. Use it when something other than streaming grows a row, like a disclosure.
- **Measurement readiness:** `set_item_measurement_readiness(|ix, cx| bool)` marks a height as provisional, to retry later. Zed returns false while a row's Markdown is still parsing, so follow-tail and anchors don't lock onto a stale height (`agent_ui/src/conversation_view.rs:1720-1731`). The consumer must request a frame when it becomes ready.
- **Scroll handler:** `set_scroll_handler` gets `ListScrollEvent{visible_range, count, is_scrolled, is_following_tail}`.
  - It runs while the state's `RefCell` is borrowed.
  - Zed **defers** reading `logical_scroll_top()` with `cx.defer` to avoid a double-borrow panic (`agent_ui/src/conversation_view/thread_view.rs:1431-1447`). We must do the same.

### 1.5 Threads, executors and foreign threads
- **APIs:**
  - `cx.spawn(async move |this, cx| …)` runs on the foreground. `cx.spawn_in(window, …)` does the same with window access.
  - `cx.background_spawn(fut)` and `cx.background_executor().spawn` run on the pool.
  - `.timer(d)` is an async sleep.
  - `BackgroundExecutor::scoped` is in 0.3.0. `spawn_blocking` is *(main)*.
  - `ForegroundExecutor::spawn_when_idle(timeout, fut)` and `idle_time_remaining()` run low-priority UI-thread work (`executor.rs:398-426`).
- **Tasks** cancel on drop. Store `Task<()>` in a field to keep it alive, and reassign it to cancel the previous one. That's the standard debounce. For example, `git_panel.rs:5950` waits on `UPDATE_DEBOUNCE` (50 ms) and then updates, and replacing the field cancels the earlier task.
- **Foreign thread → UI:**
  - Push into a futures or async channel from the thread.
  - On the UI side, a `cx.spawn` loop awaits `rx.next()` and calls `this.update(cx, …)`. Awaiting the receiver wakes the foreground dispatcher.
  - Zed's terminal does exactly this with alacritty's event-loop thread (`terminal/src/terminal.rs:1417`).
  - Batch inside the loop (§6): process the first event immediately, then collect for a few ms.
- **Throttled timers:** Zed's agent text reveal is a `cx.spawn` loop that does `background_executor().timer(16ms)` and then updates. It doesn't use `request_animation_frame` (`acp_thread/src/acp_thread.rs:6243-6270`). Either works. Timers stop when the buffer is drained, so there's no idle cost.

### 1.6 Images and SVG
- **Images:**
  - `img()` resolves through the asset cache. An `image_cache(provider)` element (`elements/image_cache.rs:10`) scopes a cache for its children.
  - Atlas tiles that aren't painted in a frame are freed unless something still holds the image (`window/image_atlas.rs:170`), *(main)*.
  - Zed "claims" images per thread entry so scrolled-away images aren't evicted and re-decoded (`acp_thread.rs:3969-3972`, `claim_images` at `:6274`).
- **SVGs** are rasterized per size into the sprite atlas (`svg_renderer.rs`). Keep icon sizes to a small fixed set, so each icon rasterizes only once per size.

---

## 2. Animation

- **Tweens.** `Animation::new(d).with_easing(f).repeat()/repeat_synced()/with_max_fps(n)/with_steps(n)` (`elements/animation.rs:14-90`), applied with `el.with_animation(id, anim, |el, t| …)` or `with_animations(id, vec, |el, ix, t| …)`.
  - State is keyed by element id. A new id restarts the animation.
  - `with_max_fps` caps re-render rate for cheap pulses.
  - `cx.reduce_motion()` renders the end state (oneshot) or the start state (repeat), and schedules no frames (`animation.rs:90,140-145`).
- **Springs** (`spring.rs`):
  - `SpringConfig{stiffness, damping, mass}` with an analytic step. It's frame-rate independent and keeps velocity when retargeted (`spring.rs:43`).
  - `canonical()` gives (ω₀, ζ).
  - `settle_time(state, target, ε)`. Default ε is 0.001.
  - `el.with_spring(id, SpringAnimation::new(cfg).to(target).from(initial), |el, v| …)` (`animation.rs:180-215`) keeps the spring state under the element id. Retargeting mid-flight is smooth.
  - Targets can be `f32`, `Pixels`, `Rems` or `bool`. A bool gives an `AnimationPhase` that can overshoot 0..1, with `interpolate(_clamped)`.
  - `SpringPlayback::{Running, Paused, Stopped, Completed, Cancelled}`.
  - `sampled_easing(cfg, ε)` (`spring.rs:538`) turns a spring into a (duration, easing) pair for `Animation`. That form restarts on retarget.
  - Mapping PLAN §5.6: a "critically damped ≈0.30 s" spring is ζ = 1. Pick ω₀ so that `settle_time ≈ 0.3 s`.
- **Easings:** `linear`, `quadratic`, `ease_in_out`, `ease_out_quint()`, `bounce` and `pulsating_between` (`easing.rs` in main; `animation.rs` in 0.3.0).
- **Zed hardly animates.**
  - `ui/src/styles/animation.rs` defines `AnimationDuration` Instant 50, Fast 150 and Slow 300 ms. Its `animate_in` helper slides 40 px with `ease_out_quint` and fades from 0.4 opacity.
  - Real uses are spinners, pulsing labels (`LoadingLabel`: a 1 s reveal, then dots in 4 steps per second, at `ui/src/components/label/loading_label.rs:85-95`) and 2 s pulses.
  - **Disclosures, thinking blocks, tool cards and new messages all snap.** No height animation, no fade-in of streamed text, no shared-element motion.
  - Our motion polish has to come from gpui-component or from our own code.
- **What we must build or borrow:**
  - **Height reveal** for disclosures: gpui-component `gpui_base::motion::MotionReveal` (`base/src/motion/reveal.rs:11`). It measures the child while collapsed, clips to progress, and skips prepaint and paint at 0, so hidden content leaves tab order and hit-testing. Drive progress with `with_spring` or `transition`.
  - **Mount and unmount fades:** `motion::Presence` (`base/src/motion/presence.rs:28`) gives an exit phase.
  - **CSS-like transitions** to a target value: `motion::transition(id, target, Transition::new(d).easing(..), window, cx)` (`base/src/motion.rs:368`).
  - **Streamed-text fade:** gpui-component `TextViewMotion::with_stream_fade(d).with_stream_fade_stagger(s)` (`base/src/text/stream_fade.rs`).
    - It ticks at 33 ms (about 30 fps, `base/src/text/state.rs:50`).
    - It compares *rendered* text, so `**bo` turning into bold fades only the changed glyphs.
    - That's close to PLAN's 0.18 s per-word fade. If we keep our own block renderer, we need a reimplementation.
  - **Shared-element flight** (composer → bubble): nothing exists.
    1. Record the composer text's window bounds in prepaint.
    2. Insert the bubble with `opacity(0)`.
    3. On the next frame, read the bubble's bounds from `ListState::bounds_for_item`.
    4. Paint an `anchored`/`deferred` overlay that springs between the two rects.
    5. Then reveal the real bubble.
    All of this happens in one root-level overlay view.
- **Rule:** while any spring is unsettled, `request_animation_frame` once per frame from the animating view. Stop when settled, or idle CPU won't reach 0.

---

## 3. Agent panel streaming (Zed `acp_thread` + `agent_ui`)

### 3.1 Data model
- **Entries.** `AcpThread` holds `entries: Vec<AgentThreadEntry>` (`acp_thread.rs:608`): user message, assistant message, tool call, and so on.
  - An `AssistantMessage` is `chunks: Vec<AssistantMessageChunk>`, with variants `Message` or `Thought` (`:443-473`).
  - Each chunk's trailing text block owns an `Entity<Markdown>`.
- **Events** are emitted per entry: `NewEntry`, `EntryUpdated(ix)`, `EntriesRemoved(range)`, `Retry`, `Stopped`… (`:4093`).
- **The view reacts by entry index** (`conversation_view.rs:2110-2170`):
  - `NewEntry` → `splice_focusable(ix..ix, [focus])`.
  - `EntryUpdated(ix)` → `entry_view_state.sync_entry(ix)` plus `list_state.remeasure_items(ix..ix+1)`.
  - `EntriesRemoved` → `splice(range, 0)`.
  - **Invalidation is one row**, and this is the pattern to copy.
- **Per-row UI state** lives in a separate `EntryViewState` entity keyed by entry index: editors for diffs and user messages, scroll handles for thinking blocks, and expanded sets (`agent_ui/src/entry_view_state.rs`).
- **Generating indicator.** The "generating" spinner is a **synthetic last list row**, spliced in and out when generation starts and stops (`thread_view.rs:9040-9048`, render at `:7817-7835`). It isn't an overlay, so follow-tail treats it as content.

### 3.2 Text and thinking deltas
- **Ingest:** a chunk appends to the source content blocks. The *display* is paced by `StreamingTextBuffer` (`acp_thread.rs:4030-4062`).
  - A tick runs every **16 ms**.
  - Each tick reveals `ceil(pending_bytes / 200 ms × 16 ms)` bytes, so everything pending appears within about **200 ms**.
  - The rate is recomputed on every new delta (`:6188-6220`).
  - Each tick calls `markdown.append(revealed)`, cut on char boundaries but not word or Markdown boundaries.
- **Flushes and target switches:**
  - Switching target (thought → message, or to another chunk) flushes the old buffer instantly (`:6205`).
  - `push_entry` flushes before adding a new entry (`:6287`).
  - A snapshot replacement drops pending reveal (`:5703-5712`).
- Our PLAN's "Causal Adaptive Drip" is strictly better: it's word-safe, handles stalls and fades. Zed confirms the shape: a pending-bytes cursor over authoritative source, with a timer that dies when drained.

### 3.3 Markdown reparse throttling (Zed `markdown`)
- **Append** (`markdown/src/markdown.rs:1035`) concatenates into a new `SharedString` and calls `parse`. It's a **full reparse of the whole message on a background thread** (`start_background_parse`, `:1290-1440`), not incremental.
- **At most one parse is in flight** (`:1283-1289`). Deltas that arrive meanwhile set `should_reparse`. When the parse lands, one more parse starts with the latest source. Bursts coalesce into about one parse per parse-duration.
- **The parse task** also:
  - resolves code-block languages (async registry),
  - decodes `data:` images,
  - extracts mermaid diagrams,
  - and computes **code block syntax highlights for every block** (`compute_code_block_highlights`, `:1776`).
  Rendering always uses the **last completed** `ParsedMarkdown`, which may lag the source by one parse.
- **Rendering:** `MarkdownElement` (`:2780`) walks the full event list every frame it's rendered, building `StyledText` lines. It keeps `RenderedText{lines, links, image_links, footnote_refs}` (`:5075`) for hit-testing, selection and copy.
- **Deferral:** `MarkdownOptions::defer_parsing` (`:540`) postpones parsing until the first layout. Zed uses `new_deferred` for tool output (`acp_thread.rs:1856,1923`), so offscreen tool results cost nothing.
- **Lesson:** a full background reparse is fine for Zed's message sizes, but O(n) per parse. Our settled-blocks-plus-tail design (PLAN §5.3) avoids that. Keep Zed's two ideas: **one parse in flight with a dirty flag**, and **render the last good parse** so the UI thread never waits.

### 3.4 Tool call cards
- **Layout:** `render_tool_call` (`thread_view.rs:10135`) chooses card layout when the call needs confirmation, is an edit, or is a terminal command. Otherwise it renders a compact line.
- **Collapsing:** a card is collapsible when it has content and needs no confirmation. Open state comes from `EntryViewState`.
- **Status** (`ToolCallStatus`): `Pending`, `InProgress`, `Paused`, `WaitingForConfirmation`, `Completed`, `Failed`, `Rejected`, `Canceled`.
  - A rejected call shows its header but no output body (`thread_view.rs:10415`).
  - A failed or cancelled edit card gets a **dashed** top border (`:12447-12480`).
- **Edit cards** embed a live diff editor once the diff has a revealed range. They show a loading placeholder while `InProgress`/`Pending`. The agent `Diff` entity is `Pending` (streaming, with `reveal_range`) until `finalize()` (`acp_thread/src/diff.rs:309-385`).
- **Settings:** `expand_edit_card` and `expand_terminal_card` both default to `true` (`assets/settings/default.json:1401,1405`).
- **Updates** arrive as `EntryUpdated(ix)` → remeasure that row only.
- **Pending permission card:** when the pending call is scrolled off-screen, a **floating copy** of the card appears, with an up or down arrow pointing to where it is (`thread_view.rs:4978-4990`).

### 3.5 Auto-scroll rules
- **Initial position:**
  - The list is created with `ListAlignment::Top`, overdraw **2048 px** and `FollowMode::Tail` (`conversation_view.rs:1718-1719`).
  - It restores the saved `ui_scroll_position` if it's valid, or else `scroll_to_end()` (`:1743-1751`).
- **Persisting scroll:** the deferred scroll handler saves `logical_scroll_top` to the thread and schedules a save.
- **When following stops:** the user scrolls up, an explicit `scroll_to`, or `scroll_to_reveal_item`. It resumes when the view reaches the bottom again.
- **Disclosure toggles:** expanding a compaction or summary block while following calls `pause_following_tail()` before `remeasure_items`. Then the expansion doesn't yank to the bottom, and the user reads it top-down (`thread_view.rs:5500-5525`).
- **End of turn:** on `Stopped`, if still following, `scroll_to_end()` once more to catch last-frame growth (`conversation_view.rs:2229`).
- **No floating "jump to latest" pill in Zed.** It offers "Scroll to Top/Bottom" in the context menu (`thread_view.rs:9357-9370`), `ScrollOutputToTop/Bottom/PreviousMessage` actions, and line-wise scrolling by 3× line height (`:8825`). gpui-component's `MessageScroller` provides the pill (§9).
- **Thinking blocks** auto-scroll their own inner scroll container to the bottom while auto-expanded (`thread_view.rs:9221-9227`).

### 3.6 Thinking disclosure defaults
- **Setting:** `thinking_display` defaults to **`auto`** (`assets/settings/default.json:1424`). Other values are `preview`, `always_expanded` and `always_collapsed`.
- **`auto`** (`entry_view_state.rs:151-190`):
  - While generating, the *latest* chunk is auto-expanded if it's a `Thought`.
  - When the stream moves past it, it collapses again, unless the user toggled it.
- **`preview`** keeps an auto-expanded block height-capped (`max_h_64`) with a top gradient fade (`thread_view.rs:9285-9310`). A user expand removes the cap.
- **Header:** icon, "Thinking" label, and a disclosure chevron that shows on hover. The whole header is clickable.

### 3.7 Composer, queue and send
- **Sizing:** the composer is an `Editor` in `AutoHeight{min_lines, max_lines}`.
  - The default minimum is **4** lines (`default.json:1437`), and the maximum is 2× the minimum (`agent_settings.rs:296`).
  - An "expanded" mode switches to a full-height editor (`thread_view.rs:9011-9030`).
- **Send:** `send()` only emits `Send`. The thread view snapshots the content, clears the editor and dispatches.
- **Queue:** while busy, messages go to a **queue**. Each queued entry is its own read-only `AutoHeight{1..10}` editor (`thread_view.rs:3083-3118`, `message_queue.rs`), with actions to edit (move back to the composer), send now, and toggle "steer" (interrupt the current turn).
- **Mentions:** `@` inserts a context prefix and opens completions (`message_editor.rs:1069-1110`). Mentions are editor *creases*, atomic chips. `/` triggers slash autocomplete.
- **Paste:** `Paste` and `PasteRaw` are handled separately. Image paste becomes an attachment.

### 3.8 Errors and retry
- **Retry:** `RetryStatus{last_error, attempt, max_attempts, started_at, duration}` (`acp_thread.rs:3874`) renders a warning `Callout`: "Retrying. Next attempt in N seconds (Attempt a of m)." The countdown is computed at render (`thread_view.rs:4173-4215`). A refusal-fallback variant says "Retrying with <model>" and can be dismissed.
- **Terminal errors:** `render_thread_error` (`thread_view.rs:13144`) maps typed errors to specific callouts: rate limit, overloaded, prompt too large, auth required, payment, refusal, and stream error.
- **Lesson:** keep errors typed in `pc-protocol` so each gets its own callout and action.

---

## 4. Markdown

- **Parser:** Zed uses `pulldown-cmark` (`markdown/src/parser.rs:13-23`) with tables, footnotes, strikethrough, task lists, smart punctuation, heading attributes, metadata blocks, GFM, and super/subscript. That's the same choice as our PLAN.
- **Events:** pulldown events are mapped to `MarkdownEvent` with **source byte ranges**, and `root_block_starts` are recorded. Everything (selection, links, search highlights, autoscroll) is in source offsets.
- **Code blocks:**
  - Language comes from the fence info string, first by name or extension, then the first word. A path in the info string is resolved to a language by file extension. There's a fallback language for untagged blocks.
  - Highlighting is tree-sitter, computed in the background parse.
  - Each code block has copy and wrap buttons (`CopyButtonVisibility::{Hidden, AlwaysVisible, VisibleOnHover}`) and a per-block horizontal `ScrollHandle`.
- **Selection and copy:**
  - Selection is a source range on the `Markdown` entity. The element has a focus handle and key context `"Markdown"`, and binds `Copy` and `CopyAsMarkdown` (`markdown.rs:3651-3690`).
  - Copy maps rendered lines back to source. "Copy as Markdown" copies source.
  - The right-click menu carries the selected text and Markdown.
- **Links:** a pressed link is tracked between mouse-down and mouse-up, so a drag doesn't open it. The element exposes an `on_url_click` hook (`:1991`).
- **Images:** `data:` URLs are decoded during parse and cached by source offset.
- **gpui-component's TextView** takes a different approach (§9.3). It reparses **only the last block plus appended text**, which is closer to PLAN §5.3.

---

## 5. Diffs

### 5.1 Data structures (`buffer_diff`)
- **Snapshot:** `BufferDiffSnapshot` holds a `SumTree<InternalDiffHunk>` over the live buffer (`buffer_diff.rs:88,173`). A hunk is a buffer anchor range, a base-text byte range and point range, and word-diff ranges on both sides.
- **Line diff** (`:1266`): `imara_diff` with **Histogram**, then `postprocess_lines`, which is git's slider/indent heuristic. That keeps hunk placement canonical across HEAD and index diffs.
- **Word diff** (`:1341-1371`, `language/src/text_diff.rs:181,383`):
  - Only for hunks with **equal line counts on both sides and ≤ `MAX_WORD_DIFF_LINE_COUNT` = 5** lines.
  - Tokens split on character-class changes, with each punctuation character its own token.
  - Histogram diff over tokens, and adjacent changed ranges are merged.
  - It can be disabled per language.
- **Recalculation off-thread:** `update_diff` returns a `Task<BufferDiffUpdate>` (`:1982`) and reuses unchanged hunks when base and version match. `compare_hunks` (`:1395`) finds the changed range, so the editor invalidates only that range.
- **Staging state** per hunk is `DiffHunkSecondaryStatus` (`:142`): unstaged, partially staged, staged, and two "pending" states. `PendingHunk`/`PendingSense` (`:182-214`) give **optimistic UI**: the hunk shows "staging…" or disappears at once, then reconciles.

### 5.2 Streaming agent edits (`streaming_diff`)
- **Algorithm:** a character-level DP alignment of `old` against a growing `new` (`streaming_diff.rs:112-160`).
  - Scores: insertion −1, deletion −20, and equality 1.8^run (exponent capped at 16).
  - `push_new(chunk)` returns ops that are already final: `Insert/Delete/Keep`. `finish()` backtracks the rest.
  - The matrix is O(old × new), so it's only used on the small range an edit targets.
- **For us:** Pi gives cumulative tool snapshots, so recompute `similar` on a background task per snapshot (latest wins), not a streaming DP.

### 5.3 Rendering
- **Unified view:** the `Editor` renders deleted base text as blocks between buffer rows. Only visible display rows are laid out, so huge diffs stay fast. Uniform line height makes row↔pixel O(1).
- **Split view** (`editor/src/split.rs`): two editors, base text on the left and buffer on the right.
  - Their display maps are linked as **companions**, which insert **spacer blocks** so corresponding rows line up, and they share scroll.
  - `diff_view_style` defaults to **`split`**, with an auto-fallback to unified below `minimum_split_diff_width` = **100 em** (`default.json:426-433`).
  - Toolbar toggles are shared by every diff view (`split.rs:404`).
- **gpui-component's `Diff`** is "inspired by Diffs from Pierre", the library PiChamber's React UI uses (§9.5). Prefer it over porting Zed's editor approach.

### 5.4 Git panel UX
- **Entries:** a `uniform_list` of entries with a staging checkbox per file. Entries can be grouped by none, status or staging, sorted by path or name, and shown as a tree or flat (`git_ui/src/git_panel.rs:127-180`).
- **Rebuilds** of the entry list are debounced **50 ms** (`UPDATE_DEBOUNCE`, `:119`).
- **Commit editor** at the bottom. Amend is two-step: the first invocation loads the last message, the second commits (`:4286-4300`). There are co-author suggestions and stage all / unstage all.
- **Navigation:** Next/Previous entry opens the file in the project diff view.
- **Optimistic state:** per-path pending ops (`:3816`) make checkbox toggles feel instant.

---

## 6. Terminal (`terminal`, `terminal_view`)

- **Model:** `alacritty_terminal::Term` behind a `FairMutex`. alacritty's PTY event loop runs on its own thread and sends events into a futures channel.
- **Batching** (`terminal/src/terminal.rs:1417-1470`):
  - The **first event is processed immediately** for latency.
  - Then it collects for a **4 ms** window, or until **>100 events**.
  - All `Wakeup`s in a batch **coalesce into one**.
  - If nothing arrived, it yields and waits again.
- **Sync:** UI-side events (resize, scroll, selection, and so on) queue in `self.events` and are applied in `sync()` (`:2501`) during render, under one lock. Under the same lock it builds a `Content` snapshot of the visible cells (`make_content`). The element renders from that snapshot and never holds the lock while painting.
- **Resize** (`:2174-2193`): if the last queued event is a resize, it's **replaced** rather than appended, which coalesces drag-resizes. Pixel-only changes that don't alter rows or cols don't resize the PTY. Changing column count resets cwd-history heuristics.
- **Cell rendering** (`terminal_view/src/terminal_element.rs`):
  - `layout_grid` (`:435`) walks cells.
  - **Blank cells are skipped** (`is_blank`, `:1812`).
  - Adjacent cells with equal font, colour, background, underline and strikethrough merge into a `BatchedTextRun` (`:97-147`). Each run is shaped with `shape_line(text, size, runs, Some(cell_width))`, which forces monospace advance (`:160-175`).
  - Backgrounds are collected as `BackgroundRegion`s, merged horizontally then vertically (`:271-400`), and painted as quads before text.
  - Block-element glyphs (▀▄█ and sextants) are drawn as rects on an 8×24 subcell grid, not as font glyphs (`:180-185`). That avoids seams.
- **Scrollback:** default **10,000** lines, maximum **100,000** (`terminal.rs:886-887`).
- **Hyperlinks:** URL and path regex search on hover, throttled to **100 ms or 5 px** of mouse movement (`:1628-1629`). A selection drag needs **2 px** to start (`:1635`).
- **Pipe output:** `write_output` normalizes LF→CRLF for non-PTY output (`:1997`). We need the same for extension `custom()` frames and tool output.

---

## 7. Pickers, docks, focus and actions

- **Picker** (`picker/src/picker.rs`):
  - The delegate trait has `match_count`, `selected_index`, `update_matches(query) -> Task`, `render_match` and confirm.
  - `Picker::uniform_list` for fixed-height rows, `Picker::list` for variable heights (`:457-580`).
  - Each query change starts a new delegate task. The previous one is **dropped, which cancels it** (`:1233-1260`).
  - Confirming while matches are pending calls `finalize_update_matches(query, 16 ms)`: it blocks up to one frame to finish, so Enter acts on fresh results (`:1027-1040`).
- **Docks** (`workspace/src/dock.rs`):
  - The resize handle is **6 px**, centred on the border (offset −3 px), at `:25,1299-1320`.
  - Dragging uses a `DraggedDock(position)` drag payload, handled by a workspace-level `on_drag_move::<DraggedDock>` (`workspace.rs:10525`).
  - **Double-click resets the size** (`:1284`).
  - Sizes are clamped to the available space and persisted per panel (`:386,1219`). Panels have a `min_size`.
  - Each panel body is a **cached view** (§1.2).
- **Focus:**
  - `FocusHandle` per focusable entity, with `.track_focus(&handle)`, `.key_context("Name")` and `on_action(cx.listener(..))`.
  - Actions come from `actions!(namespace, [..])` and are bound with `KeyBinding::new(keys, Action, Some("Context"))`.
  - Dispatch walks the focused element path, so the same key can mean different things in the composer and the transcript.
  - Copy this structure: composer, transcript, terminal and sidebar each get their own key context.
- **List focus:** `splice_focusable` keeps a focused-but-scrolled-away row rendered, so its editor keeps receiving keys.

---

## 8. Theme token structure

- **`Theme`** is `{id, name, appearance, styles}`. `ThemeStyles` holds `{window_background_appearance, system, accents, colors: ThemeColors, status: StatusColors, player: PlayerColors, syntax: Arc<SyntaxTheme>}` (`theme/src/styles/colors.rs:624`).
- **`ThemeColors`** has about 143 flat `Hsla` fields (`colors.rs:15`). They're refinable: partial theme JSON overlays a base. Families:
  - `border*` (plain, variant, focused, selected, transparent, disabled).
  - Surfaces: `background`, `surface_background`, `elevated_surface_background`, `panel_background`, `editor_background`.
  - Elements: `element_{background,hover,active,selected,disabled}` and `ghost_element_*`.
  - Text: `text`, `text_muted`, `text_placeholder`, `text_disabled`, `text_accent`. Icons: `icon*`.
  - Chrome: `tab_*`, `title_bar_*`, `status_bar_background`, `toolbar_background`, `scrollbar_*`.
  - Editor and diff: `editor_*` and `editor_diff_hunk_{added,deleted}_*`.
  - Terminal: `terminal_ansi_*`, including bright and dim variants.
  - Version control: `version_control_{added,deleted,modified,…,word_added,word_deleted}`.
- **`StatusColors`** (`status.rs:10`) is a **triplet per status** (`x`, `x_background`, `x_border`) for conflict, created, deleted, error, hidden, hint, ignored, info, modified, predictive, renamed, success, unreachable and warning.
- **Semantic colours.** Components never use raw colours. `ui::Color::{Muted, Accent, Error, …}` maps to tokens.
- **For `pc-theme`:** generate one typed `Tokens` struct, flat and `Copy`, from PiChamber's CSS variables. Keep the semantic layer (`Color` enum) separate, so components read `cx.tokens().text_muted`-style fields with no string lookups at render time. Map PiChamber diff and terminal palettes into gpui-component's theme for `Diff` and `TextView`.

---

## 9. gpui-component 1.0: what's ready

### 9.1 Lists
- `gpui::list`/`ListState`, used directly, is the right base for the transcript.
- `gpui_base::virtual_list` (`base/src/virtual_list.rs`) needs **pre-known item sizes** passed in. Use it for tables, not chat.

### 9.2 `MessageScroller` (`component/src/message_scroller.rs`)
- **State:** `MessageScrollerState::new(count, cx)` wraps `ListState` with Top alignment, Tail follow and **400 px overdraw** (`:14,63`).
- **API:**
  - `append(n)` and `prepend(n)`. Prepend keeps the scroll anchor, which is what `?before=` paging needs.
  - `splice`, which also remeasures the neighbour and the new last row, because row padding depends on "is last" (`:200-250`).
  - `remeasure_items` and `scroll_to_item/offset/end`.
  - `is_scrolled_up()` and `is_following_tail()`.
  - `with_uniform_item_height(h)` for scrollbar hints.
  - `reset(count)`, which bumps a generation, so a new transcript doesn't inherit the last one's transitions.
- **Element:** `MessageScroller::new(id, state, |ix, window, cx| row)` with:
  - `.jump_button(bool)` (default label "Jump to latest") and a custom renderer,
  - `.with_jump_button_transition(200 ms)`,
  - `.with_bottom_fade(color)` (200 ms),
  - row, list and content styles, and a scrollbar.
- This covers PLAN §5.4's Following/Detached states. "Anchored" (disclosure toggle) still needs `pause_following_tail` from us.

### 9.3 TextView (Markdown/HTML) (`base/src/text/`)
- **Parser:** the `markdown` crate (markdown-rs 1.0, `Cargo.toml:55`), **not pulldown-cmark**.
- **Parsing runs in a background task** with a channel (`state.rs:250`):
  - Appends coalesce, up to **64 updates per parse** (`:45`).
  - An append re-parses **only the last block plus the new text** and splices blocks (`parse_content`, `:1682-1745`).
  - It falls back to a whole parse when needed, for example footnotes.
  - Full replaces under **4 KB** parse synchronously, so the first layout height is exact (`:48`).
- **`set_text`** detects a pure append (new text starts with old) and routes it to `push_str` (`:402-420`).
  - **Feed it the growing message string, or call `push_str(delta)`.**
  - `set_element_text` skips the comparison when the same `SharedString` allocation comes back.
- **Other features:**
  - Stream fade (§2) and selection (`selectable`, `selected_text`, `selected_source_range`).
  - Range highlights, `reveal_range`, and `source_offset_for_point` (needs `hit_testable`).
  - `scrollable(true)` makes it virtualize its own blocks via `gpui::list`. For in-transcript use, keep it non-scrollable inside our list rows.
  - Code blocks take a pluggable highlighter (`CodeBlockHighlighterFn`) and actions (`CodeBlockActionsFn`).
- **Limits and risks:**
  - Last-block reparse can mis-handle constructs that change earlier blocks: setext headings, lazy list continuation, link reference definitions. Check that parity tests cover these.
  - The markdown-rs GFM table and task-list output must match the React renderer's.
  - Whether code is highlighted during streaming (versus on settle) needs checking against PLAN's "plain while streaming" rule. Our highlighter fn can return nothing until the fence closes.

### 9.4 Highlighter
- Feature `syntect` is about 200 languages via two-face/bat syntaxes, regex-based and line-oriented. Feature `tree-sitter` gives fewer languages but structure. **If both are enabled, tree-sitter wins** (`component/Cargo.toml:26-32`).
- **Enable only `syntect`** to match PLAN.

### 9.5 Diff (`component/src/diff/`)
- **Inputs:** read-only and virtualized. `DiffFile::parse(patch)` / `parse_with(options)` take unified patch text (`document.rs:437-444`). `DiffState::new(files)`.
- **Configuration:**
  - `DiffMode::{Split, Unified}` (default Unified).
  - Context, expansion and min-collapsed lines.
  - `DiffInlineUnit::{Word, Character}` for intra-line emphasis.
  - `inline_max_line_length`, and `syntax_max_line_length` (default 1,000 bytes).
  - Per-file collapse, line selection with copy, and conflict resolution.
- **Highlighting:** `with_syntax_highlighter(Fn(lang, text) -> Vec<(Range, HighlightStyle)>)` runs on the **background executor, once per hunk side** (`state.rs:480-496`).
- **Gap:** it takes a *patch*, so to diff two texts we generate a unified patch with `similar` first.

### 9.6 Input and editor
- `input::InputState` with `textarea`/`editor` modes, gutter, search and tree-sitter-backed highlighting.
- The composer should be a multi-line `Input` with auto-grow.
- Atomic mention chips (Zed uses editor creases) are a gap. Check whether gpui-component inline objects can serve, or else render chips as styled ranges and treat them atomically in our key handlers.

### 9.7 Other base pieces
- `gpui_base::motion`: Transition, Spring wrapper, Keyframes, Sequence, Stagger, Presence, MotionReveal, ReducedMotion.
- `auto_scroll.rs`: timer-driven edge auto-scroll during drag-select.
- `overscroll`/`scroll_bounce`, dock and resizable, tooltip, popover, notification.

---

## 10. Top 25 rules for a smooth GPUI chat and IDE app

1. **Idle means zero frames.** No repeating timers or `request_animation_frame` unless something is moving. Check with GPUI's frame profiler.
2. **`notify` re-renders the whole window**, minus clean cached views. Put every heavy, fixed-size region (sidebar, panels, terminal, git panel, title bar) in its own entity rendered with `.cached(style)`.
3. **Cached views need a definite size.** Never cache intrinsic-height rows.
4. **Give each session its own model entity.** Views subscribe to their session only, so a delta in B never re-renders A.
5. **Invalidate per row:** `splice` on insert and delete, `remeasure_items(ix..ix+1)` on growth. Never `reset` during streaming.
6. **Transcript:** `ListState` with `FollowMode::Tail` and 400–2048 px overdraw. Restore position by `ListOffset`, and fall back to `scroll_to_end()`.
7. **Use `set_item_measurement_readiness`** to keep heights provisional while a row's Markdown parse or highlight is pending, and request a frame when it lands.
8. **Call `pause_following_tail()` before any user-initiated expansion**, so disclosures don't yank the view.
9. **Defer work inside list scroll handlers** (`cx.defer`). The list state is borrowed there.
10. **Render the generating or typing indicator as a real last row**, so follow-tail includes it.
11. **Parse off the UI thread with one job in flight and a dirty flag.** Render the last completed parse and never block on parsing.
12. **Reparse only the live tail block.** Settled blocks keep their shaped lines (hold the Arcs) so the two-frame line cache doesn't drop them.
13. **Keep text runs stable.** A changed run split or colour is a new shape. Apply highlights when a block settles, not per delta.
14. **Pace reveal on a timer that dies when drained.** Zed reveals all pending bytes within 200 ms at 16 ms ticks. We add word-safe boundaries and fades.
15. **Flush pending reveal on barriers**: target switch, new entry, snapshot replacement.
16. **Foreign threads talk to the UI only through channels**, drained by a `cx.spawn` loop. Process the first item immediately, then batch for about 4 ms or about 100 items, and coalesce wakeups.
17. **Debounce by replacing a stored `Task`**: 50 ms for list rebuilds, 100 ms for hover scans. Dropping the old task cancels it.
18. **Terminal:** snapshot cells under one lock in `sync`, and paint from the snapshot. Batch same-style runs, skip blanks, merge background rects, and draw block glyphs as rects.
19. **Coalesce resizes in the queue**, and ignore pixel-only changes that don't change rows or columns.
20. **Pickers:** an async match task per query, cancelled by drop. On confirm, finish pending matching with a 16 ms budget.
21. **Diffs:** histogram line diff with slider post-processing. Word diff only for equal-line-count hunks of ≤5 lines. Highlight per hunk side in the background. Split view with spacer alignment, falling back to unified below 100 em.
22. **Optimistic UI everywhere:** staged hunks, queued messages, sent bubbles. Reconcile with the server afterwards.
23. **Animate with keyed springs** (`with_spring`), which keep velocity on retarget. Respect `reduce_motion`. Use `MotionReveal` for height and `Presence` for exit. Build shared-element flight as a root overlay.
24. **Use typed errors with dedicated callouts**, plus a retry countdown computed at render, not a ticking timer per second unless it's visible.
25. **Store per-row UI state (open, closed, scroll handles) in a view-state entity keyed by stable IDs**, separate from data, so it survives session switches and re-projection.
