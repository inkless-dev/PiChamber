//! `GitApi` against a tiny in-process HTTP server that answers with the
//! captured fixtures and records each request, so the tests check both
//! sides: what the client sends (method, path, query, JSON body, retry
//! policy) and how it decodes the answer or the error.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pc_client::{ClientError, HttpClient};
use pc_git::*;

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

#[derive(Debug, Clone)]
struct Request {
    method: String,
    /// Path and query as sent.
    target: String,
    body: Option<serde_json::Value>,
}

type Routes = HashMap<(&'static str, &'static str), (u16, String)>;

struct Server {
    base: String,
    log: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    /// Serves `routes` (method, path without query) -> (status, body);
    /// anything else is a 404.
    fn start(routes: Routes) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let routes = Arc::new(routes);
        let thread_log = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.is_empty() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_owned();
                let target = parts.next().unwrap_or("").to_owned();
                let mut length = 0usize;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let header = header.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = (!body.is_empty()).then(|| serde_json::from_slice(&body).unwrap());
                let path = target.split('?').next().unwrap_or("");
                let (status, answer) = routes
                    .iter()
                    .find(|((m, p), _)| *m == method && *p == path)
                    .map(|(_, v)| v.clone())
                    .unwrap_or((404, r#"{"error":"not found"}"#.to_owned()));
                thread_log.lock().unwrap().push(Request {
                    method,
                    target,
                    body,
                });
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self { base, log }
    }

    fn client(&self) -> HttpClient {
        HttpClient::new(self.base.clone(), None)
    }

    fn requests(&self) -> Vec<Request> {
        self.log.lock().unwrap().clone()
    }

    fn last(&self) -> Request {
        self.requests().pop().expect("a request")
    }
}

fn ok(name: &str) -> (u16, String) {
    (200, fixture(name))
}

#[test]
fn reads_send_react_queries() {
    let server = Server::start(Routes::from([
        (("GET", "/api/git/status"), ok("status.json")),
        (("GET", "/api/git/diff"), ok("diff_staged.json")),
        (("GET", "/api/git/file-diff"), ok("file_diff.json")),
        (("GET", "/api/git/log"), ok("log.json")),
        (("GET", "/api/git/branches"), ok("branches.json")),
        (("GET", "/api/git/worktrees"), ok("worktrees.json")),
        (("GET", "/api/git/remotes"), ok("remotes.json")),
        (("GET", "/api/git/check"), ok("check.json")),
    ]));
    let client = server.client();
    let dir = "/root/pcdemo/repo";

    let status = client.git_status(dir, false).unwrap();
    assert_eq!(status.files.len(), 3);
    assert_eq!(
        server.last().target,
        "/api/git/status?directory=%2Froot%2Fpcdemo%2Frepo"
    );
    client.git_status(dir, true).unwrap();
    assert!(server.last().target.ends_with("&mode=light"));

    let diff = client
        .git_diff(
            dir,
            &DiffQuery {
                path: "src/a b.ts".into(),
                source: GitDiffSource::Staged,
                context_lines: Some(5),
            },
        )
        .unwrap();
    assert!(diff.diff.contains("theme"));
    assert_eq!(
        server.last().target,
        "/api/git/diff?directory=%2Froot%2Fpcdemo%2Frepo&path=src%2Fa%20b.ts&source=staged&staged=true&context=5"
    );
    client
        .git_diff(
            dir,
            &DiffQuery {
                path: "a".into(),
                ..DiffQuery::default()
            },
        )
        .unwrap();
    assert!(server.last().target.ends_with("&path=a&source=unstaged"));

    client.git_file_diff(dir, "settings.ts", true).unwrap();
    assert!(
        server
            .last()
            .target
            .ends_with("&path=settings.ts&staged=true")
    );

    let options = GitLogOptions {
        max_count: Some(25),
        from: Some("main".into()),
        all: true,
        ..GitLogOptions::default()
    };
    assert_eq!(client.git_log(dir, &options).unwrap().total, 1);
    assert!(
        server
            .last()
            .target
            .ends_with("&maxCount=25&from=main&all=true")
    );

    assert_eq!(
        client.git_branches(dir).unwrap().current,
        "feature/session-sidebar-branch-labels"
    );
    assert_eq!(client.git_worktrees(dir).unwrap().len(), 1);
    assert!(client.git_remotes(dir).unwrap().is_empty());
    assert!(client.git_check(dir).unwrap());
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.method == "GET" && r.body.is_none())
    );
}

