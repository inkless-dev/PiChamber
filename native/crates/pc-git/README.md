# pc-git

The non-UI half of the native Git panel (PLAN N2.7): wire models for
`/api/git/*`, blocking typed routes on `pc_client::HttpClient`, and
`GitStatusModel`, a pure view-model that derives what the panel shows.
No UI framework, no timers; the panel runs the calls on
`pc_client::Workers` and feeds results back into the model.

## What it mirrors

| Module | Source |
|---|---|
| `model.rs`, `model_history.rs` | `packages/web/server/lib/git/routes.js` and `service.js` return values; `packages/ui/src/lib/api/types.ts` (Git section) |
| `api.rs`, `api_status.rs` | `packages/ui/src/lib/git/gitStatusHttp.ts` (trait `GitApi`) |
| `api.rs`, `api_history.rs` | `packages/ui/src/lib/git/gitHistoryHttp.ts` (trait `GitHistoryApi`) |
| `status.rs` | `components/views/git/gitStatusPredicates.ts`, `gitChangeDescriptors.ts`; `stores/git/gitStatusAnalysis.ts` (`toStagedStatusFile`, `toUnstagedStatusFile`, `isCleanStatusFile`); `useGitStore.moveStatusPathsOptimistically`; `GitView` `conflictCount` |
| `queue.rs` | `components/views/git/gitIndexMutationQueue.ts` |
| `branches.rs` | `components/views/git/useGitBranchScope.ts` helpers |
| `tree.rs` | `components/views/git/changesTree.ts` |
| `collate.rs` | `String.prototype.localeCompare` and `Array.prototype.sort()` orders |
| `panel.rs`, `strings.rs`, `view.rs` | `GitView.tsx` (groups, commit, sync, revert flows), `ChangesPanel.tsx`, `CommitSection.tsx`, `SyncActions.tsx`, `InProgressOperationBanner.tsx`, `ChangeScopeSelector.tsx`, `GitEmptyState.tsx`, `StashesDialog.tsx`, `MobileGitChrome.tsx` (group config) |

## Endpoints

Every route takes `?directory=<repo or folder>`. Errors are
`{ "error": "<git message>" }` with 400 (missing argument) or 500 (git
failed); `pc_client::ClientError::Server { status, message, .. }` carries
them. Conflicts from merge, rebase, cherry-pick and revert are not errors:
they answer 200 with `{ success: false, conflict: true, conflictFiles }`.

