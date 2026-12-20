use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::*;

// ---------- URLs ----------

#[test]
fn normalizes_like_new_url() {
    let n = |s: &str| normalize_host_url(s);
    assert_eq!(
        n("  HTTP://Example.COM:80  ").as_deref(),
        Some("http://example.com/")
    );
    assert_eq!(
        n("https://h.test:443/a/./b/../c#frag").as_deref(),
        Some("https://h.test/a/c")
    );
    assert_eq!(
        n("http://h:3000/x?y=1#z").as_deref(),
        Some("http://h:3000/x?y=1")
    );
    assert_eq!(
        n("http://[::1]:8080").as_deref(),
        Some("http://[::1]:8080/")
    );
    assert_eq!(n("http://u:p@h/").as_deref(), Some("http://u:p@h/"));
    // Idempotent.
    let once = n("http://Host:81/a/").unwrap();
    assert_eq!(n(&once).as_deref(), Some(once.as_str()));
    for bad in [
        "",
        "   ",
        "ftp://h",
        "ws://h",
        "h:3000",
        "http://",
        "http://h:99999",
        "http://a b",
        "javascript:1",
    ] {
        assert_eq!(n(bad), None, "{bad}");
    }
}

#[test]
fn redacts_credentials_and_sensitive_query_keys() {
    assert_eq!(
        redact_sensitive_url("http://user:pw@h.test/p?t=abc&x=1&apiKey=k"),
        "http://h.test/p?t=%5BREDACTED%5D&x=1&apiKey=%5BREDACTED%5D"
    );
    // Untouched query is not re-encoded.
    assert_eq!(
        redact_sensitive_url("http://h.test/?a=b%20c"),
        "http://h.test/?a=b%20c"
    );
    assert_eq!(redact_sensitive_url("http://h.test"), "http://h.test/");
    // Duplicate sensitive keys collapse like URLSearchParams.set.
    assert_eq!(
        redact_sensitive_url("http://h/?token=1&token=2"),
        "http://h/?token=%5BREDACTED%5D"
    );
    assert_eq!(redact_sensitive_url("not a url"), "not a url");
}

#[test]
fn resolves_connect_links() {
    let link = resolve_host_url("https://t.example.com/connect/?t=SECRET#x").unwrap();
    assert_eq!(link.kind, HostUrlKind::TunnelConnectLink);
    assert_eq!(link.persisted_url, "https://t.example.com");
    assert_eq!(
        link.redeem_url.as_deref(),
        Some("https://t.example.com/connect/?t=SECRET")
    );
    let plain = resolve_host_url("http://h:1/connect").unwrap();
    assert_eq!(plain.kind, HostUrlKind::NormalHost);
    assert_eq!(plain.redeem_url, None);
    assert_eq!(resolve_host_url("nope"), None);
}

#[test]
fn endpoint_urls_keep_path_prefix_and_query() {
    assert_eq!(
        url::endpoint_url("http://h:1", "/health").as_deref(),
        Some("http://h:1/health")
    );
    assert_eq!(
        url::endpoint_url("http://h/base/", "/api/version").as_deref(),
        Some("http://h/base/api/version")
    );
    assert_eq!(
        url::endpoint_url("http://h/b?x=1", "/health").as_deref(),
        Some("http://h/b/health?x=1")
    );
}

// ---------- sanitizers ----------

