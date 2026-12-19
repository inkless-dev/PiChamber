# PiChamber Native: progress log

Restart point after any context reset: read [`PLAN.md`](PLAN.md), then this file, then continue the "Next" ticket.

## Environment
- Repo: `/root/PiChamber`, branch `native-client`. `origin` is the `inkless-dev` fork, `upstream` is `RyderAsKing`.
- References:
  - `/root/src/opencode` (OpenCode, Rune desktop app in `packages/desktop`)
  - `/root/src/gpui`
  - `/root/src/gpui-component`
  - `/root/rune`
- Rust: `export PATH=$HOME/.cargo/bin:$PATH`. GPUI pins 1.100.0.
- Linux deps installed: `libxkbcommon-dev`, `libxkbcommon-x11-dev`.
- Display: X `:0` with software Vulkan (lavapipe), no GPU.
  - Capture with `DISPLAY=:0 xwd -root -silent > f.xwd`.
  - Convert with `python3 -I /tmp/opencode/conv/xwd2png.py f.xwd f.png`. This is a temporary script; move it into `native/tools/parity`.
- Pushing to `origin` is pre-authorized by the user.

## Status
| Stage | State |
| --- | --- |
| Research and plan | done (2026-12-19) |
| Stage 0: Foundations | not started |
| Stage 1: Instant chat | not started |
| Stage 2: Daily driver | not started |
| Stage 3: Full parity | not started |

## Next
N0.1: workspace skeleton.

## Log
- 2026-12-19: Forked, researched OpenCode Rune, PiChamber, GPUI and gpui-component. Chose GPUI and agreed scope (full desktop parity, Linux + Windows). Wrote the plan. GPUI `hello_world` builds and runs on `:0`. Pi's `fauxProvider` gives key-free scripted streams for fixtures and benchmarks.
