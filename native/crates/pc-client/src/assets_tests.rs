use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>"#;

fn png_bytes(size: u32) -> Vec<u8> {
    let image = ico::IconImage::from_rgba_data(size, size, vec![200; (size * size * 4) as usize]);
    let mut out = Vec::new();
    image.write_png(&mut out).unwrap();
    out
}

fn ico_bytes(sizes: &[u32], png_frames: bool) -> Vec<u8> {
    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for &size in sizes {
        let image =
            ico::IconImage::from_rgba_data(size, size, vec![90; (size * size * 4) as usize]);
        let entry = if png_frames {
            ico::IconDirEntry::encode_as_png(&image).unwrap()
        } else {
            ico::IconDirEntry::encode_as_bmp(&image).unwrap()
        };
        dir.add_entry(entry);
    }
    let mut out = Vec::new();
    dir.write(&mut out).unwrap();
    out
}

fn png_width(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[16..20].try_into().unwrap())
}

#[test]
fn kind_detection() {
    assert_eq!(AssetKind::sniff(&png_bytes(2)), Some(AssetKind::Png));
    assert_eq!(
        AssetKind::sniff(b"\xFF\xD8\xFF\xE0rest"),
        Some(AssetKind::Jpeg)
    );
    assert_eq!(AssetKind::sniff(b"GIF89a...."), Some(AssetKind::Gif));
    assert_eq!(
        AssetKind::sniff(b"RIFF\0\0\0\0WEBPVP8 "),
        Some(AssetKind::Webp)
    );
    assert_eq!(
        AssetKind::sniff(&ico_bytes(&[16], false)),
        Some(AssetKind::Ico)
    );
    assert_eq!(AssetKind::sniff(SVG), Some(AssetKind::Svg));
    assert_eq!(AssetKind::sniff(b"hello"), None);

    assert_eq!(
        AssetKind::from_content_type("image/svg+xml; charset=utf-8"),
        Some(AssetKind::Svg)
    );
    assert_eq!(
        AssetKind::from_content_type("image/vnd.microsoft.icon"),
        Some(AssetKind::Ico)
    );
    assert_eq!(
        AssetKind::from_content_type("IMAGE/BMP"),
        Some(AssetKind::Other("image/bmp".into()))
    );
    assert_eq!(AssetKind::from_content_type("text/html"), None);

    // Magic wins over a wrong type; a raster type with a non-matching body
    // is corrupt; an unknown image type passes through as Other.
    assert_eq!(
        AssetKind::detect(Some("image/jpeg"), &png_bytes(1)),
        Some(AssetKind::Png)
    );
    assert_eq!(AssetKind::detect(Some("image/png"), b"nope"), None);
    assert_eq!(AssetKind::detect(Some("image/svg+xml"), b"<html>"), None);
    assert_eq!(
        AssetKind::detect(Some("image/bmp"), b"BM...."),
        Some(AssetKind::Other("image/bmp".into()))
    );
}

#[test]
fn svg_check() {
    assert!(looks_like_svg(
        b"\xEF\xBB\xBF  \n<?xml version=\"1.0\"?><svg/>"
    ));
    assert!(looks_like_svg(b"<!-- Generator --><SVG></SVG>"));
    assert!(looks_like_svg(b"<!DOCTYPE svg PUBLIC \"x\"><svg/>"));
    assert!(!looks_like_svg(b"<?xml version=\"1.0\"?><html/>"));
    assert!(!looks_like_svg(b"<html><svg/></html>"));
    assert!(!looks_like_svg(b""));
}

#[test]
fn body_validation_and_ico_conversion() {
    let asset = Asset::from_body(Some("image/svg+xml"), SVG, true).unwrap();
    assert_eq!(asset.kind, AssetKind::Svg);
    // projectIcon.ts: empty or non-image bodies are "no icon".
    assert_eq!(Asset::from_body(Some("image/png"), b"", true), None);
    assert_eq!(Asset::from_body(Some("text/plain"), SVG, true), None);
    assert_eq!(Asset::from_body(None, SVG, true), None);
    // Logos: the browser sniffs, so the type is not required.
    assert!(Asset::from_body(Some("text/plain"), SVG, false).is_some());

    for png_frames in [false, true] {
        let ico = ico_bytes(&[16, 48, 32], png_frames);
        let asset = Asset::from_body(Some("image/x-icon"), &ico, true).unwrap();
        assert_eq!(asset.kind, AssetKind::Png);
        assert!(asset.bytes.starts_with(PNG_MAGIC));
        assert_eq!(png_width(&asset.bytes), 48);
    }
    assert_eq!(
        Asset::from_body(Some("image/x-icon"), b"\0\0\x01\0\x01\0junk", true),
        None
    );
}