| Method and path | Query / body | Response (`pc_git` type) | Rust method |
|---|---|---|---|
| GET `/check` | | `{ isGitRepository }` (`GitCheckResponse`) | `git_check` |
| POST `/init` | | `{ created }` | `git_init` |
| GET `/status` | `mode=light` optional | `GitStatus`; non-repo: `{ isGitRepository:false, files:[], branch:null, ahead:0, behind:0 }` | `git_status` |
| GET `/primary-root`, `/toplevel` | | `{ root }` | `git_primary_root`, `git_toplevel` |
| GET `/diff` | `path`, `source=unstaged\|staged\|head`, `staged=true` (legacy, sent with `staged`), `context` | `{ diff }` | `git_diff` |
| GET `/range-diff` | `base`, `head`, `path?`, `context?` (three-dot) | `{ diff }` | `git_range_diff` |
| GET `/file-diff` | `path`, `staged=true?` | `{ original, modified, path, isBinary }` | `git_file_diff` |
| POST `/stage`, `/unstage` | `{ paths }` | `{ success }` | `git_stage`, `git_unstage` |
| POST `/revert` | `{ path, scope: all\|working }` | `{ success }` | `git_revert_file` |
| POST `/apply-hunk` | `{ path, patch, action: stage\|unstage\|discard }` | `{ success }` | `git_apply_hunk` |
| POST `/commit` | `{ message, addAll, files?, stageFiles? }` (no amend) | `{ success, commit, branch, summary }` | `git_commit` |
| POST `/commit-summaries` | `{ shas }` | `{ commits: [{ sha, short, subject }] }` | `git_commit_summaries` |
| GET `/branches` | | `{ all, current, branches, defaultBranches? }` | `git_branches` |
| POST `/branches` | `{ name, startPoint? }` (create and check out) | `{ success, branch }` | `git_create_branch` |
| PUT `/branches/rename` | `{ oldName, newName }` | `{ success, branch }` | `git_rename_branch` |
| DELETE `/branches` | `{ branch, force }` | `{ success }` | `git_delete_branch` (see open question 1) |
| DELETE `/remote-branches` | `{ branch, remote? }` | `{ success }` | `git_delete_remote_branch` (same) |
| POST `/checkout` | `{ branch, expectedCurrent?, localOnly? }` | `{ success, branch, previousBranch, currentBranch }`; 409 `{ error, code, currentBranch }` | `git_checkout` |
| POST `/checkout-commit`, `/cherry-pick`, `/revert-commit` | `{ hash }` | `{ success }` / operation result | `git_checkout_commit`, `git_cherry_pick`, `git_revert_commit` |
| POST `/reset-to-commit` | `{ hash, mode: soft\|mixed\|hard, force }` | `{ success }` | `git_reset_to_commit` |
| GET `/log` | `maxCount`, `from`, `to`, `file`, `all=true` | `{ all, latest, total }` | `git_log` |
| GET `/commit-files` | `hash` | `{ files: [{ path, insertions, deletions, isBinary, changeType }] }` | `git_commit_files` |
| GET `/commit-file-diff` | `hash`, `path`, `binary=true?` | `{ original, modified, isBinary }` | `git_commit_file_diff` |
| GET `/stashes` | | `{ stashes: [{ ref, message, relativeTime, hash }] }` | `git_stashes` |
| POST `/stashes/file-counts` | `{ refs }` | `{ counts }` | `git_stash_file_counts` |
| POST `/stash` | `{ message? }` (always `--include-untracked`) | `{ success, created, message, output }` | `git_stash_push` |
| POST `/stash/apply`, `/stash/pop`, `/stash/drop` | `{ ref }` | `{ success, ref }` | `git_stash_apply`, `_pop`, `_drop` |
| POST `/push` | `{ remote?, branch?, options? }` | `{ success, pushed, repo, ref }` | `git_push` |
| POST `/pull` | `{ remote?, branch?, rebase? }` | `{ success, summary, files, insertions, deletions }` (the last two are per-file maps) | `git_pull` |
| POST `/fetch` | `{ remote?, branch? }` | `{ success }` | `git_fetch` |
| GET `/remotes` | | `[{ name, fetchUrl, pushUrl }]` | `git_remotes` |
| GET `/remote-url` | `remote?` (default `origin`) | `{ url }` | `git_remote_url` |
| DELETE `/remotes` | `{ remote }` | `{ success }` | `git_remove_remote` (same as DELETE above) |
| POST `/merge`, `/rebase` | `{ branch }`, `{ onto }` | operation result | `git_merge`, `git_rebase` |
| POST `/merge/abort`, `/rebase/abort` | | `{ success }` | `git_merge_abort`, `git_rebase_abort` |
| POST `/merge/continue`, `/rebase/continue` | | operation result | `git_merge_continue`, `git_rebase_continue` |
| GET `/conflict-details` | | `{ statusPorcelain, unmergedFiles, diff, headInfo, operation }` | `git_conflict_details` |
| GET `/worktrees` | | `{ worktrees: [...] }` | `git_worktrees` |
| POST `/worktrees/validate`, `/worktrees` (201) | `{ mode: new\|existing, ... }` | validation / create result | `git_worktree_validate`, `git_worktree_create` |
| DELETE `/worktrees` | `{ directory, force }` | `{ success }` | `git_worktree_remove` (same as DELETE above) |
| GET `/worktrees/bootstrap-status` | | `{ status, phase, error, updatedAt }` | `git_worktree_bootstrap_status` |