#[test]
fn mutations_send_react_bodies() {
    let success = (200, r#"{"success":true}"#.to_owned());
    let server = Server::start(Routes::from([
        (("POST", "/api/git/stage"), success.clone()),
        (("POST", "/api/git/unstage"), success.clone()),
        (("POST", "/api/git/revert"), success.clone()),
        (("POST", "/api/git/apply-hunk"), success.clone()),
        (("POST", "/api/git/commit"), ok("svc_commit.json")),
        (("POST", "/api/git/push"), ok("svc_push_new_branch.json")),
        (("POST", "/api/git/pull"), ok("svc_pull.json")),
        (("POST", "/api/git/fetch"), ok("svc_fetch.json")),
        (("POST", "/api/git/stash"), ok("svc_stash_push.json")),
        (("POST", "/api/git/stash/pop"), ok("svc_stash_pop.json")),
        (("POST", "/api/git/branches"), ok("svc_create_branch.json")),
        (
            ("DELETE", "/api/git/branches"),
            ok("svc_delete_branch.json"),
        ),
        (
            ("PUT", "/api/git/branches/rename"),
            ok("svc_rename_branch.json"),
        ),
        (("POST", "/api/git/merge"), ok("svc_merge_conflict.json")),
        (("POST", "/api/git/merge/abort"), ok("svc_abort_merge.json")),
        (("POST", "/api/git/reset-to-commit"), success.clone()),
    ]));
    let client = server.client();
    let dir = "/repo";
    let body = |server: &Server| {
        let last = server.last();
        last.body
            .clone()
            .unwrap_or_else(|| panic!("no body: {last:?}"))
    };

    client.git_stage(dir, &[" a.ts ", "", "b.ts"]).unwrap();
    assert_eq!(
        body(&server),
        serde_json::json!({ "paths": ["a.ts", "b.ts"] })
    );
    client.git_unstage(dir, &["a.ts"]).unwrap();
    assert_eq!(server.last().target, "/api/git/unstage?directory=%2Frepo");

    client
        .git_revert_file(dir, "a.ts", RevertScope::Working)
        .unwrap();
    assert_eq!(
        body(&server),
        serde_json::json!({ "path": "a.ts", "scope": "working" })
    );
    client
        .git_apply_hunk(dir, "a.ts", "@@ -1 +1 @@\n-a\n+b\n", HunkAction::Discard)
        .unwrap();
    assert_eq!(body(&server)["action"], "discard");

    let input = CommitInput::from_index("  Fix it \n", vec!["z.ts".into(), "a.ts".into()]);
    let commit = client.git_commit(dir, &input).unwrap();
    assert_eq!(commit.branch, "main");
    assert_eq!(
        body(&server),
        serde_json::json!({ "message": "Fix it", "addAll": false, "files": ["a.ts", "z.ts"], "stageFiles": [] })
    );

    client.git_push(dir, &PushOptions::default()).unwrap();
    assert_eq!(body(&server), serde_json::json!({}));
    let pushed = client
        .git_push(
            dir,
            &PushOptions {
                remote: Some("origin".into()),
                branch: Some("feature/x".into()),
                options: Some(vec!["--set-upstream".into()]),
            },
        )
        .unwrap();
    assert_eq!(pushed.pushed[0].remote, "refs/heads/feature/x");
    assert_eq!(
        body(&server),
        serde_json::json!({ "remote": "origin", "branch": "feature/x", "options": ["--set-upstream"] })
    );
    let pull = client
        .git_pull(
            dir,
            &PullOptions {
                remote: Some("origin".into()),
                branch: None,
                rebase: Some(true),
            },
        )
        .unwrap();
    assert_eq!(pull.files, vec!["c.txt"]);
    assert_eq!(
        body(&server),
        serde_json::json!({ "remote": "origin", "rebase": true })
    );
    client
        .git_fetch(
            dir,
            &FetchOptions {
                remote: Some("origin".into()),
                branch: None,
            },
        )
        .unwrap();
    assert_eq!(body(&server), serde_json::json!({ "remote": "origin" }));

    assert!(client.git_stash_push(dir, Some("wip")).unwrap().created);
    assert_eq!(body(&server), serde_json::json!({ "message": "wip" }));
    client.git_stash_pop(dir, "stash@{0}").unwrap();
    assert_eq!(body(&server), serde_json::json!({ "ref": "stash@{0}" }));

    client
        .git_create_branch(dir, "feature/x", Some("main"))
        .unwrap();
    assert_eq!(
        body(&server),
        serde_json::json!({ "name": "feature/x", "startPoint": "main" })
    );
    client.git_delete_branch(dir, "feature/y", true).unwrap();
    let last = server.last();
    assert_eq!(
        (last.method.as_str(), last.target.as_str()),
        ("DELETE", "/api/git/branches?directory=%2Frepo")
    );
    // DELETE routes read their arguments from the JSON body.
    assert_eq!(
        last.body,
        Some(serde_json::json!({ "branch": "feature/y", "force": true }))
    );
    client.git_rename_branch(dir, "a", "b").unwrap();
    assert_eq!(
        body(&server),
        serde_json::json!({ "oldName": "a", "newName": "b" })
    );

    let merge = client.git_merge(dir, "side").unwrap();
    assert_eq!(
        merge.conflict_files.as_deref(),
        Some(&["a.txt".to_owned()][..])
    );
    client.git_merge_abort(dir).unwrap();
    assert_eq!(server.last().body, None);
    client
        .git_reset_to_commit(dir, "abcdef0", ResetMode::Soft, false)
        .unwrap();
    assert_eq!(
        body(&server),
        serde_json::json!({ "hash": "abcdef0", "mode": "soft", "force": false })
    );
}

#[test]
fn checkout_guard_and_errors() {
    let server = Server::start(Routes::from([
        (
            ("POST", "/api/git/checkout"),
            (409, fixture("route_checkout_409.json")),
        ),
        (
            ("GET", "/api/git/diff"),
            (400, fixture("error_missing_path.json")),
        ),
    ]));
    let client = server.client();
    let options = CheckoutOptions {
        expected_current: Some(None),
        local_only: true,
    };
    let error = client
        .git_checkout("/repo", "feature/x", &options)
        .unwrap_err();
    assert_eq!(
        server.last().body.unwrap(),
        serde_json::json!({ "branch": "feature/x", "expectedCurrent": null, "localOnly": true })
    );
    match error {
        ClientError::Server {
            status: 409,
            message: Some(message),
            code: None,
            ..
        } => assert!(message.starts_with("The current branch changed")),
        other => panic!("{other:?}"),
    }
    client
        .git_checkout("/repo", "main", &CheckoutOptions::default())
        .unwrap_err();
    assert_eq!(
        server.last().body.unwrap(),
        serde_json::json!({ "branch": "main" })
    );

    let error = client
        .git_diff(
            "/repo",
            &DiffQuery {
                path: "x".into(),
                ..DiffQuery::default()
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        ClientError::Server { status: 400, message: Some(ref m), .. } if m == "path parameter is required"
    ));
}

#[test]
fn reads_retry_once_and_mutations_never_retry() {
    let unavailable = (503, r#"{"error":{"code":"DAEMON_UNAVAILABLE"}}"#.to_owned());
    let server = Server::start(Routes::from([
        (("GET", "/api/git/status"), unavailable.clone()),
        (("POST", "/api/git/stage"), unavailable),
    ]));
    let client = server.client();
    assert!(client.git_status("/repo", false).is_err());
    assert_eq!(
        server.requests().len(),
        2,
        "a read gets one transient retry"
    );
    assert!(client.git_stage("/repo", &["a"]).is_err());
    assert_eq!(server.requests().len(), 3, "a mutation is sent once");
}

#[test]
fn panel_flow_status_stage_refresh() {
    let server = Server::start(Routes::from([
        (("GET", "/api/git/status"), ok("svc_status_mixed.json")),
        (
            ("POST", "/api/git/stage"),
            (200, r#"{"success":true}"#.to_owned()),
        ),
    ]));
    let client = server.client();
    let dir = "/repo";
    let mut model = GitStatusModel::new();
    let ticket = model.status_ticket();
    assert!(model.apply_status(ticket, client.git_status(dir, false).unwrap()));
    let before = model.counts();

    // Stage-all on "Changes", as the header button does.
    let paths: Vec<String> = model
        .unstaged_entries()
        .iter()
        .map(|f| f.path.clone())
        .collect();
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    assert!(model.request_move(dir, &refs, IndexDirection::Stage));
    assert!(model.groups().iter().all(|g| g.id == GroupId::Staged));
    let mutation = model.next_mutation().unwrap();
    let paths: Vec<&str> = mutation.paths.iter().map(String::as_str).collect();
    let result = client.git_stage(&mutation.directory, &paths);
    assert!(!model.finish_mutation(&mutation, result.is_ok()));
    assert!(!model.has_pending_index_mutation());
    assert_eq!(
        server.last().body.unwrap()["paths"]
            .as_array()
            .unwrap()
            .len(),
        before.working
    );

    // The reconcile refresh replaces the optimistic status.
    let ticket = model.status_ticket();
    assert!(model.apply_status(ticket, client.git_status(dir, true).unwrap()));
    assert_eq!(model.counts().working, before.working);
}
