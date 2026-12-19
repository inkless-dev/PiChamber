# pc-store

Local client state for the native app, the counterpart of the React
stores' `localStorage` persistence. Small JSON documents, atomic writes, a
background writer. No UI dependency.

## API

| Item | Purpose |
|---|---|
| `default_dir() -> Option<PathBuf>` | `<data dir>/native-state`; data dir is `PICHAMBER_DATA_DIR`, else `~/.config/pichamber` (`USERPROFILE` on Windows), same rule as `pc-app` `local_server::data_dir` |
| `Store::open(dir) -> io::Result<Store>` | Create the dir, delete leftover `.<name>.json.tmp-*` files. `Clone` shares revision state |
| `Store::load(name) -> Result<Option<Value>, LoadError>` | `None` = missing; `Unreadable` (I/O) and `Malformed` (bad JSON) are separate errors and never touch the file |
| `Store::quarantine(name) -> Result<Option<PathBuf>, WriteError>` | Explicitly move a document to `<name>.corrupt-<unix ms>.json` |
| `Store::write(name, revision, &Value) -> Result<WriteOutcome, WriteError>` | Atomic replace; `Stale` if a higher revision was already applied |
| `Writer::new(Store)` | One background thread. `Drop` writes everything pending |
| `Writer::save(name, revision, Value) -> Result<bool, WriteError>` | Non-blocking; coalesces per document (latest wins); `false` if older than the queued save |
| `Writer::flush(name, timeout) -> Result<(), FlushError>` | Block until saved data for `name` is on disk. `Timeout` or `Failed(msg)` |
| `Writer::flush_all(timeout)` | Same for every document, one shared deadline |
| `Writer::status(name) -> DocStatus` | `pending`, `last_error`, `written_revision` for UI display |
| `validate_name` | 1..=64 chars of `[A-Za-z0-9_-]`, not a Windows device name |

## File layout

```
<dir>/<name>.json                   current document
<dir>/<name>.corrupt-<ms>.json      kept-aside malformed data (only on explicit quarantine)
<dir>/.<name>.json.tmp-<pid>-<n>    in-flight write; removed on open
```

Write = temp file in the same dir, `sync_all`, `rename` over the target
(replaces on Unix and Windows), then fsync of the directory on Unix. A
crash leaves either the old or the new file.

## Revisions

Revisions are per process: the caller keeps a counter per document that
only grows (the zustand store's change counter works). They are not stored
on disk, so the first write after `open` is always accepted. A write with a
revision lower than the last applied one is dropped, equal is applied.

## Wiring notes for pc-app

Add `pc-store = { path = "crates/pc-store" }` to `[workspace.dependencies]`.
Create one `Writer` at startup from `Store::open(default_dir())`; if opening
fails, run without persistence and surface it, do not crash.

On load, handle `Malformed` explicitly: keep running with defaults, and call
`quarantine` before the first save of that document, so the raw data is not
lost (React keeps raw data it cannot parse).

Documents:

- `message-queue-store`: the whole queue as JSON (up to a few hundred KB).
  Call `save` on every change. **Flush before send**: the uncertain
  `deliveryAttempt` marker must be on disk before the send starts, so call
  `save` with the marker then `flush("message-queue-store", ~2s)` before
  the request. If flush returns `Failed` or `Timeout`, the app has
  to decide whether to send anyway; React treats the marker as best effort
  (`createDeferredSafeJSONStorage`), so sending and logging is acceptable.
  Flush from a worker thread, not the UI thread, if the timeout is long.
- `ui-preferences`: small object, including `askBeforeDeletingSession`.
- `composer-drafts`: one object keyed by session id; save on a debounce.
- `recent-models`: list.

Call `flush_all` on quit. `status(name).last_error` can drive a warning
that changes are not being saved.

## Simplifications

- A failed write is not retried; the next `save` of that document is the retry.
- Revisions are not persisted across restarts.
- No file locking: two app instances sharing a directory will overwrite each other.
