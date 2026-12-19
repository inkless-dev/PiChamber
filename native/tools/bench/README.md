# bench

End-to-end frame-time and idle benchmarks for `pichamber-native` (plan N1.9,
§5.1 zero work at rest, §6.3 smoothness budgets). It starts the release app
with `--frame-log`, drives it, reads the per-frame log back, prints a
markdown table and writes the full results as JSON.

## Usage

```sh
cd native
cargo build --release -p pc-app -p replay-server -p bench
DISPLAY=:0 ./target/release/bench [idle|stream|stream-long|scroll|all]... \
  [--out target/bench/results.json] [--display :0] [--log-dir DIR] \
  [--port 4900] [--speed 1.0] [--long-speed 4.0]
```

With no scenario it runs `idle stream`. The exit status is non-zero when a
gate fails or a scenario errors. Frame logs and app stderr stay in
`--log-dir`, which defaults to `$TMPDIR/pichamber-bench-<pid>`.

The bench runs the prebuilt binaries in `target/release` and does not build
them. Every process it starts is killed and reaped when its scenario ends,
including when the bench panics, because a drop guard owns them. Ctrl-C
skips the guard, so after an interrupted run check for stray
`pichamber-native` or `replay-server` processes.

## Scenarios

All scenarios wait for startup to settle first: at least 2 s, then until the
frame log has been quiet for 1 s (15 s at most).

| Scenario | What it does |
|---|---|
| `idle` | `--detail tools/fixtures/recorded/markdown.rest.json`, then measures 5 s at rest. **Gate (§5.1):** 0 frames and under 1% CPU. |
| `stream` | Starts `replay-server` with a pinned epoch, opens the app on the `markdown` fixture session with `--server`/`--session`, POSTs `/api/pi/sessions/:id/prompt`, polls the session's `isStreaming` until the replay ends, then records 1 s more. |
| `stream-long` | The same with the `long` fixture (about 2,800 frames over 104 s recorded), played at `--long-speed` (4x by default). |
| `scroll` | `--detail long.rest.json`. Moves the pointer into the transcript of the centered window and sends 90 wheel-down then 90 wheel-up clicks 16 ms apart through XTest, then puts the pointer back. `xdotool` isn't installed here, so it uses `python3 -I` with `ctypes` and `libXtst`. It is skipped, not failed, when those are missing. |

## The frame log (`pichamber-native --frame-log <path>`)

One JSON line per `Shell::render` call:

| Field | Meaning |
|---|---|
| `t_ms` | ms since the log was opened at startup (monotonic). |
| `dt_ms` | ms since the previous render began. Under 16.7 means 60 Hz. During streaming it also includes gaps where no data arrived; frames are demand-driven. |
| `render_us` | µs spent inside `Shell::render`: the inbox drain plus building the element tree. It excludes GPUI layout, prepaint, paint and present (see Limits). |
| `drained` | Inbox items applied this frame. Always `null` for now, because `Live::drain` does not return a count. Adding `items: usize` to `live::Drain` and passing it to `frame_log::drain` would fill it in. |
| `remaining` | Items still queued after the drain. A value above 0 means a burst took more than one frame. It is `null` without `--server`. |

Without the flag the hook is one thread-local read per frame. With it, lines
are buffered and a helper thread flushes them 250 ms after the first unflushed
line. The helper blocks on a condvar while nothing is pending, so an idle app
gets no extra wakeups. A kill can lose up to 250 ms of lines, so the bench
waits 600 ms before killing the app.

## Report columns

- **window s**: the measured interval. For streams it runs from the POST to
  1 s after the server reports the replay ended.
- **frames, fps**: renders inside the window.
- **dt p50/p95/p99/max**: nearest-rank percentiles of `dt_ms` inside the
  window. The first frame is excluded because its dt reaches back before the
  window. Max is the longest gap.
- **render p50/p95/p99/max µs**: `render_us` percentiles. The JSON also has
  `render_over_16ms`.
- **gaps >33 ms**: frames that came more than two 60 Hz refreshes after the
  previous one. During streaming many of these are pauses in the recorded
  traffic, not jank.
- **remaining max**: the largest inbox backlog after a drain.
- **CPU %**: `utime + stime` of the app process (all threads) from
  `/proc/<pid>/stat` over the window, as a percentage of one core. Under
  lavapipe the rasteriser threads (`llvmpipe-N`) count toward this.
- The JSON also has `rss_anon_kib` (`RssAnon`, the §6.3 memory metric),
  frame totals and the settle time.

## Caveats

- **Software rendering.** The dev VM's X server has no DRI3, so wgpu runs on
  lavapipe (`llvmpipe`) and painting runs on the CPU. Frame rates and CPU
  while drawing are far worse than on real GPUs. Treat them as trends to
  compare between runs, not absolute numbers (§6.3). The idle gate and
  `render_us` do not depend on the GPU.
- **X11 only.** The scenarios need an X display (`--display`, `:0` by
  default). The app opens a real 1280x800 window that other windows can
  cover. The scroll scenario moves the real pointer, so don't use the display
  while it runs.
- **Clock alignment.** Windows are computed on the app's `t_ms` clock,
  assuming it starts when the bench spawns the app. The real offset is a few
  ms of process startup.
- **Windows.** This is not ported. CPU would come from `GetProcessTimes`,
  memory from the Private Working Set, and wheel input from `SendInput`.
  Process spawning and the frame log work as they are.
- **Replay timing.** The replay server sends frames at their recorded times
  (scaled by `--speed`), so stream dt follows that arrival pattern.

## Limits of the frame timing

GPUI 0.3 without its `profiler` feature exposes no draw or present timing.
`Window::on_next_frame` and `request_animation_frame` callbacks run at the
start of the next frame request, before that frame's draw, and registering one
creates frame demand. They can't time the current frame without changing the
behaviour being measured, so the hook doesn't use them.

With `gpui-kit`'s `profiler` feature (`gpui/profiler`), GPUI records
`FrameEvent::Draw(FrameTiming)` and `FrameEvent::Present(PresentTiming)`.
These cover dirty time, draw start and end, request_layout, prepaint and paint
phase durations, the platform frame-signal time, the refresh interval, and
present start and end. They are available through `cx.foreground_journal()`.
`Window::frame_duration_snapshot()` gives draw and dirty-to-present
histograms. Enabling the feature in `pc-app/Cargo.toml` is the next step for
true frame-time numbers. It was out of scope for this ticket.