#[test]
fn keys_and_hashing() {
    // Published FNV-1a 128 vectors.
    assert_eq!(fnv1a128(b""), 0x6c62272e07bb014262b821756295c58d);
    assert_eq!(fnv1a128(b"a"), 0xd228cb696f1a8caf78912b704e4a8964);
    let a = project_icon_key("http://h:1", "/x");
    assert_eq!(a, project_icon_key("http://h:1/", "/x"));
    assert_ne!(
        disk_name(&a),
        disk_name(&project_icon_key("http://h:2", "/x"))
    );
    assert_ne!(
        disk_name(&a),
        disk_name(&project_icon_key("http://h:1", "/y"))
    );
    assert_eq!(disk_name(&a).len(), 32);
    assert_eq!(disk_name(&a), disk_name(&a.clone()));

    assert_eq!(normalize_directory("  /a/b//  "), Some("/a/b"));
    assert_eq!(normalize_directory("C:\\p\\"), Some("C:\\p"));
    assert_eq!(normalize_directory("/"), Some("/"));
    assert_eq!(normalize_directory("//"), Some("/"));
    assert_eq!(normalize_directory("  "), None);
}

#[test]
fn logo_candidates_match_react() {
    assert_eq!(logo_candidates("anthropic"), ["anthropic"]);
    assert_eq!(logo_candidates("Claude"), ["anthropic", "claude"]);
    assert_eq!(logo_candidates("openai-codex"), ["openai", "openai-codex"]);
    assert_eq!(logo_candidates("models.My Provider"), ["my-provider", "my"]);
    assert_eq!(
        logo_candidates("provider.ollama-cloud/llama:3"),
        ["ollama", "ollama-cloud/llama:3", "ollama-cloud"]
    );
    assert_eq!(logo_candidates("wafer"), ["wafer.ai", "wafer"]);
    assert!(logo_candidates("   ").is_empty());
    assert!(logo_candidates("日本").is_empty());

    assert_eq!(
        resolve_provider_logo("claude"),
        Some(LogoSource::Bundled("anthropic"))
    );
    assert_eq!(
        resolve_provider_logo("gemini"),
        Some(LogoSource::Bundled("google"))
    );
    // Bundled lookup uses any candidate; remote only the first.
    assert_eq!(
        resolve_provider_logo("openrouter-x"),
        Some(LogoSource::Bundled("openrouter"))
    );
    assert_eq!(
        resolve_provider_logo("fixtures"),
        Some(LogoSource::Remote("fixtures".into()))
    );
    assert_eq!(resolve_provider_logo(""), None);
}

#[test]
fn bundled_logos_match_ui_directory() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../packages/ui/src/assets/provider-logos");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".svg").map(str::to_lowercase)
        })
        .collect();
    on_disk.sort();
    let mut bundled: Vec<String> = BUNDLED_LOGOS.iter().map(|(id, _)| id.to_string()).collect();
    bundled.sort();
    assert_eq!(bundled, on_disk, "update BUNDLED_LOGOS");
    for (id, svg) in BUNDLED_LOGOS {
        assert!(looks_like_svg(svg), "{id}");
        assert_eq!(bundled_logo(id).unwrap().kind, AssetKind::Svg);
    }
}

// -- cache -----------------------------------------------------------------

struct TestClock(Arc<AtomicU64>);

impl TestClock {
    fn new() -> (Self, WallClock) {
        let now = Arc::new(AtomicU64::new(1_000_000));
        let reader = Arc::clone(&now);
        (Self(now), Arc::new(move || reader.load(Ordering::SeqCst)))
    }

    fn advance(&self, d: Duration) {
        self.0.fetch_add(ms(d), Ordering::SeqCst);
    }
}

fn svg_asset(tag: &str) -> Asset {
    Asset {
        kind: AssetKind::Svg,
        bytes: format!("<svg id=\"{tag}\"/>").into_bytes().into(),
    }
}

fn found(tag: &str, etag: &str) -> Fetched {
    Fetched::Found(
        svg_asset(tag),
        Validators {
            etag: Some(etag.into()),
            last_modified: None,
        },
    )
}

const P: &Policy = &PROJECT_ICON_POLICY;

