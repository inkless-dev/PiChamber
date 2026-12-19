# Third-party notices

PiChamber Native is MIT licensed. It contains code ported from the projects below.

## OpenCode (Rune desktop)

Source: https://github.com/anomalyco/opencode (`packages/desktop`).
Ported: `crates/pc-stream/src/pacer.rs` and `crates/pc-stream/src/snap.rs` (from `crates/session-view/src/line_reveal/drip.rs` and `snap.rs`).

```
MIT License

Copyright (c) 2026 Anomaly

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Dependencies

`gpui`, `gpui_platform` (Zed Industries) and `gpui-component`/`gpui-kit` (Longbridge) are Apache-2.0 dependencies. Zed application code (GPL-3.0) is used as a behaviour reference only; no code is copied (docs/plans/native/PLAN.md §10a).

`pc-markdown` statically links Oniguruma (BSD-2-Clause, K. Kosako) through the `onig` and `onig_sys` crates (MIT), built from the bundled C source.
`pc-terminal` uses `alacritty_terminal` and `vte` (Apache-2.0).
