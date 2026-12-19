# pc-git fixtures

Real responses, used by `tests/roundtrip.rs` (every file must decode and
re-encode to the same JSON) and `tests/replay.rs` (served by the in-process
test server). `roundtrip.rs` fails if a `.json` file here has no test.

| Files | Source |
|---|---|
| `check`, `status`, `status_light`, `status_non_repo`, `branches`, `log`, `log_all`, `diff_*`, `file_diff`, `remotes`, `stashes`, `worktrees`, `bootstrap_status`, `conflict_details`, `remote_url`, `commit_files`, `commit_file_diff`, `error_missing_path` | `curl` GETs against the dev server (`http://127.0.0.1:3902/api/git/*`) for `/root/pcdemo/repo` (the screenshot seed repo; `status_non_repo` is `/tmp`). Read-only. |
| `svc_*` | `capture-service.mjs`: the server's own `service.js` functions run against throwaway repos under `/tmp/opencode/pcgit-capture/work` (a bare origin, two clones, a merge and a rebase conflict). These are what the routes send: most routes pass the service result through unchanged; `stashes` and `stash_counts` are wrapped the way the route wraps them, and `svc_worktrees` is the bare array the route puts under `worktrees`. |
| `route_checkout_409` | Written by hand from `routes.js` (`POST /checkout` error branch) around the message the service threw for a `BRANCH_CHANGED` guard. |

No fixture holds a secret or a real identity: the demo repo's author is
`demo@example.com`, the throwaway repos use `fixture@example.invalid`.