#[test]
fn sanitizes_tokens_and_headers() {
    assert!(sanitize_client_token("   ").is_none());
    assert_eq!(
        sanitize_client_token(" oc_client_x ").unwrap().expose(),
        "oc_client_x"
    );

    let raw: BTreeMap<String, String> = [
        (" X-A ", " 1 "),
        ("Authorization", "Bearer x"),
        ("authorization", "y"),
        ("Bad:Name", "v"),
        ("Bad\nName", "v"),
        ("Empty", "  "),
        ("", "v"),
        ("X-B", "line\nbreak"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let clean = sanitize_request_headers(&raw);
    assert_eq!(clean.len(), 1);
    assert_eq!(clean["X-A"], "1");
}

fn jwk() -> Value {
    json!({"kty": "EC", "crv": "P-256", "x": "a", "y": "b"})
}

#[test]
fn relay_descriptor_is_validated_and_rebuilt() {
    let ok = json!({"relayUrl": " wss://r.example/ ", "serverId": " s1 ", "hostEncPubJwk": jwk(), "grant": "once"});
    let clean = sanitize_relay(&ok).unwrap();
    assert_eq!(
        clean,
        json!({"relayUrl": "wss://r.example/", "serverId": "s1", "hostEncPubJwk": jwk()})
    );
    assert!(
        sanitize_relay(&json!({"relayUrl": "https://r", "serverId": "s", "hostEncPubJwk": jwk()}))
            .is_none()
    );
    assert!(
        sanitize_relay(
            &json!({"relayUrl": "wss://r", "serverId": "s", "hostEncPubJwk": {"kty": "EC"}})
        )
        .is_none()
    );
    assert!(
        sanitize_relay(&json!({"relayUrl": "wss://r", "serverId": "", "hostEncPubJwk": jwk()}))
            .is_none()
    );
    assert!(sanitize_relay(&json!("x")).is_none());
}

#[test]
fn stored_host_entries_follow_build_stored_host_entry() {
    let direct = DesktopHost::from_json(&json!({
        "id": " h1 ", "url": "HTTP://Box.local:3000#x", "label": "  ",
        "clientToken": " tok ", "requestHeaders": {"X-A": "1", "Authorization": "no"},
        "serverId": " srv ", "future": true
    }))
    .unwrap();
    assert_eq!(direct.id, "h1");
    assert_eq!(direct.url, "http://box.local:3000/");
    assert_eq!(direct.api_url.as_deref(), Some("http://box.local:3000/"));
    assert_eq!(direct.label, "http://box.local:3000/");
    assert_eq!(direct.client_token.as_ref().unwrap().expose(), "tok");
    assert_eq!(direct.request_headers.len(), 1);
    assert_eq!(direct.server_id.as_deref(), Some("srv"));

    // Relay-only: pseudo URL, no apiUrl, no server pin.
    let relay = DesktopHost::from_json(&json!({
        "id": "r1", "url": "not-a-url", "serverId": "pin",
        "relay": {"relayUrl": "wss://r", "serverId": "S", "hostEncPubJwk": jwk()}
    }))
    .unwrap();
    assert_eq!(relay.url, "relay://S");
    assert_eq!(relay.label, "relay://S");
    assert!(relay.api_url.is_none() && relay.server_id.is_none());
    assert_eq!(relay.expected_server_id(), Some("S"));
    assert!(relay.direct_url().is_none());

    assert!(DesktopHost::from_json(&json!({"id": "local", "url": "http://h"})).is_none());
    assert!(DesktopHost::from_json(&json!({"id": "", "url": "http://h"})).is_none());
    assert!(DesktopHost::from_json(&json!({"id": "x", "url": "ftp://h"})).is_none());
    let long = "a".repeat(400);
    let pinned =
        DesktopHost::from_json(&json!({"id": "x", "url": "http://h", "serverId": long})).unwrap();
    assert_eq!(pinned.server_id.unwrap().len(), 256);
}

// ---------- store ----------

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pc-hosts-{name}-{}-{:x}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn read_json(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn relay_value() -> Value {
    json!({"relayUrl": "wss://r.example", "serverId": "S", "hostEncPubJwk": jwk()})
}

#[test]
fn write_preserves_unrelated_keys_and_the_portable_split() {
    let dir = temp_dir("split");
    std::fs::create_dir_all(&dir).unwrap();
    let paths = SettingsPaths::new(&dir);
    std::fs::write(
        &paths.settings,
        json!({"__pichamberSettingsScope": "portable-v1", "fontSize": 110}).to_string(),
    )
    .unwrap();
    std::fs::write(
        &paths.runtime_state,
        json!({
            "desktopLocalClientToken": "oc_local", "desktopWindowState": {"x": 1},
            "desktopHosts": [
                {"id": "a", "url": "http://a.test", "label": "A"},
                {"id": "r", "url": "relay://S", "label": "Relay", "relay": relay_value()},
                {"id": "junk"}
            ],
            "desktopDefaultHostId": " a ", "futureKey": [1, 2]
        })
        .to_string(),
    )
    .unwrap();
    let portable_before = std::fs::read_to_string(&paths.settings).unwrap();

    let mut config = read_hosts(&paths);
    assert_eq!(config.hosts.len(), 2, "junk dropped on read");
    assert_eq!(config.default_host_id.as_deref(), Some("a"));
    assert!(!config.initial_host_choice_completed);
    config
        .add_host(&ManualHostInput {
            label: "New".into(),
            url: "http://new.test:9".into(),
            token: "tok".into(),
            headers: BTreeMap::new(),
        })
        .unwrap();
    write_hosts(&paths, &config).unwrap();

    // settings.json is never written; local keys survive in runtime-state.
    assert_eq!(
        std::fs::read_to_string(&paths.settings).unwrap(),
        portable_before
    );
    let root = read_json(&paths.runtime_state);
    assert_eq!(root["desktopLocalClientToken"], "oc_local");
    assert_eq!(root["desktopWindowState"], json!({"x": 1}));
    assert_eq!(root["futureKey"], json!([1, 2]));
    assert_eq!(root["desktopDefaultHostId"], "a");
    assert_eq!(root["desktopInitialHostChoiceCompleted"], true);
    assert!(
        root.get("fontSize").is_none(),
        "portable keys are not copied once split"
    );
    let hosts = root["desktopHosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 3);
    assert_eq!(hosts[0]["label"], "New");
    assert_eq!(hosts[0]["clientToken"], "tok");
    // The relay host round-trips byte for byte.
    assert_eq!(hosts[2]["relay"], relay_value());
    assert_eq!(hosts[2]["url"], "relay://S");

    assert_eq!(read_hosts(&paths), config);
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&paths.runtime_state)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsplit_settings_merge_with_runtime_state_winning() {
    let dir = temp_dir("legacy");
    std::fs::create_dir_all(&dir).unwrap();
    let paths = SettingsPaths::new(&dir);
    std::fs::write(
        &paths.settings,
        json!({"fontSize": 100, "desktopDefaultHostId": "old", "desktopHosts": [{"id": "a", "url": "http://a.test"}]})
            .to_string(),
    )
    .unwrap();
    std::fs::write(
        &paths.runtime_state,
        json!({"desktopDefaultHostId": "a"}).to_string(),
    )
    .unwrap();
    let config = read_hosts(&paths);
    assert_eq!(config.default_host_id.as_deref(), Some("a"));
    assert_eq!(config.hosts.len(), 1);

    write_hosts(&paths, &config).unwrap();
    // Electron copies the merged root into runtime-state; so do we.
    assert_eq!(read_json(&paths.runtime_state)["fontSize"], 100);
    assert_eq!(read_json(&paths.settings)["desktopDefaultHostId"], "old");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_or_corrupt_files_read_as_empty_and_create_on_write() {
    let dir = temp_dir("fresh").join("nested");
    let paths = SettingsPaths::new(&dir);
    assert_eq!(read_hosts(&paths), HostsConfig::default());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&paths.runtime_state, "{ not json").unwrap();
    assert_eq!(read_hosts(&paths), HostsConfig::default());
    std::fs::write(&paths.runtime_state, "[1]").unwrap();
    assert_eq!(read_hosts(&paths), HostsConfig::default());

    write_hosts(&paths, &HostsConfig::default()).unwrap();
    let root = read_json(&paths.runtime_state);
    assert_eq!(root["desktopHosts"], json!([]));
    assert_eq!(root["desktopDefaultHostId"], Value::Null);
    assert!(root.get("desktopInitialHostChoiceCompleted").is_none());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

// ---------- operations ----------

fn input(label: &str, url: &str) -> ManualHostInput {
    ManualHostInput {
        label: label.into(),
        url: url.into(),
        token: String::new(),
        headers: BTreeMap::new(),
    }
}

#[test]
fn add_update_remove_and_default() {
    let mut config = HostsConfig::default();
    let a = config.add_host(&input("", "http://a.test:3000")).unwrap();
    let b = config.add_host(&input("Bee", "http://b.test")).unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(a.id.len(), 36);
    assert_eq!(a.id.as_bytes()[14], b'4');
    assert_eq!(config.hosts[0].id, b.id, "newest first");
    assert_eq!(
        config.hosts[1].label, "http://a.test:3000/",
        "label falls back to the redacted URL"
    );
    assert!(config.initial_host_choice_completed);
    assert_eq!(
        config.add_host(&input("x", "ftp://x")),
        Err(HostsError::InvalidUrl)
    );

    // Connect link: persist the origin, hand back the link.
    let link = config
        .add_host(&input("L", "https://t.example.com/connect?t=S"))
        .unwrap();
    assert_eq!(
        link.redeem_url.as_deref(),
        Some("https://t.example.com/connect?t=S")
    );
    assert_eq!(config.find(&link.id).unwrap().url, "https://t.example.com/");

    // Editing the address drops the pin; keeping it keeps the pin.
    config
        .hosts
        .iter_mut()
        .find(|h| h.id == a.id)
        .unwrap()
        .server_id = Some("pin".into());
    let mut edit = input("A", "http://a.test:3000/");
    edit.token = " newtok ".into();
    config.update_host(&a.id, &edit).unwrap();
    let host = config.find(&a.id).unwrap();
    assert_eq!(host.server_id.as_deref(), Some("pin"));
    assert_eq!(host.client_token.as_ref().unwrap().expose(), "newtok");
    config
        .update_host(&a.id, &input("A", "http://elsewhere.test"))
        .unwrap();
    let host = config.find(&a.id).unwrap();
    assert_eq!(host.server_id, None);
    assert!(host.client_token.is_none(), "form replaces the token");
    assert_eq!(
        config.update_host("nope", &edit),
        Err(HostsError::UnknownHost)
    );

    // Relay-only hosts are not editable.
    config
        .hosts
        .push(DesktopHost::from_json(&json!({"id": "r", "relay": relay_value()})).unwrap());
    assert_eq!(config.update_host("r", &edit), Err(HostsError::NotEditable));

    assert_eq!(config.effective_default_id(), "local");
    config.set_default(&b.id).unwrap();
    assert_eq!(config.default_host_id.as_deref(), Some(b.id.as_str()));
    assert_eq!(config.set_default("ghost"), Err(HostsError::UnknownHost));
    config.set_default(LOCAL_HOST_ID).unwrap();
    config.set_default(&b.id).unwrap();
    assert!(config.remove_host(&b.id));
    assert_eq!(
        config.default_host_id.as_deref(),
        Some("local"),
        "removed default falls back to local"
    );
    assert!(!config.remove_host(&b.id));
}

#[test]
fn learns_a_pin_only_when_unpinned_and_verified() {
    let mut config = HostsConfig::default();
    let id = config.add_host(&input("A", "http://a.test")).unwrap().id;
    let result = |status, id: Option<&str>| ProbeResult {
        status,
        latency_ms: 1,
        reported_server_id: id.map(str::to_owned),
    };
    assert!(!config.learn_server_id(&id, &result(ProbeStatus::Unreachable, Some("s"))));
    assert!(!config.learn_server_id(&id, &result(ProbeStatus::WrongService, Some("s"))));
    assert!(!config.learn_server_id(&id, &result(ProbeStatus::Ok, None)));
    assert!(config.learn_server_id(&id, &result(ProbeStatus::Auth, Some("s"))));
    assert_eq!(config.find(&id).unwrap().server_id.as_deref(), Some("s"));
    assert!(!config.learn_server_id(&id, &result(ProbeStatus::Ok, Some("other"))));
    assert_eq!(config.find(&id).unwrap().server_id.as_deref(), Some("s"));
}

// ---------- boot target ----------

#[test]
fn boot_target_choice() {
    let mut config = HostsConfig::default();
    let a = config.add_host(&input("A", "http://a.test")).unwrap().id;
    config
        .hosts
        .push(DesktopHost::from_json(&json!({"id": "r", "relay": relay_value()})).unwrap());

    assert_eq!(boot_target(&config, None), BootTarget::Local);
    config.set_default(&a).unwrap();
    match boot_target(&config, None) {
        BootTarget::Remote(host) => assert_eq!(host.id, a),
        other => panic!("{other:?}"),
    }
    // The env URL wins, tokenless.
    match boot_target(&config, Some(" https://Env.test:8443/x ")) {
        BootTarget::Remote(host) => {
            assert_eq!(host.id, ENV_HOST_ID);
            assert_eq!(host.direct_url(), Some("https://env.test:8443/x"));
            assert!(host.client_token.is_none());
        }
        other => panic!("{other:?}"),
    }
    // An invalid env URL is ignored.
    assert!(matches!(boot_target(&config, Some("nonsense")), BootTarget::Remote(h) if h.id == a));
    // Relay-only, unknown and local defaults boot local.
    config.set_default("r").unwrap();
    assert_eq!(boot_target(&config, None), BootTarget::Local);
    config.default_host_id = Some("gone".into());
    assert_eq!(boot_target(&config, None), BootTarget::Local);
    config.set_default(LOCAL_HOST_ID).unwrap();
    assert_eq!(boot_target(&config, None), BootTarget::Local);
}

// ---------- view model ----------

#[test]
fn list_items_sort_and_render() {
    let mut config = HostsConfig::default();
    let zed = config
        .add_host(&input("zed", "http://10.0.0.5:3000"))
        .unwrap()
        .id;
    let alpha = config
        .add_host(&input("Alpha", "https://box.tail1234.ts.net/?token=SECRET"))
        .unwrap()
        .id;
    let beta = config
        .add_host(&input("beta", "https://example.com"))
        .unwrap()
        .id;
    config.hosts.push(
        DesktopHost::from_json(&json!({"id": "r", "label": "Relay", "relay": relay_value()}))
            .unwrap(),
    );
    config.set_default(&zed).unwrap();

    let mut probes = HashMap::new();
    probes.insert(
        alpha.clone(),
        ProbeSnapshot {
            status: ProbeStatus::Ok,
            latency_ms: 12,
        },
    );
    probes.insert(
        beta.clone(),
        ProbeSnapshot {
            status: ProbeStatus::Auth,
            latency_ms: 40,
        },
    );
    let ctx = ListContext {
        local_origin: Some("http://127.0.0.1:4000"),
        current_host_id: &alpha,
        probes: &probes,
        probing: false,
    };
    let items = server_list_items(&config, &ctx);
    let order: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    // current, default, then label order.
    assert_eq!(order, ["Alpha", "zed", "beta", "Local", "Relay"]);

    let alpha_item = &items[0];
    assert!(alpha_item.is_current && !alpha_item.is_default);
    assert_eq!(alpha_item.status_text(), "Connected");
    assert_eq!(alpha_item.status.tone(), StatusTone::Success);
    assert_eq!(alpha_item.latency_ms, Some(12));
    assert_eq!(alpha_item.routes[0].kind, RouteKind::Tailscale);
    assert_eq!(alpha_item.routes[0].label(), "Tailscale");
    let address = alpha_item.display_address().unwrap();
    assert!(!address.contains("SECRET"), "{address}");
    assert!(alpha_item.active_route.is_some());
    assert!(alpha_item.can_edit && alpha_item.can_remove);

    assert!(items[1].is_default);
    assert_eq!(items[1].routes[0].kind, RouteKind::Lan);
    assert_eq!(items[1].status_text(), "Unknown");
    assert_eq!(items[2].status_text(), "Sign-in required");
    assert_eq!(items[2].routes[0].kind, RouteKind::Direct);
    assert!(items[2].active_route.is_none());

    let local = items.iter().find(|i| i.is_local).unwrap();
    assert!(!local.can_edit && !local.can_remove);
    assert_eq!(local.routes[0].kind, RouteKind::Local);
    assert_eq!(local.display_address(), Some("http://127.0.0.1:4000/"));

    let relay = items.iter().find(|i| i.id == "r").unwrap();
    assert_eq!(
        relay.routes,
        vec![ServerRoute {
            kind: RouteKind::Relay,
            address: None
        }]
    );
    assert!(!relay.can_edit && relay.can_remove);

    // Quiet refresh: a probing, never-probed host reads Checking.
    let probing = ListContext {
        probing: true,
        ..ctx
    };
    let items = server_list_items(&config, &probing);
    assert!(
        items
            .iter()
            .any(|i| i.status == ServerStatus::Checking && i.refreshing)
    );
    assert!(items.iter().find(|i| i.id == alpha).unwrap().status == ServerStatus::Connected);
}

#[test]
fn local_is_default_when_unset_and_sort_is_stable_on_case() {
    let config = HostsConfig::default();
    let probes = HashMap::new();
    let ctx = ListContext {
        local_origin: None,
        current_host_id: "local",
        probes: &probes,
        probing: false,
    };
    let items = server_list_items(&config, &ctx);
    assert_eq!(items.len(), 1);
    assert!(items[0].is_default && items[0].is_current);
    assert!(items[0].routes[0].address.is_none());

    let mut list = server_list_items(
        &HostsConfig {
            hosts: ["b", "A", "a", "B"]
                .iter()
                .map(|l| {
                    DesktopHost::from_json(
                        &json!({"id": format!("id-{l}"), "label": l, "url": "http://h"}),
                    )
                    .unwrap()
                })
                .collect(),
            default_host_id: None,
            initial_host_choice_completed: true,
        },
        &ListContext {
            current_host_id: "none",
            ..ctx
        },
    );
    list.retain(|i| !i.is_local);
    let labels: Vec<&str> = list.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["a", "A", "b", "B"]);
}

#[test]
fn route_classification() {
    assert_eq!(
        classify_direct_route("http://192.168.1.4:3000"),
        RouteKind::Lan
    );
    assert_eq!(classify_direct_route("http://172.20.0.1"), RouteKind::Lan);
    assert_eq!(
        classify_direct_route("http://172.32.0.1"),
        RouteKind::Direct
    );
    assert_eq!(classify_direct_route("http://mac.local"), RouteKind::Lan);
    assert_eq!(
        classify_direct_route("https://x.trycloudflare.com"),
        RouteKind::Tunnel
    );
    assert_eq!(
        classify_direct_route("https://x.ts.net"),
        RouteKind::Tailscale
    );
    assert_eq!(
        classify_direct_route("https://pichamber.dev"),
        RouteKind::Direct
    );
    assert_eq!(
        probe_status_to_server_status(ProbeStatus::Unreachable),
        ServerStatus::Offline
    );
    assert!(ServerStatus::Offline.is_blocked() && !ServerStatus::SignInRequired.is_blocked());
}

// ---------- probe ----------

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

type Routes = Vec<(&'static str, u16, String)>;

/// Serve `routes` (exact path match, query ignored; unknown paths 404)
/// forever on a detached thread; returns the base URL and the request log.
fn serve(routes: Routes) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            handle(stream, &routes, &log);
        }
    });
    (url, seen)
}

fn handle(mut stream: TcpStream, routes: &Routes, log: &Mutex<Vec<Seen>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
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
    let path = target.split('?').next().unwrap_or("").to_owned();
    log.lock().unwrap().push(Seen { target, headers });
    let (status, body) = routes
        .iter()
        .find(|(p, _, _)| *p == path)
        .map_or((404, String::new()), |(_, s, b)| (*s, b.clone()));
    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn version_body(server_id: Option<&str>) -> String {
    let mut body = json!({
        "status": "ok",
        "compatibility": {"apiVersion": 1, "minClientApiVersion": 1, "capabilities": ["api.runtime-url.v1"]}
    });
    if let Some(id) = server_id {
        body["serverId"] = id.into();
    }
    body.to_string()
}

fn probe(url: &str, token: Option<&str>, expected: Option<&str>) -> ProbeResult {
    let headers: BTreeMap<String, String> = [
        ("X-Edge".to_owned(), "1".to_owned()),
        ("Authorization".to_owned(), "evil".to_owned()),
    ]
    .into();
    probe_host(
        url,
        token.map(Secret::new).as_ref(),
        &headers,
        expected,
        Duration::from_secs(3),
    )
    .unwrap()
}

#[test]
fn classifies_version_payloads() {
    let c = |v: Value| classify_version_payload(Some(&v));
    assert_eq!(classify_version_payload(None), ProbeStatus::WrongService);
    assert_eq!(c(json!({"status": "ok"})), ProbeStatus::WrongService);
    assert_eq!(
        c(json!({"status": "nope", "compatibility": {}})),
        ProbeStatus::WrongService
    );
    assert_eq!(
        c(json!({"status": "ok", "compatibility": {"capabilities": []}})),
        ProbeStatus::Incompatible
    );
    assert_eq!(
        c(
            json!({"status": "ok", "compatibility": {"apiVersion": 2, "capabilities": ["api.runtime-url.v1"]}})
        ),
        ProbeStatus::UpdateRecommended
    );
    assert_eq!(
        c(
            json!({"status": "ok", "compatibility": {"apiVersion": 1, "minClientApiVersion": 2, "capabilities": ["api.runtime-url.v1"]}})
        ),
        ProbeStatus::UpdateRecommended
    );
    // minClientApiVersion absent is fine.
    assert_eq!(
        c(
            json!({"status": "ok", "compatibility": {"apiVersion": 1, "capabilities": ["api.runtime-url.v1"]}})
        ),
        ProbeStatus::Ok
    );
}

#[test]
fn probe_ok_sends_bearer_and_headers_and_reports_identity() {
    let (url, seen) = serve(vec![
        ("/api/version", 200, version_body(Some(" srv-1 "))),
        ("/auth/session", 200, "{}".into()),
    ]);
    let result = probe(&url, Some(" tok "), None);
    assert_eq!(result.status, ProbeStatus::Ok);
    assert_eq!(result.reported_server_id.as_deref(), Some("srv-1"));
    let log = seen.lock().unwrap().clone();
    assert_eq!(
        log.iter().map(|s| s.target.as_str()).collect::<Vec<_>>(),
        ["/api/version", "/auth/session"]
    );
    for request in &log {
        assert_eq!(request.header("authorization"), Some("Bearer tok"));
        assert_eq!(request.header("x-edge"), Some("1"));
        assert_eq!(request.header("accept"), Some("application/json"));
    }
}

#[test]
fn probe_without_token_sends_no_authorization() {
    let (url, seen) = serve(vec![
        ("/api/version", 200, version_body(None)),
        ("/auth/session", 200, "{}".into()),
    ]);
    let result = probe(&url, None, None);
    assert_eq!(result.status, ProbeStatus::Ok);
    assert_eq!(result.reported_server_id, None);
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|s| s.header("authorization").is_none())
    );
}

