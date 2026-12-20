use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;

const NOW: i64 = 1_700_000_000_000; // 2023-11-14T22:13:20Z

fn b64url(input: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in input.as_bytes().chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn link_for(payload: &Value) -> String {
    format!("pichamber://connect?v=2&p={}", b64url(&payload.to_string()))
}

fn jwk() -> Value {
    json!({"kty": "EC", "crv": "P-256", "x": "xx", "y": "yy", "d": "private"})
}

fn relay_candidate() -> Value {
    json!({"type": "relay", "relayUrl": "wss://relay.test/ws", "serverId": "srv-r",
           "hostEncPubJwk": jwk(), "grant": "g"})
}

fn payload(candidates: Value) -> Value {
    json!({"v": 2, "pairingId": " pid ", "secret": " s3cret ", "label": " Box ",
           "candidates": candidates})
}

#[test]
fn parses_valid_links() {
    let value = payload(json!([
        {"type": "lan", "url": "http://192.168.1.5:3000/#frag", "priority": 1},
        {"type": "tailscale", "url": "https://box.ts.net/", "mode": "private"},
        {"type": "bogus", "url": "http://x"},
        {"type": "tunnel", "url": "ftp://nope"},
        relay_candidate(),
        {"type": "relay", "relayUrl": "https://not-ws", "serverId": "a", "hostEncPubJwk": jwk()},
    ]));
    let parsed = parse_pairing_link_at(&link_for(&value), NOW).unwrap();
    assert_eq!(parsed.pairing_id, "pid");
    assert_eq!(parsed.secret.expose(), "s3cret");
    assert_eq!(parsed.label.as_deref(), Some("Box"));
    assert_eq!(parsed.candidates.len(), 3);
    assert_eq!(
        parsed.candidates[0],
        PairingCandidate::Direct {
            url: "http://192.168.1.5:3000".into()
        }
    );
    assert_eq!(
        parsed.candidates[1],
        PairingCandidate::Direct {
            url: "https://box.ts.net".into()
        }
    );
    let PairingCandidate::Relay(relay) = &parsed.candidates[2] else {
        panic!("relay expected");
    };
    assert_eq!(relay["serverId"], "srv-r");
    // Only the public members survive; the grant is dropped.
    assert_eq!(
        relay["hostEncPubJwk"],
        json!({"kty": "EC", "crv": "P-256", "x": "xx", "y": "yy"})
    );
    assert!(!format!("{parsed:?}").contains("s3cret"));

    // Scheme/host case, trailing slash, fragment, padding all fine.
    let p = b64url(&payload(json!([{"type": "lan", "url": "http://h:1"}])).to_string());
    for link in [
        format!("PiChamber://Connect/?v=2&p={p}=#x"),
        format!("  pichamber://connect?p={p}&v=2  "),
    ] {
        assert!(parse_pairing_link_at(&link, NOW).is_some(), "{link}");
    }
}

#[test]
fn rejects_malformed_links() {
    let good = payload(json!([{"type": "lan", "url": "http://h:1"}]));
    let p = b64url(&good.to_string());
    let bad = [
        String::new(),
        "https://connect?v=2".into(),
        format!("pichamber://other?v=2&p={p}"),
        format!("pichamber://connect?v=1&p={p}"),
        format!("pichamber://connect?p={p}"),
        "pichamber://connect?v=2".into(),
        "pichamber://connect?v=2&p=!!!".into(),
        format!("pichamber://connect?v=2&p={}", b64url("not json")),
        format!("pichamber://connect?v=2&p={}", "A".repeat(20_000)),
        link_for(&json!({"v": 3, "pairingId": "a", "secret": "b",
                         "candidates": [{"type": "lan", "url": "http://h"}]})),
        link_for(
            &json!({"v": 2, "secret": "b", "candidates": [{"type": "lan", "url": "http://h"}]}),
        ),
        link_for(
            &json!({"v": 2, "pairingId": "a", "secret": " ", "candidates": [{"type": "lan", "url": "http://h"}]}),
        ),
        link_for(&json!({"v": 2, "pairingId": "a", "secret": "b", "candidates": []})),
        link_for(
            &json!({"v": 2, "pairingId": "a", "secret": "b", "candidates": [{"type": "lan", "url": "nope"}]}),
        ),
        link_for(&json!({"v": 2, "pairingId": "a", "secret": "b"})),
    ];
    for link in bad {
        assert!(parse_pairing_link_at(&link, NOW).is_none(), "{link:.60}");
    }
    // Relay candidate missing a public key member.
    let mut broken = relay_candidate();
    broken["hostEncPubJwk"]["y"] = "".into();
    assert!(parse_pairing_link_at(&link_for(&payload(json!([broken]))), NOW).is_none());
}

#[test]
fn honors_expiry() {
    let mut value = payload(json!([{"type": "lan", "url": "http://h:1"}]));
    value["expiresAt"] = "2023-11-14T22:13:21Z".into();
    assert!(parse_pairing_link_at(&link_for(&value), NOW).is_some());
    value["expiresAt"] = "2023-11-14T22:13:20.000Z".into();
    assert!(parse_pairing_link_at(&link_for(&value), NOW).is_none());
    value["expiresAt"] = "2023-11-14T23:13:20+01:00".into();
    assert!(parse_pairing_link_at(&link_for(&value), NOW).is_none());
    value["expiresAt"] = "garbage".into();
    assert!(parse_pairing_link_at(&link_for(&value), NOW).is_none());
    assert_eq!(
        pairing::parse_iso_ms("1970-01-02T00:00:00.5Z"),
        Some(86_400_500)
    );
}

// ---------- redeem ----------

#[derive(Clone)]
struct Reply {
    status: u16,
    body: String,
}

type Bodies = Arc<Mutex<Vec<(String, String, Vec<(String, String)>)>>>;

/// Serves `redeem` for POST `/api/client-auth/pairing/redeem` and `health`
/// for GET `/health`, logging (path, body, headers).
fn serve(redeem: Reply, health: Reply) -> (String, Bodies) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let log: Bodies = Arc::default();
    let seen = Arc::clone(&log);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            handle(stream, &redeem, &health, &seen);
        }
    });
    (url, log)
}

