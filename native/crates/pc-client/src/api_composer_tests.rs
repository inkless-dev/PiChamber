use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

use pc_protocol::composer::FileSearchKind;

use super::*;
use crate::secret::Secret;

/// Serve one connection with `status`/`body`; the thread returns the raw
/// request (headers and body).
fn serve_once(status: &'static str, body: &'static str) -> (String, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let (head_end, length) = loop {
            let n = stream.read(&mut buf).unwrap();
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map_or(0, |v| v.trim().parse::<usize>().unwrap());
                break (pos + 4, length);
            }
        };
        while raw.len() < head_end + length {
            let n = stream.read(&mut buf).unwrap();
            raw.extend_from_slice(&buf[..n]);
        }
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
        raw
    });
    (url, handle)
}

fn request_text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

#[test]
fn find_files_builds_the_query_and_decodes() {
    let (url, server) = serve_once(
        "200 OK",
        r#"{"files":[{"name":"a.rs","path":"/p/a.rs","relativePath":"a.rs","extension":"rs"}]}"#,
    );
    let client = HttpClient::new(url, None);
    let hits = client
        .find_files(&FileSearch {
            directory: "/p q",
            query: "a.rs",
            limit: 80,
            kind: FileSearchKind::File,
            include_hidden: true,
            respect_gitignore: false,
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].relative_path, "a.rs");
    let request = request_text(&server.join().unwrap());
    let line = request.lines().next().unwrap();
    assert_eq!(
        line,
        "GET /api/fs/find?directory=%2Fp%20q&query=a.rs&limit=80&includeHidden=true&respectGitignore=false&type=file HTTP/1.1"
    );
}

#[test]
fn find_files_failure_is_an_error_not_empty() {
    let (url, _server) = serve_once(
        "400 Bad Request",
        r#"{"error":"Directory path is required"}"#,
    );
    let client = HttpClient::new(url, None);
    let result = client.find_files(&FileSearch {
        directory: "/p",
        query: "x",
        limit: 20,
        kind: FileSearchKind::Directory,
        include_hidden: true,
        respect_gitignore: true,
    });
    assert!(matches!(
        result,
        Err(ClientError::Server { status: 400, .. })
    ));
}

#[test]
fn find_files_with_no_directory_skips_the_request() {
    let client = HttpClient::new("http://127.0.0.1:1", None);
    let hits = client
        .find_files(&FileSearch {
            directory: "",
            query: "x",
            limit: 1,
            kind: FileSearchKind::File,
            include_hidden: false,
            respect_gitignore: true,
        })
        .unwrap();
    assert!(hits.is_empty());
}

#[test]
fn upload_sends_raw_bytes_with_headers_and_progress() {
    let (url, server) = serve_once(
        "201 Created",
        r#"{"attachment":{"id":"att_9","name":"n.txt","mime":"text/plain","size":5,"expiresAt":1700000000000}}"#,
    );
    let client = HttpClient::new(url, Some(Secret::new("tok")));
    let mut seen = Vec::new();
    let cancel = AtomicBool::new(false);
    let uploaded = client
        .upload_attachment(
            Cursor::new(b"hello".to_vec()),
            5,
            "my file é.txt",
            "text/plain",
            &mut |sent, total| seen.push((sent, total)),
            &cancel,
        )
        .unwrap();
    assert_eq!(uploaded.id, "att_9");
    assert_eq!(uploaded.expires_at, 1_700_000_000_000.0);
    assert_eq!(seen.first(), Some(&(0, 5)));
    assert_eq!(seen.last(), Some(&(5, 5)));

    let raw = server.join().unwrap();
    let text = request_text(&raw);
    let lower = text.to_ascii_lowercase();
    assert!(text.starts_with("POST /api/pi/attachments HTTP/1.1"));
    assert!(lower.contains("content-type: application/octet-stream"));
    assert!(lower.contains("content-length: 5"));
    assert!(lower.contains("x-pichamber-filename: my%20file%20%c3%a9.txt"));
    assert!(lower.contains("x-pichamber-mime: text/plain"));
    assert!(lower.contains("authorization: bearer tok"));
    assert!(raw.ends_with(b"hello"));
}

#[test]
fn upload_error_envelope_becomes_a_server_error() {
    let (url, _server) = serve_once(
        "413 Payload Too Large",
        r#"{"error":{"code":"ATTACHMENT_FAILED","message":"too big"}}"#,
    );
    let client = HttpClient::new(url, None);
    let error = client
        .upload_attachment(
            Cursor::new(vec![1u8; 3]),
            3,
            "a.bin",
            "application/octet-stream",
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
    assert_eq!(error.status(), Some(413));
}

#[test]
fn upload_can_be_cancelled() {
    let (url, _server) = serve_once("201 Created", "{}");
    let client = HttpClient::new(url, None);
    let cancel = AtomicBool::new(true);
    let error = client
        .upload_attachment(
            Cursor::new(vec![0u8; 8]),
            8,
            "a.bin",
            "application/octet-stream",
            &mut |_, _| {},
            &cancel,
        )
        .unwrap_err();
    assert!(matches!(error, ClientError::Invalid(m) if m == "upload cancelled"));
}