#[test]
fn hit_miss_expiry_and_revalidation() {
    let (clock, wall) = TestClock::new();
    let cache = AssetCache::in_memory().with_clock(wall);
    let calls = Cell::new(0);

    assert!(cache.peek("k", P).due);
    let got = cache.refresh("k", P, |v| {
        assert!(v.is_none());
        calls.set(calls.get() + 1);
        Ok(found("a", "\"e1\""))
    });
    assert_eq!(got.unwrap(), Some(svg_asset("a")));
    let peek = cache.peek("k", P);
    assert!(!peek.due);
    assert_eq!(peek.asset, Some(svg_asset("a")));

    // Fresh: no fetch.
    clock.advance(Duration::from_secs(9 * 60));
    let got = cache.refresh("k", P, |_| unreachable!("fresh"));
    assert_eq!(got.unwrap(), Some(svg_asset("a")));

    // Expired after 10 min: conditional request, 304 keeps the asset.
    clock.advance(Duration::from_secs(61));
    assert!(cache.peek("k", P).due);
    let got = cache.refresh("k", P, |v| {
        assert_eq!(v.unwrap().etag.as_deref(), Some("\"e1\""));
        assert_eq!(v.unwrap().headers(), [("If-None-Match", "\"e1\"")]);
        calls.set(calls.get() + 1);
        Ok(Fetched::NotModified)
    });
    assert_eq!(got.unwrap(), Some(svg_asset("a")));
    assert_eq!(calls.get(), 2);
    assert!(!cache.peek("k", P).due);
}

#[test]
fn negative_ttl() {
    let (clock, wall) = TestClock::new();
    let cache = AssetCache::in_memory().with_clock(wall);
    cache.refresh("k", P, |_| Ok(found("a", "x"))).unwrap();
    clock.advance(P.found_ttl);
    // 204: the icon is gone; shown as none for 60 s.
    assert_eq!(cache.refresh("k", P, |_| Ok(Fetched::None)).unwrap(), None);
    let peek = cache.peek("k", P);
    assert_eq!((peek.asset, peek.due, peek.retry_in), (None, false, None));
    clock.advance(Duration::from_secs(59));
    assert!(!cache.peek("k", P).due);
    clock.advance(Duration::from_secs(1));
    assert!(cache.peek("k", P).due);
    // No validators are sent without a cached asset.
    cache
        .refresh("k", P, |v| {
            assert!(v.is_none());
            Ok(Fetched::None)
        })
        .unwrap();
}

#[test]
fn failure_schedule_keeps_previous_asset() {
    let (clock, wall) = TestClock::new();
    let cache = AssetCache::in_memory().with_clock(wall);
    cache.refresh("k", P, |_| Ok(found("a", "x"))).unwrap();
    clock.advance(P.found_ttl);

    for (n, expect) in [2u64, 5, 15, 60, 60].into_iter().enumerate() {
        let err = cache.refresh("k", P, |_| Err(ClientError::Network("down".into())));
        assert!(err.is_err());
        let peek = cache.peek("k", P);
        assert_eq!(peek.asset, Some(svg_asset("a")), "failure {n}");
        assert!(!peek.due);
        // Automatic retries only for the first three failures.
        let auto = n < 3;
        assert_eq!(
            peek.retry_in,
            auto.then(|| Duration::from_secs(expect)),
            "failure {n}"
        );
        clock.advance(Duration::from_secs(expect - 1));
        assert!(!cache.peek("k", P).due);
        clock.advance(Duration::from_secs(1));
        assert!(cache.peek("k", P).due);
    }
    // Any answer resets the counter.
    cache.refresh("k", P, |_| Ok(Fetched::NotModified)).unwrap();
    clock.advance(P.found_ttl);
    let _ = cache.refresh("k", P, |_| Err(ClientError::Timeout));
    assert_eq!(cache.peek("k", P).retry_in, Some(Duration::from_secs(2)));
}

#[test]
fn in_flight_is_not_duplicated() {
    let (_clock, wall) = TestClock::new();
    let cache = AssetCache::in_memory().with_clock(wall);
    let got = cache.refresh("k", P, |_| {
        assert!(!cache.peek("k", P).due, "in flight is not due");
        // A second caller while loading returns the current value at once.
        let inner = cache.refresh("k", P, |_| unreachable!("deduplicated"));
        assert_eq!(inner.unwrap(), None);
        Ok(found("a", "x"))
    });
    assert_eq!(got.unwrap(), Some(svg_asset("a")));
}