fn handle(mut stream: TcpStream, redeem: &Reply, health: &Reply, log: &Bodies) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
    let mut headers = Vec::new();
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((n, v)) = h.trim_end().split_once(':') {
            if n.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
            headers.push((n.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    log.lock()
        .unwrap()
        .push((path.clone(), String::from_utf8(body).unwrap(), headers));
    let reply = if path == "/api/client-auth/pairing/redeem" {
        redeem
    } else if path == "/health" {
        health
    } else {
        &Reply {
            status: 404,
            body: String::new(),
        }
    };
    let response = format!(
        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        reply.status,
        reply.body.len(),
        reply.body
    );
    let _ = stream.write_all(response.as_bytes());
}

fn ok_token() -> Reply {
    Reply {
        status: 200,
        body: json!({"clientToken": "  oc_client_abc  "}).to_string(),
    }
}

fn health(id: &str) -> Reply {
    Reply {
        status: 200,
        body: json!({"serverId": id}).to_string(),
    }
}

fn direct_payload(urls: &[&str], with_relay: bool) -> PairingPayload {
    let mut candidates: Vec<Value> = Vec::new();
    if with_relay {
        candidates.push(relay_candidate());
    }
    candidates.extend(urls.iter().map(|u| json!({"type": "lan", "url": u})));
    parse_pairing_link_at(&link_for(&payload(json!(candidates))), NOW).unwrap()
}

const T: Duration = Duration::from_secs(3);

#[test]
fn redeem_success_sends_expected_body_and_reads_token() {
    let (url, log) = serve(ok_token(), health("srv-1"));
    let parsed = direct_payload(&[&url], false);
    let redeemed = redeem_pairing(&parsed, Some(" inst-1 "), T).unwrap();
    assert_eq!(redeemed.token.expose(), "oc_client_abc");
    assert_eq!(redeemed.direct_url, url);
    assert_eq!(redeemed.label.as_deref(), Some("Box"));
    assert_eq!(redeemed.reported_server_id.as_deref(), Some("srv-1"));
    assert!(redeemed.relay.is_none());

    let log = log.lock().unwrap();
    let (path, body, headers) = &log[0];
    assert_eq!(path, "/api/client-auth/pairing/redeem");
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["pairingId"], "pid");
    assert_eq!(body["secret"], "s3cret");
    assert_eq!(body["clientLabel"], "Box");
    assert_eq!(body["clientKind"], "desktop");
    assert_eq!(body["deviceName"], "PiChamber Desktop");
    assert_eq!(body["dedupeKey"], "desktop:inst-1");
    assert_eq!(
        body["devicePlatform"].as_str(),
        super::pairing::platform_name()
    );
    let header = |n: &str| {
        headers
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header("content-type"), Some("application/json"));
    assert_eq!(header("accept"), Some("application/json"));
    // The health read carries no credentials and no body.
    let (path, body, headers) = &log[1];
    assert_eq!(path, "/health");
    assert!(body.is_empty());
    assert!(headers.iter().all(|(k, _)| k != "authorization"));
}

#[test]
fn redeem_omits_dedupe_key_without_install_id_and_defaults_label() {
    let (url, log) = serve(ok_token(), health("s"));
    let mut parsed = direct_payload(&[&url], false);
    parsed.label = None;
    let redeemed = redeem_pairing(&parsed, None, T).unwrap();
    assert_eq!(redeemed.label, None);
    let body: Value = serde_json::from_str(&log.lock().unwrap()[0].1).unwrap();
    assert!(body.get("dedupeKey").is_none());
    assert_eq!(body["clientLabel"], "PiChamber Desktop");
}

#[test]
fn redeem_tries_next_candidate_after_failure() {
    let (bad, bad_log) = serve(
        Reply {
            status: 403,
            body: "{}".into(),
        },
        health("x"),
    );
    let (no_token, _) = serve(
        Reply {
            status: 200,
            body: json!({"clientToken": "  "}).to_string(),
        },
        health("x"),
    );
    let (good, good_log) = serve(ok_token(), health("srv-good"));
    let dead = "http://127.0.0.1:1";
    let parsed = direct_payload(&[dead, &bad, &no_token, &good], true);
    let redeemed = redeem_pairing(&parsed, None, T).unwrap();
    assert_eq!(redeemed.direct_url, good);
    assert_eq!(redeemed.reported_server_id.as_deref(), Some("srv-good"));
    // The relay descriptor is kept alongside the direct address.
    assert_eq!(redeemed.relay.as_ref().unwrap()["serverId"], "srv-r");
    assert_eq!(bad_log.lock().unwrap().len(), 1);
    assert_eq!(good_log.lock().unwrap().len(), 2);
}

#[test]
fn redeem_failures() {
    let (bad, _) = serve(
        Reply {
            status: 401,
            body: "{}".into(),
        },
        health("x"),
    );
    let parsed = direct_payload(&[&bad], false);
    assert_eq!(
        redeem_pairing(&parsed, None, T),
        Err(PairingError::RedeemFailed)
    );

    // Relay-only: nothing to contact.
    let relay_only =
        parse_pairing_link_at(&link_for(&payload(json!([relay_candidate()]))), NOW).unwrap();
    let err = redeem_pairing(&relay_only, None, T).unwrap_err();
    assert_eq!(err, PairingError::RelayUnsupported);
    assert!(err.message().contains("relay"));
    assert!(err.message().contains("not support"));
}

#[test]
fn redeem_does_not_follow_redirects_with_the_secret() {
    let (target, target_log) = serve(ok_token(), health("x"));
    let location = format!("{target}/api/client-auth/pairing/redeem");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 307 X\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            );
        }
    });
    let parsed = direct_payload(&[&url], false);
    assert_eq!(
        redeem_pairing(&parsed, None, T),
        Err(PairingError::RedeemFailed)
    );
    assert!(target_log.lock().unwrap().is_empty());
}

