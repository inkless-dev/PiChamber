# Native packaging (Linux and Windows)

Packages the GPUI client with a pinned Node runtime and the PiChamber server, so local mode works
without a Node install. macOS is out of scope. Ticket N2.13.

Outputs:

| OS | Artifact | Tooling |
|---|---|---|
| Linux x64 | `pichamber-native_<version>_amd64.deb`, `PiChamber-Native-<version>-x86_64.AppImage` | `dpkg-deb`, appimagetool 1.9.1 |
| Windows x64 | `PiChamber-Native-<version>-win-x64-setup.exe` (NSIS, per-user, no admin) | `makensis` |

The deb is named `pichamber-native` and installs under `/opt/pichamber-native`, so it does not
collide with the Electron app's `pichamber` package.

## Bundle layout

`pc-app/src/local_server.rs` looks for `resources/` next to the executable, so every format carries
the same tree:

```
pichamber-native[.exe]            release binary
resources/
  node/bin/node                   Node (Windows: resources\node\node.exe), official build, LICENSE in licenses/
  web/                            packages/web runtime files
    bin/cli.js ...                the CLI the app runs: node cli.js serve --foreground --port N --quiet
    server/ plugins/ public/ package.json LICENSE
    node_modules/                 production dependencies only, flat (hoisted), host platform only
  icons/                          Linux: 16..1024 px PNGs; Windows: icon.ico, 256x256.png
licenses/                         PiChamber-LICENSE, node-LICENSE, THIRD_PARTY_NOTICES.md
pichamber-native.desktop          Linux only
VERSION
```

Where that lands:

- **.deb**: `/opt/pichamber-native/{pichamber-native,resources,VERSION}`, `/usr/bin/pichamber-native`
  (symlink; `current_exe()` resolves it, so `resources/` is found), desktop entry in
  `/usr/share/applications`, icons in `/usr/share/icons/hicolor/<size>/apps/pichamber-native.png`,
  licenses in `/usr/share/doc/pichamber-native`.
- **AppImage**: the AppDir root holds the same tree; `AppRun` execs `pichamber-native` beside it.
  Needs `libfuse2` at run time (or `--appimage-extract-and-run`).
- **Windows installer**: `%LOCALAPPDATA%\Programs\PiChamber Native` (per user), Start menu shortcut,
  uninstaller, HKCU uninstall entry. User data (`~/.config/pichamber`, shared with the Electron
  app) is never touched by install or uninstall.

The web UI (`packages/web/dist`, the vite build) is deliberately not bundled: the native client only
uses the server's API. The server serves a 404 for static paths when `dist` is absent. This also
skips the vite build and the UI dev dependencies.

## Pinned inputs (`versions.env`)

- Node 24.24.0 (the `.nvmrc` line; the server needs >=22.19.0). Each download is checked against the
  pinned SHA-256 **and** must appear in the live `https://nodejs.org/dist/v<ver>/SHASUMS256.txt`.
- bun 1.4.2 for the dependency install (CI installs it; locally use the version in `package.json`).
- appimagetool 1.9.1, SHA-256 pinned. appimagetool publishes no checksum file for that release, so
  the pin was computed from the release asset when it was added (trust on first use); re-pin when
  bumping the version.

Server dependencies: `bun install --frozen-lockfile --production --linker hoisted --ignore-scripts
--filter @pi-chamber/web` in a trimmed copy of the workspace (root manifest, `bun.lock`,
`bun-patches`, each `package.json`). That resolves exactly what `bun.lock` pins, without dev
dependencies. node-pty and sherpa-onnx ship prebuilt binaries, so no compiler or install scripts are
needed; node-pty prebuilds for other platforms and pi-tui's macOS binary are pruned.

## Build locally

Linux (needs `bun`, `curl`, `tar`, `xz`, `dpkg-deb`):

```
cd native
cargo build --release -p pc-app
bash packaging/linux/stage.sh     target/release/pichamber-native target/package/stage
bash packaging/linux/build-deb.sh target/package/stage target/package/dist
bash packaging/linux/build-appimage.sh target/package/stage target/package/dist
bash packaging/linux/smoke.sh     target/package/dist/pichamber-native_*_amd64.deb
```

Windows (PowerShell; needs `bun` and `makensis` on PATH):

```
cd native
cargo build --release -p pc-app
packaging\windows\stage.ps1 -Binary target\release\pichamber-native.exe -Out target\package\stage
packaging\windows\build-installer.ps1 -Stage target\package\stage -Out target\package\dist
packaging\windows\smoke.ps1 -App target\package\stage
```

`PC_VERSION` overrides the version (a `native-vX.Y.Z` tag name works); otherwise it is the
workspace version in `native/Cargo.toml`. Downloads are cached in `native/target/packaging-cache`
(`PC_PACKAGING_CACHE` to move it).

## CI

`.github/workflows/native-ci.yml`: `package-linux` (needs `linux`) and `package-windows` (needs
`windows`) run in parallel after the build jobs, only on `native-v*` tags or manual dispatch, and
upload `pichamber-native-linux-x64-packages` and `pichamber-native-windows-x64-installer`.

## What is verified

`smoke.sh` / `smoke.ps1` never open the GUI (`pichamber-native` has no `--help`/`--version`; unknown
flags are ignored and a window would open). They check:

1. The layout `local_server.rs` expects exists (binary, node, `cli.js`, icons, `express`).
2. Linux: the binary's shared libraries resolve (`ldd`; GPUI dlopens Wayland, Vulkan and fontconfig at
   run time, so those are covered by the deb's `Depends`, not by `ldd`).
3. The bundled Node runs `cli.js serve --help` and loads express, ws, node-pty, simple-git, yaml.
4. The bundled server starts (`serve --foreground --port <free> --quiet`, temp data dir) and answers
   `/health` with `status: ok`.

Linux was run locally against the staged dir, the .deb and the AppImage (see the ticket report).
Windows scripts and the NSIS script were written but could not be run on the Linux dev machine; the
`package-windows` job is their first execution, including a silent install, smoke of the installed
copy, and uninstall. Not covered anywhere: launching the GUI from a package, `.desktop` validation,
code signing (installer and exe are unsigned; SmartScreen will warn).

## Updater (out of scope; what it needs)

A GitHub Releases updater needs: (1) a release job that publishes the packages plus a manifest per
platform (version, URL, SHA-256, size, ideally a signature) as release assets; (2) the app polling
the Releases API for the latest non-prerelease `native-v*`, comparing with `VERSION`; (3) Windows:
download the installer, verify the hash, run it with `/S` (it is per-user, so no elevation) and
relaunch; (4) AppImage: replace the file in place (`$APPIMAGE`) or use AppImageUpdate with
zsync metadata (`appimagetool -u`); (5) deb: no self-update, show a link (or ship an apt repo);
(6) code signing, so a hijacked release cannot push arbitrary installers, plus a signed manifest.
`packages/electron/linux-appimage-update.mjs` and `updater-feed.mjs` are references for the feed
format and Linux install-type detection.