Not covered: `POST /integrate/{plan,conflict-details,cherry-pick-status,run,abort,continue}`
(the "Re-integrate commits" dialog for worktrees; its plan/state bodies are
opaque server objects) and `GET /current-identity` (no client uses it).
GitHub routes (`/api/github/*`) belong to the PR section, not this crate.

### Live refresh

There is no Git event stream and no progress stream for push, pull or
fetch: every route answers once, when git is done. The React panel refreshes
by pulling:

- on open, `ensureAll` refetches what is stale (status after 15 s, log 30 s,
  branches 60 s, remotes 5 min);
- `sessionEvents.requestGitRefresh` hints: a successfully finished `bash`,
  `edit`, `write`, `apply_patch` or `patch` tool part (with the paths it touched),
  a file saved in the Files panel, a composer branch checkout; each refetches
  status silently and drops cached diffs for those paths;
- after every mutation it refetches status (and branches/log where
  relevant); after stage/unstage it waits 15 s (`GIT_RECONCILE_DELAY_MS`)
  to reconcile the optimistic state.

The native panel should do the same from `pc-sync` tool-finished events.

## API in one screen

```rust
use pc_git::*;
let status = client.git_status(dir, false)?;            // GitApi
let mut model = GitStatusModel::new();
let ticket = model.status_ticket();                     // before the fetch
model.apply_status(ticket, status);                     // false: stale, dropped
for group in model.groups() { /* "Staged" / "Changes", entries, collapsed */ }
let counts = model.counts();                            // all/working/staged/untracked/conflicted
let actions = model.actions();                          // commit, sync, fetch, revert_all, ...
model.request_move(dir, &["a.ts"], IndexDirection::Stage); // optimistic + queued
while let Some(m) = model.next_mutation() {             // one request at a time
    let paths: Vec<&str> = m.paths.iter().map(String::as_str).collect();
    let ok = client.git_stage(&m.directory, &paths).is_ok();
    model.finish_mutation(&m, ok);                      // failure restores the old status
}
let paths = model.commit_paths()?;                      // Err(toast text) when not ready
client.git_commit(dir, &CommitInput::from_index(model.commit_message(), paths))?;
let sync = model.sync_view();                           // "↓1 ↑2", tooltip, enabled
let banner = model.operation_banner();                  // merge/rebase in progress
```

Deadlines and retries (`api.rs`): reads 30 s with `HttpClient`'s one
transient retry (branches 60 s, it runs `ls-remote`); mutations never retry,
because a lost answer does not mean nothing happened. Index edits 60 s,
hook-running operations (commit, checkout, merge, rebase, reset, worktree
create) 5 min, push/pull/fetch 10 min. A client timeout does not stop git on
the server; refresh status after any failed mutation. Arguments React checks
before sending (empty path, blank patch, bad SHA, no paths) fail with
`ClientError::Invalid` without a request.

## React parity notes