#[test]
fn error_messages_match_the_react_ui() {
    assert_eq!(
        PairingError::InvalidLink.message(),
        "Invalid PiChamber connection link."
    );
    assert_eq!(
        PairingError::RedeemFailed.message(),
        "Invalid URL (must be http/https)"
    );
}

// ---------- merge ----------

fn host(id: &str, url: &str, server_id: Option<&str>) -> DesktopHost {
    DesktopHost {
        id: id.into(),
        label: format!("old-{id}"),
        url: url.into(),
        api_url: Some(url.into()),
        client_token: Some(Secret::new("old-token")),
        request_headers: [("X-Edge".to_owned(), "1".to_owned())].into(),
        server_id: server_id.map(str::to_owned),
        relay: None,
    }
}

fn redeemed(url: &str, label: Option<&str>, reported: Option<&str>) -> RedeemedHost {
    RedeemedHost {
        token: Secret::new("new-token"),
        direct_url: url.into(),
        relay: None,
        label: label.map(str::to_owned),
        reported_server_id: reported.map(str::to_owned),
    }
}

#[test]
fn import_adds_new_host_first() {
    let mut config = HostsConfig {
        hosts: vec![host("a", "http://a.test", None)],
        default_host_id: Some("a".into()),
        initial_host_choice_completed: false,
    };
    let id = config.import_paired(redeemed("http://b.test:3000", Some("B"), Some("srv-b")));
    assert_eq!(config.hosts.len(), 2);
    let added = &config.hosts[0];
    assert_eq!(added.id, id);
    assert_ne!(id, "a");
    assert_eq!(added.label, "B");
    assert_eq!(added.url, "http://b.test:3000");
    assert_eq!(added.api_url.as_deref(), Some("http://b.test:3000"));
    assert_eq!(added.client_token.as_ref().unwrap().expose(), "new-token");
    assert_eq!(added.server_id.as_deref(), Some("srv-b"));
    assert!(config.initial_host_choice_completed);
    assert_eq!(config.default_host_id.as_deref(), Some("a"));

    // No label: the redacted URL.
    let id = config.import_paired(redeemed("http://c.test/?token=x", None, None));
    assert_eq!(config.hosts[0].id, id);
    assert_eq!(config.hosts[0].label, "http://c.test/?token=%5BREDACTED%5D");
    assert_eq!(config.hosts[0].server_id, None);
}