#[test]
fn panicking_fetch_clears_loading() {
    let (clock, wall) = TestClock::new();
    let cache = AssetCache::in_memory().with_clock(wall);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = cache.refresh("k", P, |_| panic!("boom"));
    }));
    assert!(result.is_err());
    assert!(!cache.peek("k", P).due);
    clock.advance(P.failure_ttl);
    assert!(cache.peek("k", P).due);
}

#[test]
fn lru_capacity() {
    let (_clock, wall) = TestClock::new();
    let cache = AssetCache::in_memory().with_clock(wall).with_capacity(2);
    cache.refresh("a", P, |_| Ok(found("a", "x"))).unwrap();
    cache.refresh("b", P, |_| Ok(found("b", "x"))).unwrap();
    // Touch "a" so "b" is the least recently used.
    assert!(cache.peek("a", P).asset.is_some());
    cache.refresh("c", P, |_| Ok(found("c", "x"))).unwrap();
    assert!(cache.peek("a", P).asset.is_some());
    assert!(cache.peek("c", P).asset.is_some());
    assert!(cache.peek("b", P).due);
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pc-assets-{name}-{}-{:x}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn disk_round_trip_is_stale_until_revalidated() {
    let dir = temp_dir("disk");
    let (clock, wall) = TestClock::new();
    let first = AssetCache::new(dir.clone()).with_clock(Arc::clone(&wall));
    first.refresh("k", P, |_| Ok(found("a", "\"e1\""))).unwrap();
    first.refresh("gone", P, |_| Ok(found("g", "x"))).unwrap();
    clock.advance(P.found_ttl);
    first.refresh("gone", P, |_| Ok(Fetched::None)).unwrap();
    assert!(dir.join(format!("{}.bin", disk_name("k"))).exists());
    assert!(!dir.join(format!("{}.bin", disk_name("gone"))).exists());

    // A new session: shown at once, but due for revalidation.
    let second = AssetCache::new(dir.clone()).with_clock(Arc::clone(&wall));
    assert_eq!(second.load_disk(), 1);
    let peek = second.peek("k", P);
    assert_eq!(peek.asset, Some(svg_asset("a")));
    assert!(peek.due);
    let got = second.refresh("k", P, |v| {
        assert_eq!(v.unwrap().etag.as_deref(), Some("\"e1\""));
        Ok(Fetched::NotModified)
    });
    assert_eq!(got.unwrap(), Some(svg_asset("a")));

    // Without load_disk, refresh reads the disk entry on a memory miss.
    let third = AssetCache::new(dir.clone()).with_clock(Arc::clone(&wall));
    let got = third.refresh("k", P, |v| {
        assert!(v.is_some());
        Err(ClientError::Timeout)
    });
    assert!(got.is_err());
    assert_eq!(third.peek("k", P).asset, Some(svg_asset("a")));

    // Corrupt and old entries are pruned.
    std::fs::write(dir.join(format!("{}.bin", disk_name("k"))), b"short").unwrap();
    let fourth = AssetCache::new(dir.clone()).with_clock(Arc::clone(&wall));
    assert_eq!(fourth.load_disk(), 0);
    let fifth = AssetCache::new(dir.clone()).with_clock(Arc::clone(&wall));
    fifth.refresh("old", P, |_| Ok(found("o", "x"))).unwrap();
    clock.advance(DISK_MAX_AGE + Duration::from_secs(1));
    let sixth = AssetCache::new(dir.clone()).with_clock(wall);
    assert_eq!(sixth.load_disk(), 0);
    assert!(!dir.join(format!("{}.json", disk_name("old"))).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundled_logo_peek_needs_no_fetch() {
    let cache = AssetCache::in_memory();
    let peek = cache.peek_provider_logo("anthropic");
    assert!(!peek.due);
    assert_eq!(peek.asset.unwrap().kind, AssetKind::Svg);
    assert_eq!(cache.peek_provider_logo(""), Peek::default());
    assert!(cache.peek_provider_logo("fixtures").due);
    assert_eq!(
        cache.logo_url("fixtures"),
        "https://models.dev/logos/fixtures.svg"
    );
}

#[test]
fn default_dir_shape() {
    if let Some(dir) = default_cache_dir() {
        assert!(dir.is_absolute());
        assert!(dir.ends_with("assets"));
        assert!(dir.to_string_lossy().contains("pichamber-native"));
    }
}
