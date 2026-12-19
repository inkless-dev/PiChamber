//! `FilesApi` against a scripted local HTTP server: query strings, bodies,
//! the stat-bracketed read and the conflict path.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use pc_client::{ClientError, HttpClient};
use pc_files::model::{Revision, WriteOptions};
use pc_files::{FilesApi, FsErrorKind, ReadError, WriteError};

type Script = Vec<(&'static str, VecDeque<(u16, String)>)>;

/// Answers each request with the next scripted response of the first route
/// whose text appears in the request line; records `request line + body`.
struct Server {
    base: String,
    seen: Arc<Mutex<Vec<String>>>,
}

fn serve(script: Script) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let script = Arc::new(Mutex::new(script));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let (head_end, body_len) = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break (buf.len(), 0);
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    break (pos + 4, len);
                }
            };
            while buf.len() < head_end + body_len {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let text = String::from_utf8_lossy(&buf).into_owned();
            let line = text.lines().next().unwrap_or("").to_owned();
            let body = text.get(head_end..).unwrap_or("").to_owned();
            log.lock().unwrap().push(format!("{line} {body}"));
            let (status, payload) = script
                .lock()
                .unwrap()
                .iter_mut()
                .find(|(key, _)| line.contains(key))
                .and_then(|(_, queue)| {
                    if queue.len() > 1 {
                        queue.pop_front()
                    } else {
                        queue.front().cloned()
                    }
                })
                .unwrap_or((500, r#"{"error":"unscripted"}"#.to_owned()));
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    Server { base, seen }
}

fn queue(items: &[(u16, &str)]) -> VecDeque<(u16, String)> {
    items.iter().map(|(s, b)| (*s, (*b).to_owned())).collect()
}

fn stat_body(revision: &str) -> String {
    format!(
        r#"{{"path":"/r/a.txt","isFile":true,"size":5,"mtimeMs":1.0,"revision":"{revision}","exists":true}}"#
    )
}

#[test]
fn list_sends_directory_and_decodes_entries() {
    let server = serve(vec![(
        "/api/fs/list",
        queue(&[(
            200,
            r#"{"path":"/r","entries":[{"name":"a.ts","path":"/r/a.ts","isDirectory":false,"isFile":true,"isSymbolicLink":false}]}"#,
        )]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let listing = client.fs_list("/r", "/r/", true).unwrap();
    assert_eq!(listing.directory, "/r");
    assert_eq!(listing.entries[0].name, "a.ts");
    let seen = server.seen.lock().unwrap();
    assert!(seen[0].contains("path=%2Fr"));
    assert!(seen[0].contains("respectGitignore=true"));
    assert!(seen[0].contains("directory=%2Fr"));
}

#[test]
fn list_failures_are_errors_never_empty_listings() {
    let server = serve(vec![(
        "/api/fs/list",
        queue(&[(
            404,
            r#"{"error":"Directory not found","reason":"not-found"}"#,
        )]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let error = client.fs_list("/r", "/r/gone", false).unwrap_err();
    assert_eq!(FsErrorKind::of(&error), FsErrorKind::NotFound);

    let bad = serve(vec![("/api/fs/list", queue(&[(200, r#"{"path":"/r"}"#)]))]);
    let client = HttpClient::new(&bad.base, None);
    assert!(matches!(
        client.fs_list("/r", "/r", false),
        Err(ClientError::Decode(_))
    ));
}

#[test]
fn read_returns_content_with_the_bracketed_revision() {
    let server = serve(vec![
        ("/api/fs/stat", queue(&[(200, &stat_body("v1:5:1:aa"))])),
        ("/api/fs/read", queue(&[(200, "hello")])),
    ]);
    let client = HttpClient::new(&server.base, None);
    let read = client.fs_read("/r", "/r/a.txt").unwrap();
    assert_eq!(read.content, "hello");
    assert_eq!(read.revision, Revision::Known("v1:5:1:aa".into()));
    let seen = server.seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "stat, read, stat");
    assert!(!seen[0].contains("knownRevision"));
    assert!(seen[2].contains("knownRevision=v1%3A5%3A1%3Aaa"));
}

#[test]
fn a_file_that_keeps_changing_is_unstable_not_a_wrong_revision() {
    let server = serve(vec![
        (
            "/api/fs/stat",
            queue(&[
                (200, &stat_body("v1:5:1:aa")),
                (200, &stat_body("v1:5:2:bb")),
                (200, &stat_body("v1:5:3:cc")),
                (200, &stat_body("v1:5:4:dd")),
                (200, &stat_body("v1:5:5:ee")),
                (200, &stat_body("v1:5:6:ff")),
            ]),
        ),
        ("/api/fs/read", queue(&[(200, "hello")])),
    ]);
    let client = HttpClient::new(&server.base, None);
    assert_eq!(client.fs_read("/r", "/r/a.txt"), Err(ReadError::Unstable));
}

#[test]
fn a_missing_file_read_is_not_found() {
    let server = serve(vec![(
        "/api/fs/stat",
        queue(&[(404, r#"{"error":"File not found"}"#)]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let error = client.fs_read("/r", "/r/gone").unwrap_err();
    assert_eq!(error.kind(), FsErrorKind::NotFound);
    assert_eq!(error.message(), "File not found");
}

#[test]
fn write_sends_the_guard_and_decodes_the_revision() {
    let server = serve(vec![(
        "/api/fs/write",
        queue(&[(
            200,
            r#"{"success":true,"path":"/r/a.txt","revision":"v1:9:9:zz"}"#,
        )]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let options = WriteOptions::guarded(&Revision::Known("v1:5:1:aa".into()), false);
    let response = client.fs_write("/r", "/r/a.txt", "new", &options).unwrap();
    assert_eq!(response.revision.as_deref(), Some("v1:9:9:zz"));
    let seen = server.seen.lock().unwrap();
    assert!(seen[0].starts_with("POST /api/fs/write?directory=%2Fr"));
    assert!(seen[0].contains(r#""expectedRevision":"v1:5:1:aa""#));
    assert!(!seen[0].contains("overwrite"));
}

#[test]
fn a_409_becomes_a_typed_conflict_with_the_current_revision() {
    let server = serve(vec![
        (
            "/api/fs/write",
            queue(&[(
                409,
                r#"{"error":"File has changed on disk","reason":"file-revision-conflict","path":"/r/a.txt","exists":true,"currentRevision":"v1:7:7:cc"}"#,
            )]),
        ),
        ("/api/fs/stat", queue(&[(200, &stat_body("v1:7:7:cc"))])),
    ]);
    let client = HttpClient::new(&server.base, None);
    let error = client
        .fs_write("/r", "/r/a.txt", "mine", &WriteOptions::create_only())
        .unwrap_err();
    let WriteError::Conflict(conflict) = error else {
        panic!("expected a conflict");
    };
    assert_eq!(conflict.current_revision.as_deref(), Some("v1:7:7:cc"));
    assert!(conflict.exists);
    let seen = server.seen.lock().unwrap();
    assert!(seen[0].contains(r#""expectedRevision":null"#));
    assert!(seen[1].contains("optional=true"));
}

#[test]
fn a_conflict_on_a_deleted_file_reports_it_gone() {
    let server = serve(vec![
        (
            "/api/fs/write",
            queue(&[(409, r#"{"error":"File has changed on disk"}"#)]),
        ),
        (
            "/api/fs/stat",
            queue(&[(200, r#"{"path":"/r/a.txt","exists":false}"#)]),
        ),
    ]);
    let client = HttpClient::new(&server.base, None);
    let options = WriteOptions::guarded(&Revision::Known("v1:5:1:aa".into()), false);
    let WriteError::Conflict(conflict) = client
        .fs_write("/r", "/r/a.txt", "x", &options)
        .unwrap_err()
    else {
        panic!()
    };
    assert!(!conflict.exists);
    assert_eq!(conflict.current_revision, None);
}

#[test]
fn other_write_failures_are_not_conflicts() {
    let server = serve(vec![(
        "/api/fs/write",
        queue(&[(403, r#"{"error":"Access denied","reason":"os-permission"}"#)]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let error = client
        .fs_write("/r", "/r/a.txt", "x", &WriteOptions::default())
        .unwrap_err();
    assert_eq!(error.message(), "Access denied");
    assert!(matches!(error, WriteError::Failed(_)));
}

#[test]
fn mutations_post_their_bodies() {
    let ok = r#"{"success":true,"path":"/r/new"}"#;
    let server = serve(vec![
        ("/api/fs/mkdir", queue(&[(200, ok)])),
        ("/api/fs/rename", queue(&[(200, ok)])),
        (
            "/api/fs/delete",
            queue(&[(200, r#"{"success":true,"path":"/r/old"}"#)]),
        ),
        ("/api/fs/reveal", queue(&[(200, ok)])),
    ]);
    let client = HttpClient::new(&server.base, None);
    assert!(client.fs_mkdir("/r", "/r/new").unwrap().success);
    assert!(client.fs_rename("/r", "/r/a", "/r/b").unwrap().success);
    assert!(client.fs_delete("/r", "/r/old").unwrap().success);
    assert!(client.fs_reveal("/r", "/r/a").unwrap().success);
    let seen = server.seen.lock().unwrap();
    assert!(seen[0].contains(r#"{"path":"/r/new"}"#));
    assert!(seen[1].contains(r#"{"oldPath":"/r/a","newPath":"/r/b"}"#));
}