#[test]
fn import_replaces_same_url_row_keeping_id_headers_and_pin() {
    let mut config = HostsConfig {
        hosts: vec![
            host("x", "http://other.test", None),
            host("a", "http://a.test:3000/", Some("pin-a")),
        ],
        ..Default::default()
    };
    let id = config.import_paired(redeemed("http://a.test:3000/", None, Some("pin-a")));
    assert_eq!(id, "a");
    assert_eq!(config.hosts.len(), 2);
    let row = &config.hosts[1];
    assert_eq!(row.label, "old-a"); // keeps the old label when the link has none
    assert_eq!(row.client_token.as_ref().unwrap().expose(), "new-token");
    assert_eq!(row.request_headers.len(), 1);
    assert_eq!(row.server_id.as_deref(), Some("pin-a"));

    // Link label wins; a stale pin is kept, a missing one is adopted.
    config.import_paired(redeemed("http://a.test:3000/", Some("Renamed"), None));
    assert_eq!(config.hosts[1].label, "Renamed");
    let mut config = HostsConfig {
        hosts: vec![host("u", "http://u.test", None)],
        ..Default::default()
    };
    config.import_paired(redeemed("http://u.test/", None, Some("fresh")));
    assert_eq!(config.hosts[0].server_id.as_deref(), Some("fresh"));
}

#[test]
fn import_never_overwrites_a_different_server_at_a_reused_address() {
    let mut config = HostsConfig {
        hosts: vec![host("a", "http://a.test", Some("pin-a"))],
        ..Default::default()
    };
    let id = config.import_paired(redeemed("http://a.test/", None, Some("someone-else")));
    assert_ne!(id, "a");
    assert_eq!(config.hosts.len(), 2);
    assert_eq!(
        config
            .find("a")
            .unwrap()
            .client_token
            .as_ref()
            .unwrap()
            .expose(),
        "old-token"
    );
}

#[test]
fn import_matches_same_server_over_another_address() {
    let mut config = HostsConfig {
        hosts: vec![host("a", "http://lan.test", Some("srv"))],
        ..Default::default()
    };
    let id = config.import_paired(redeemed("https://box.ts.net", None, Some("srv")));
    assert_eq!(id, "a");
    assert_eq!(config.hosts.len(), 1);
    assert_eq!(config.hosts[0].url, "https://box.ts.net");
    assert_eq!(config.hosts[0].server_id.as_deref(), Some("srv"));
}

#[test]
fn import_saves_the_relay_descriptor_and_matches_by_relay_server_id() {
    let relay = json!({"relayUrl": "wss://relay.test/ws", "serverId": "srv-r",
                       "hostEncPubJwk": {"kty": "EC", "crv": "P-256", "x": "x", "y": "y"}});
    let mut old = host("a", "http://old-address.test", None);
    old.relay = Some(relay.clone());
    let mut config = HostsConfig {
        hosts: vec![host("z", "http://z.test", None), old],
        ..Default::default()
    };
    let mut paired = redeemed("http://new-address.test", None, None);
    paired.relay = Some(relay.clone());
    assert_eq!(config.import_paired(paired), "a");
    assert_eq!(config.hosts.len(), 2);
    assert_eq!(config.hosts[1].relay, Some(relay));
    assert_eq!(config.hosts[1].url, "http://new-address.test");
}
