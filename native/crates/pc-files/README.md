# pc-files

The non-UI half of the native Files panel and editor (PLAN N2.9): wire
models for `/api/fs/*`, blocking typed routes on `pc_client::HttpClient`,
and pure models for the tree, open tabs, the open document and its guarded
save. No UI framework, no timers, no threads; the views run the calls on
`pc_client::Workers`, own the timers, and feed results back into the models.

## What it mirrors

| Module | Source (under `packages/`) |
|---|---|
| `model.rs` | `web/server/lib/fs/routes.js` responses; `web/src/api/files.ts` and `ui/src/lib/api/files-errors.ts` decoding |
| `api.rs` | `web/src/api/files.ts` (`createWebFilesAPI`), `ui/src/lib/fsApi.ts`, `readFileEntry`/`readFileStat` in `FilesView.tsx` |
| `path.rs` | `views/files/filesViewModel.ts`, `fileTreeStatus.ts` (`toRootRelativePath`) |
| `classify.rs` | `ui/src/lib/fileTypes.ts` (via `toolHelpers`), `filesViewModel.ts` (line endings, `MAX_VIEW_CHARS`, preview kinds), `loadFileDocument.ts` |
| `tree.rs` | `useFilesTree.ts`, `filesViewModel.ts` (`sortNodes`), `FilesTreePanel.tsx`, `FilesView.tsx` (`ensurePathVisible`) |
| `tabs.rs` | `ui/src/stores/useFilesViewTabsStore.ts`, `FilesView.tsx` (`handleCloseFile`, `getNextOpenFile`), `useDirtyFileNavigation.ts` |
| `editor.rs` | `FilesView.tsx` (load, save, conflict), `useFileEditorSave.ts`, `fileEditorAutosave.ts`, `fileRevisionCache.ts`, `useFileStatReconciliation.ts` |
| `search.rs` | `useFilesViewSearch.ts` |
| `goto.rs` | `views/GoToLineDialog.tsx`, `useFileEditorNavigation.ts` |
| `status.rs` | `fileTreeStatus.ts` |
| `collate.rs` | `String.prototype.localeCompare` (same rules as `pc-git`) |

Ported tests: `filesViewModel.test.ts`, `fileTreeStatus.test.ts`,
`loadFileDocument.test.ts`, `fileLineEndings.test.ts`,
`toolHelpers.binary.test.ts`, `fileRevisionCache.test.ts`,
`useFileEditorSave.test.tsx` (authority and conflict cases),
`useFileStatReconciliation.test.ts`, `useFilesTree.test.ts` (the cases that
do not need React: policy, failure isolation, stale completions, polling
overlap, no-op refresh, root children), and the Windows cases of
`useFilesViewTabsStore.windows.test.ts`. `tests/http.rs` runs `FilesApi`
against a scripted local server.

## Endpoints

Every call sends `?directory=<workspace root>`; the server resolves paths
against it and rejects paths outside it (400, or 403 `os-permission`).
Errors are `{ "error": "text" }` (list errors add `reason`); they arrive as
`ClientError::Server { status, message, .. }`. `FsErrorKind::of` classifies
them: 403 permission, 404 not found, 409 revision conflict, 400 "not a
directory" / "not a file".

| Method and path | Query / body | Response (`pc_files` type) | Rust method |
|---|---|---|---|
| GET `/api/fs/home` | | `{ home, pichamberDataDir }` (`FsHome`, trimmed) | `fs_home` |
| GET `/api/fs/list` | `path`, `respectGitignore=true?` | `{ path, entries: [{ name, path, isDirectory, isFile, isSymbolicLink }] }` (`FsListing`); 404 `Directory not found`; `entries` missing is a decode error | `fs_list` |
| GET `/api/fs/stat` | `path`, `knownRevision?`, `optional=true?` | `{ path, isFile, size, mtimeMs, revision, exists }` (`FsStat`); missing with `optional`: `{ path, exists: false }`; otherwise 404 | `fs_stat`, `fs_stat_optional` |
| GET `/api/fs/read` | `path` | `text/plain` body; revision in the `x-pichamber-file-revision` header (`FileRead`) | `fs_read` |
| POST `/api/fs/write` | `{ path, content, expectedRevision?, overwrite? }` | `{ success, path, revision, noop? }` (`FsWriteResponse`); 409 `{ error, reason: "file-revision-conflict", path, exists, currentRevision }` becomes `WriteError::Conflict` | `fs_write` |
| POST `/api/fs/mkdir` | `{ path }` | `{ success, path }` (`FsMutationResponse`) | `fs_mkdir` |
| POST `/api/fs/delete` | `{ path }` | `{ success, path }` | `fs_delete` |
| POST `/api/fs/rename` | `{ oldPath, newPath }` | `{ success, path }` | `fs_rename` |
| POST `/api/fs/reveal` | `{ path }` | `{ success, path }` | `fs_reveal` |
| GET `/api/fs/raw` | `path` | bytes (images, PDFs) | `fs_raw` |
| GET `/api/fs/find` | `directory`, `query`, `limit`, `includeHidden`, `respectGitignore`, `type` | `{ files }` | `pc_client::HttpClient::find_files` (see `search.rs`) |

