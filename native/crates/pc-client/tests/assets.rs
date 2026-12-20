//! Asset fetching against a tiny in-process HTTP server, plus ignored live
//! tests:
//!
//! ```sh
//! PC_TEST_BASE=http://127.0.0.1:3902 cargo test -p pc-client --test assets -- --ignored --nocapture
//! ```
//!
//! The live tests read project icons for `/root/pcdemo/repo` and
//! `/root/pcdemo/folders/acme-web` and fetch models.dev logos for
//! `anthropic` (bundled, no network), `deepseek` and an unknown `fixtures`.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use pc_client::assets::{AssetCache, AssetKind};
use pc_client::{HttpClient, Secret};

const SVG: &[u8] = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"#;

#[derive(Debug, Clone)]
struct Seen {
    target: String,
    headers: Vec<(String, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn png(size: u32) -> Vec<u8> {
    let image = ico::IconImage::from_rgba_data(size, size, vec![255; (size * size * 4) as usize]);
    let mut out = Vec::new();
    image.write_png(&mut out).unwrap();
    out
}

fn ico() -> Vec<u8> {
    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16, 64, 32] {
        let image =
            ico::IconImage::from_rgba_data(size, size, vec![30; (size * size * 4) as usize]);
        dir.add_entry(ico::IconDirEntry::encode_as_bmp(&image).unwrap());
    }
    let mut out = Vec::new();
    dir.write(&mut out).unwrap();
    out
}

fn respond(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn handle(mut stream: TcpStream, seen: &Mutex<Vec<Seen>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let target = line.split_whitespace().nth(1).unwrap_or("").to_owned();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((n, v)) = h.trim_end().split_once(':') {
            headers.push((n.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let request = Seen {
        target: target.clone(),
        headers,
    };
    let inm = request.header("if-none-match").map(str::to_owned);
    seen.lock().unwrap().push(request);

    let svg_type = ("Content-Type", "image/svg+xml");
    match target.as_str() {
        "/api/fs/project-icon?directory=%2Fp%2Fsvg" => {
            if inm.as_deref() == Some("W/\"v1\"") {
                respond(
                    &mut stream,
                    "304 Not Modified",
                    &[("ETag", "W/\"v1\"")],
                    b"",
                );
            } else {
                respond(
                    &mut stream,
                    "200 OK",
                    &[
                        svg_type,
                        ("ETag", "W/\"v1\""),
                        ("Cache-Control", "no-store"),
                    ],
                    SVG,
                );
            }
        }
        "/api/fs/project-icon?directory=%2Fp%2Fpng" => respond(
            &mut stream,
            "200 OK",
            &[("Content-Type", "image/png")],
            &png(8),
        ),
        "/api/fs/project-icon?directory=%2Fp%2Fico" => respond(
            &mut stream,
            "200 OK",
            &[("Content-Type", "image/x-icon")],
            &ico(),
        ),
        "/api/fs/project-icon?directory=%2Fp%2Fnone" => {
            respond(&mut stream, "204 No Content", &[], b"")
        }
        "/api/fs/project-icon?directory=%2Fp%2Fhtml" => respond(
            &mut stream,
            "200 OK",
            &[("Content-Type", "text/html")],
            b"<svg/>",
        ),
        "/logos/acme.svg" => respond(&mut stream, "200 OK", &[svg_type, ("ETag", "\"l1\"")], SVG),
        "/logos/huge.svg" => {
            let mut body = b"<svg>".to_vec();
            body.resize(600 * 1024, b' ');
            respond(&mut stream, "200 OK", &[svg_type], &body)
        }
        "/logos/broken.svg" => respond(
            &mut stream,
            "500 Internal Server Error",
            &[("Content-Type", "text/plain")],
            b"oops",
        ),
        _ => respond(
            &mut stream,
            "404 Not Found",
            &[("Content-Type", "application/json")],
            br#"{"error":"Directory not found"}"#,
        ),
    }
}

fn server() -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = Arc::clone(&log);
            std::thread::spawn(move || handle(stream, &log));
        }
    });
    (base, seen)
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "pc-assets-it-{name}-{}-{nanos:x}",
        std::process::id()
    ))
}