#[test]
fn probe_auth_and_unreachable_classification() {
    let (url, _) = serve(vec![("/api/version", 401, "{}".into())]);
    assert_eq!(probe(&url, Some("t"), None).status, ProbeStatus::Auth);

    let (url, _) = serve(vec![("/api/version", 403, "{}".into())]);
    assert_eq!(probe(&url, Some("t"), None).status, ProbeStatus::Auth);

    // Session endpoint rejects the credential after a good version.
    let (url, _) = serve(vec![
        ("/api/version", 200, version_body(None)),
        ("/auth/session", 401, "{}".into()),
    ]);
    assert_eq!(probe(&url, Some("t"), None).status, ProbeStatus::Auth);

    let (url, _) = serve(vec![
        ("/api/version", 200, version_body(None)),
        ("/auth/session", 500, "{}".into()),
    ]);
    assert_eq!(
        probe(&url, Some("t"), None).status,
        ProbeStatus::Unreachable
    );

    // 404 / 500 on /api/version: unreachable (an older or foreign server).
    let (url, _) = serve(vec![]);
    assert_eq!(probe(&url, None, None).status, ProbeStatus::Unreachable);

    // Nothing listening.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    assert_eq!(probe(&closed, None, None).status, ProbeStatus::Unreachable);
}