Deadlines: reads 30 s with the one transient retry; mutations 60 s and
never retried (a lost reply does not mean nothing happened; re-list and
re-stat after `Timeout`/`Network`).

### The save protocol

Cooperating writers send the revision they read as `expectedRevision`
(`v1:<size>:<mtimeMs>[:<sha256>]`, an opaque string compared exactly).
`null` means create-only; `overwrite: true` is the explicit force path;
omitting the field is a legacy unconditional write. Identical content is a
`noop` that never conflicts. `WriteOptions::guarded` is
`buildGuardedWriteOptions`; `WriteOptions::create_only` is the New File
flow.

## Not ported, and why

- **Outside-workspace files** (`allowOutsideWorkspace`, `outsideFileGrant`,
  editor-only mode): a browser/Electron mechanism. The native client opens
  files inside the project root only.
- **`fs/home` caching, `pick-directory`, `clone`, `exec`, `serve`,
  `project-icon`**: not used by the Files panel (`fsApi.ts` callers
  elsewhere: project picker, setup).
- **`optional=true` reads and `fs/raw?download=true`**: used by config
  readers and the browser download action; the native Save As belongs to
  the app shell. Use `fs_raw` for bytes.
- **Diagram (Draw.io) editing, Markdown/HTML/JSON preview rendering**:
  `classify::text_preview` says which preview a path has; rendering belongs
  to the views and `pc-markdown`. The Draw.io save path in React duplicates
  the text save; the same `Editor` save flow covers it (`draft` = XML).
- **Per-file view-mode memory** (`textModesRef`, localStorage `md/html/json`
  modes): view state, not data.
- **Roots' 90-day expiry and runtime snapshots** of the tabs store:
  `FilesTabs` is per runtime (create one per runtime key) and
  `FilesTabs::sanitize` applies the caps and root checks; the expiry needs a
  wall clock the model does not own.
- **CodeMirror sync retry loop** of `useFileEditorNavigation`: only the
  decision (`goto::next_step`) and the cursor math (`goto::resolve_cursor`)
  are ported.

## Deliberate differences from React

- **Failure is not empty.** React's `listLocalDirectory` and `searchFiles`
  answer `[]` on failure; here every failure is an error, and the tree keeps
  the last good listing beside the error (`DirState::Failed`), like
  `loadErrorsByDir`.
- **Read size.** React reads without a limit. `fs_read` refuses files over
  32 MiB (`ReadError::TooLarge`) before downloading, and a text over
  `MAX_VIEW_CHARS` (200 000 UTF-16 units) opens truncated and read-only, as
  in React.
- **Revision of a read.** The revision header is not exposed by
  `pc-client`; `fs_read` takes it from a `stat` before and after the
  download and accepts it only when both agree (see below).
- **Conflict body.** `ClientError` drops the 409 body's `currentRevision` /
  `exists`; `fs_write` fetches them with one `stat?optional=true`. If that
  stat fails the conflict is reported as `exists: true` with no revision
  (the dialog's Reload then surfaces the real error).
- **Directory selected as a file.** React detects it by an `EISDIR`
  message; the server actually answers 400 `Specified path is not a file`,
  so the native check uses that status/message (`FsErrorKind::NotFile`).
- **Tree keyboard navigation** does not exist in React; `tree::navigate`
  implements the standard tree view keys.
- **Tabs**: React has no preview tab, pinning or reordering; none here.
- **Go to line** also accepts `line:col` (React ignores everything after the
  number).

## Wiring notes

See the report that accompanied this crate for the call-by-call guide;
the short version:

- Every `FilesApi` call blocks: run it on `Workers`, never on the UI
  thread. Take the ticket (`FilesTree::begin_load`, `Editor::select`,
  `Editor::begin_save`, `SearchModel::fire`) on the UI thread, run the call
  on a worker, and give the result back to the same model on the UI thread
  with the ticket. A `Stale`/`Dropped` outcome means do nothing.
- One failed directory, search or file never clears another; render
  `DirState::Failed`, `SearchView::failed` and `DocState::Failed` as errors
  with a retry.