#[test]
fn project_icons_from_server() {
    let (base, seen) = server();
    let dir = temp_dir("project");
    let http = HttpClient::new(&base, Some(Secret::new("test-token")));
    let cache = AssetCache::new(dir.clone());

    let svg = cache.project_icon(&http, "/p/svg/").unwrap().unwrap();
    assert_eq!(svg.kind, AssetKind::Svg);
    assert_eq!(&*svg.bytes, SVG);
    let png = cache.project_icon(&http, "/p/png").unwrap().unwrap();
    assert_eq!(png.kind, AssetKind::Png);
    let ico = cache.project_icon(&http, "/p/ico").unwrap().unwrap();
    assert_eq!(ico.kind, AssetKind::Png, "ico converted");
    assert_eq!(
        u32::from_be_bytes(ico.bytes[16..20].try_into().unwrap()),
        64
    );
    assert_eq!(cache.project_icon(&http, "/p/none").unwrap(), None);
    assert_eq!(cache.project_icon(&http, "/p/html").unwrap(), None);
    let missing = cache.project_icon(&http, "/p/missing").unwrap_err();
    assert_eq!(missing.status(), Some(404));
    // A failure is not "no icon": nothing to show, automatic retry in 2 s.
    let peek = cache.peek_project_icon(&base, "/p/missing");
    assert_eq!(peek.asset, None);
    // `as_secs` truncates: a retry due in 1.999 s is still "in 2 s".
    let retry = peek.retry_in.expect("retry scheduled").as_secs_f64();
    assert!((1.5..=2.0).contains(&retry), "retry in {retry} s");
    assert_eq!(cache.project_icon(&http, "  ").unwrap(), None);

    // Fresh entries are not refetched.
    let before = seen.lock().unwrap().len();
    cache.project_icon(&http, "/p/svg").unwrap();
    assert_eq!(seen.lock().unwrap().len(), before);

    // A new session revalidates the disk copy with If-None-Match -> 304.
    let next = AssetCache::new(dir.clone());
    assert_eq!(next.load_disk(), 3);
    assert_eq!(
        next.peek_project_icon(&base, "/p/svg").asset,
        Some(svg.clone())
    );
    assert_eq!(next.project_icon(&http, "/p/svg").unwrap(), Some(svg));
    let requests = seen.lock().unwrap().clone();
    let last = requests.last().unwrap();
    assert_eq!(last.header("if-none-match"), Some("W/\"v1\""));
    for request in &requests {
        assert_eq!(request.header("authorization"), Some("Bearer test-token"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn provider_logos_from_server() {
    let (base, seen) = server();
    let cache = AssetCache::in_memory().with_logo_base(format!("{base}/logos/"));

    let acme = cache.provider_logo("Acme").unwrap().unwrap();
    assert_eq!(acme.kind, AssetKind::Svg);
    assert!(!cache.peek_provider_logo("acme").due);
    assert_eq!(cache.provider_logo("nope").unwrap(), None, "404 is no logo");
    assert_eq!(cache.provider_logo("huge").unwrap(), None, "oversized");
    assert_eq!(
        cache.provider_logo("broken").unwrap_err().status(),
        Some(500)
    );
    // Bundled: no request at all.
    let before = seen.lock().unwrap().len();
    assert_eq!(
        cache.provider_logo("claude").unwrap().unwrap().kind,
        AssetKind::Svg
    );
    assert_eq!(seen.lock().unwrap().len(), before);

    for request in seen.lock().unwrap().iter() {
        assert!(request.target.starts_with("/logos/"));
        assert_eq!(
            request.header("authorization"),
            None,
            "no auth to third parties"
        );
    }
}

// -- live ------------------------------------------------------------------

fn describe(result: &Result<Option<pc_client::Asset>, pc_client::ClientError>) -> String {
    match result {
        Ok(Some(asset)) => format!("{:?}, {} bytes", asset.kind, asset.bytes.len()),
        Ok(None) => "none".into(),
        Err(error) => format!("error: {error}"),
    }
}

#[test]
#[ignore = "needs a dev server (PC_TEST_BASE, default http://127.0.0.1:3902)"]
fn live_project_icons() {
    let base = std::env::var("PC_TEST_BASE").unwrap_or_else(|_| "http://127.0.0.1:3902".into());
    let http = HttpClient::new(base, None);
    let cache = AssetCache::in_memory();
    for dir in ["/root/pcdemo/repo", "/root/pcdemo/folders/acme-web"] {
        let result = cache.project_icon(&http, dir);
        eprintln!("project icon {dir}: {}", describe(&result));
        assert!(result.unwrap().is_some(), "{dir} has an icon in React");
    }
    let result = cache.project_icon(&http, "/tmp");
    eprintln!("project icon /tmp: {}", describe(&result));
}

#[test]
#[ignore = "needs network access to models.dev"]
fn live_provider_logos() {
    let cache = AssetCache::in_memory();
    for provider in ["anthropic", "deepseek", "fixtures"] {
        let result = cache.provider_logo(provider);
        eprintln!(
            "logo {provider} ({:?}): {}",
            pc_client::assets::resolve_provider_logo(provider),
            describe(&result)
        );
        assert_eq!(result.unwrap().unwrap().kind, AssetKind::Svg);
    }
}