#[test]
fn probe_wrong_service_incompatible_and_update_recommended() {
    let (url, _) = serve(vec![("/api/version", 200, "<html>hi</html>".into())]);
    assert_eq!(probe(&url, None, None).status, ProbeStatus::WrongService);

    let (url, _) = serve(vec![(
        "/api/version",
        200,
        json!({"status": "ok", "compatibility": {"capabilities": []}}).to_string(),
    )]);
    assert_eq!(probe(&url, None, None).status, ProbeStatus::Incompatible);

    let newer = json!({"status": "ok", "serverId": "s", "compatibility": {"apiVersion": 2, "capabilities": ["api.runtime-url.v1"]}});
    let (url, seen) = serve(vec![("/api/version", 200, newer.to_string())]);
    let result = probe(&url, None, None);
    assert_eq!(result.status, ProbeStatus::UpdateRecommended);
    assert_eq!(result.reported_server_id.as_deref(), Some("s"));
    // update-recommended returns before the session check.
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn pinned_identity_is_checked_before_the_bearer_is_sent() {
    let routes = || {
        vec![
            ("/health", 200, json!({"serverId": "actual"}).to_string()),
            ("/api/version", 200, version_body(Some("actual"))),
            ("/auth/session", 200, "{}".into()),
        ]
    };
    let (url, seen) = serve(routes());
    let result = probe(&url, Some("secret-token"), Some("pinned"));
    assert_eq!(result.status, ProbeStatus::WrongService);
    assert_eq!(result.reported_server_id.as_deref(), Some("actual"));
    let log = seen.lock().unwrap().clone();
    assert_eq!(log.len(), 1, "only /health was fetched");
    assert_eq!(log[0].target, "/health");
    assert!(log[0].header("authorization").is_none());

    let (url, seen) = serve(routes());
    let result = probe(&url, Some("secret-token"), Some(" actual "));
    assert_eq!(result.status, ProbeStatus::Ok);
    assert_eq!(result.reported_server_id.as_deref(), Some("actual"));
    assert_eq!(seen.lock().unwrap().len(), 3);

    // An older server that omits serverId from /health is not rejected.
    let (url, _) = serve(vec![
        ("/health", 200, "{}".into()),
        ("/api/version", 200, version_body(None)),
        ("/auth/session", 200, "{}".into()),
    ]);
    assert_eq!(probe(&url, None, Some("pinned")).status, ProbeStatus::Ok);

    // A failing /health falls through to the version fetch.
    let (url, _) = serve(vec![
        ("/api/version", 200, version_body(Some("x"))),
        ("/auth/session", 200, "{}".into()),
    ]);
    assert_eq!(probe(&url, None, Some("pinned")).status, ProbeStatus::Ok);
}

#[test]
fn probe_keeps_the_path_prefix_and_rejects_bad_urls() {
    let (url, seen) = serve(vec![
        ("/pi/api/version", 200, version_body(None)),
        ("/pi/auth/session", 200, "{}".into()),
    ]);
    assert_eq!(
        probe(&format!("{url}/pi/"), None, None).status,
        ProbeStatus::Ok
    );
    assert_eq!(seen.lock().unwrap()[0].target, "/pi/api/version");

    let error = probe_host(
        "not a url",
        None,
        &BTreeMap::new(),
        None,
        Duration::from_secs(1),
    )
    .unwrap_err();
    assert!(matches!(error, crate::ClientError::Invalid(_)));
}

#[test]
fn host_probe_uses_its_own_credentials_and_pin() {
    let (url, seen) = serve(vec![
        ("/health", 200, json!({"serverId": "pin"}).to_string()),
        ("/api/version", 200, version_body(Some("pin"))),
        ("/auth/session", 200, "{}".into()),
    ]);
    let mut config = HostsConfig::default();
    let id = config
        .add_host(&ManualHostInput {
            label: "T".into(),
            url: url.clone(),
            token: "abc".into(),
            headers: BTreeMap::new(),
        })
        .unwrap()
        .id;
    config.hosts[0].server_id = Some("pin".into());
    let result = config
        .find(&id)
        .unwrap()
        .probe(Duration::from_secs(3))
        .unwrap()
        .unwrap();
    assert_eq!(result.status, ProbeStatus::Ok);
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|s| s.header("authorization") == Some("Bearer abc"))
    );

    let relay = DesktopHost::from_json(&json!({"id": "r", "relay": relay_value()})).unwrap();
    assert_eq!(relay.probe(Duration::from_secs(1)).unwrap(), None);
    assert!(probe_boot_host(&relay).is_err());
}