- Groups: as `GitView`/`MobileGitChrome`: `Staged` (index column set and not
  `?`, action `-`, "Unstage all changes", no per-row revert, accent) then
  `Changes` (working column set or untracked, action `+`, "Stage all
  changes"). A file with both is in both groups; a conflicted `UU` file is in
  both too, as in React. Empty groups are hidden. Rows sort with
  `localeCompare`; `untracked_entries` and `conflicted_entries` are extra
  views React only shows as counts or marks.
- Counts: `all`, `working`, `staged` feed the scope selector
  (`Changed 3 files`, `Staged · name.ts`); `conflicted` uses `conflictCount`'s
  rule (`U` either side, `AA`, `DD`); the conflict dialog's list uses only `U`.
- Commit is enabled when the trimmed message is non-empty, something is
  staged, no commit is running and no stage/unstage is pending
  (`canCommit`). The panel commits from the index: `files` = staged paths
  sorted, `stageFiles: []`.
- Sync is enabled with a remote and status, nothing running, and not
  (behind and dirty); strings and counts as `SyncActions`.
- Banner title, description, hint and button rules as
  `InProgressOperationBanner`.
- Change marks return a `ChangeTone` (info, success, error, warning) instead
  of the CSS variable.
- Stale-fetch protection follows `useGitStore`'s mutation revision via
  `StatusTicket`. Rollback on a failed stage/unstage restores the status
  from before the first move of that request, as `restoreStatus` does.
- New in native: selection (`select`, `select_relative`, kept across
  refreshes, follows a row to the other group when it is staged or
  unstaged, cleared when it disappears). React has no list selection; its
  mobile diff route closes when the file leaves the list.
- `collate::locale_cmp` reproduces ICU root order for ASCII (symbols, then
  digits, then letters case-insensitively, lowercase first); other scripts
  fall back to code points.

### Ported React tests

| React file | Tests | Ported to |
|---|---|---|
| `gitStatusPredicates.test.ts` | 4 of 4 | `status.rs` |
| `gitChangeDescriptors.test.ts` | 4 of 4 | `status.rs` |
| `useGitBranchScope.test.ts` | 12 of 12 | `branches.rs` |
| `gitIndexMutationQueue.test.ts` | 4 of 4 (made synchronous) | `queue.rs` |
| `useGitStore.test.ts` | 11 of 18: the 10 optimistic-move tests and "an older status fetch does not undo an optimistic mutation" | `status.rs`, `view_tests.rs` |

Not ported: the rest of `useGitStore*.test.ts` and `gitStatusHttp.test.ts`,
`gitApiHttp.test.ts` (in-flight dedupe, TTL caches and runtime switching;
pc-git has no cache, the request shapes are covered by `tests/replay.rs`);
`gitGraph.test.ts`, `gitViewSnapshots.test.ts`, `gitUnifiedHeader.test.ts`
(drawing and component source checks); `baseBranch.test.ts` and
`createPullRequestLogic.test.ts` (branch scope and PR form, not in this
slice).

## Tests

- Unit tests in each module (55), including the ports above.
- `tests/roundtrip.rs`: every fixture decodes and re-encodes to identical
  JSON; a real mixed status through `GitStatusModel`.
- `tests/replay.rs`: `GitApi` against an in-process `std::net` server that
  serves fixtures and records requests: query strings, JSON bodies, 400/409
  errors, retry for reads and none for mutations, a status, stage-all,
  refresh flow.
- `tests/live.rs` (ignored): read-only GETs against a dev server:
  `cargo test -p pc-git --test live -- --ignored` (`PC_TEST_BASE`, default
  `http://127.0.0.1:3902`; `PC_GIT_TEST_REPO`, default `/root/pcdemo/repo`).

Fixture origins: `tests/fixtures/README.md`.

## Open questions

1. `pc_client::HttpClient` sends DELETE without a body (`http.rs`,
   `attempt`: `(Method::Delete, _) => ...call()`), but `DELETE /branches`,
   `/remote-branches`, `/remotes` and `/worktrees` read their arguments from
   the JSON body. Until pc-client sends it (ureq 3: `force_send_body()`),
   these four calls get a 400 from the server. `tests/replay.rs` has a
   tripwire assertion for it.
2. Checkout's 409 body puts `code` (`BRANCH_CHANGED`, `BRANCH_NOT_FOUND`,
   `CHECKOUT_FAILED`, `CHECKOUT_NOT_CONFIRMED`) and `currentBranch` next to a
   string `error`; `ClientError::from_response` only reads `code` from a
   structured `error` object, so both are lost. The Git panel's own checkout
   only shows the message; the composer's guarded checkout needs them.
3. `GET /conflict-details` reports `operation: "merge"` and
   `headInfo: "MERGE_HEAD:"` when nothing is in progress (seen live on the
   demo repo); the panel should only call it during a merge or rebase.
4. React's `GitPullResult` types `insertions`/`deletions` as numbers; the
   server sends per-file maps. `LineCounts` accepts both.
