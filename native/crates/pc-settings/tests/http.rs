//! `SettingsApi` and `SettingsModel` against a scripted local HTTP server:
//! paths, bodies, retry policy, error envelopes, and a model write round trip.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use pc_client::{ClientError, HttpClient};
use pc_protocol::{ModelRef, ThinkingLevel};
use pc_settings::defaults::{DefaultsUpdate, PiSettingsUpdate};
use pc_settings::providers::{AddModelDetails, LoginFlow, LoginInput, LoginPhase, SetModelsInput};
use pc_settings::sandbox::{ProjectSandboxUpdate, SandboxDefaultsUpdate};
use pc_settings::{
    Appearance, LoadKind, LoadResult, SaveState, SettingsApi, SettingsModel, WriteResult,
};
use serde_json::{Value, json};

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

fn body_of(entry: &str) -> Value {
    let start = entry.find('{').unwrap_or(entry.len());
    serde_json::from_str(&entry[start..]).unwrap_or(Value::Null)
}

fn model(p: &str, m: &str) -> ModelRef {
    ModelRef {
        provider_id: p.into(),
        model_id: m.into(),
    }
}

#[test]
fn pi_settings_and_defaults_round_trip() {
    let snapshot = r#"{"pi":{"global":{"defaultThinking":"high"},"project":{"trusted":true}},
        "pichamber":{"version":1,"defaultModel":{"providerId":"a","modelId":"m"}}}"#;
    let server = serve(vec![
        ("GET /api/pi/settings ", queue(&[(200, snapshot)])),
        (
            "PUT /api/pi/settings/defaults",
            queue(&[(
                200,
                r#"{"pichamber":{"version":1,"defaultThinkingByModel":{"a/m":"low"},"defaultRetryLimit":5}}"#,
            )]),
        ),
        (
            "PUT /api/pi/settings/pi",
            queue(&[(
                200,
                r#"{"pi":{"global":{},"project":{"trusted":false}},"deferred":true}"#,
            )]),
        ),
    ]);
    let client = HttpClient::new(&server.base, None);
    let loaded = client.pi_settings().unwrap();
    assert_eq!(loaded.pichamber.default_model, Some(model("a", "m")));

    let update = DefaultsUpdate {
        default_thinking_by_model: Some(Some(
            [("a/m".to_owned(), Some(ThinkingLevel::Low))].into(),
        )),
        default_retry_limit: Some(Some(5)),
        default_model: Some(None),
        ..Default::default()
    };
    let saved = client.set_defaults(&update).unwrap();
    assert_eq!(saved.pichamber.retry_limit(), 5);
    let pi = client
        .set_pi_settings(&PiSettingsUpdate {
            scope: "project".into(),
            default_model: None,
            default_thinking: Some(None),
            trust: Some(Some(false)),
            directory: Some("/repo".into()),
        })
        .unwrap();
    assert!(pi.deferred);

    let seen = server.seen.lock().unwrap();
    assert_eq!(
        body_of(&seen[1]),
        json!({"defaultModel": null, "defaultThinkingByModel": {"a/m": "low"}, "defaultRetryLimit": 5})
    );
    assert_eq!(
        body_of(&seen[2]),
        json!({"scope": "project", "defaultThinking": null, "trust": false, "directory": "/repo"})
    );
}

#[test]
fn an_invalid_defaults_update_is_refused_before_sending() {
    let server = serve(vec![]);
    let client = HttpClient::new(&server.base, None);
    let bad = DefaultsUpdate {
        extension_ui: Some(Some("tui".into())),
        ..Default::default()
    };
    assert!(matches!(
        client.set_defaults(&bad),
        Err(ClientError::Invalid(_))
    ));
    assert!(server.seen.lock().unwrap().is_empty());
}

#[test]
fn provider_routes_use_the_documented_paths_and_bodies() {
    let login = r#"{"login":{"id":"l 1","providerId":"openai-codex","state":"pending",
        "authUrl":{"url":"https://auth.example/x"},"prompt":{"type":"manual_code","placeholder":"http://localhost:1455/cb"}}}"#;
    let config = r#"{"config":{"providerId":"my p","label":"P","baseUrl":"http://x","api":"openai-completions","models":[]},"deferred":false}"#;
    let server = serve(vec![
        (
            "POST /api/pi/providers/refresh",
            queue(&[(
                200,
                r#"{"providers":[{"id":"a","label":"A","authenticated":true,"models":[]}]}"#,
            )]),
        ),
        (
            "GET /api/pi/providers/my%20p/config",
            queue(&[(200, config)]),
        ),
        (
            "PUT /api/pi/providers/my%20p/models",
            queue(&[(200, config)]),
        ),
        (
            "POST /api/pi/providers/my%20p/models",
            queue(&[(201, config)]),
        ),
        (
            "POST /api/pi/providers/openai-codex/login/l%201/respond",
            queue(&[(200, &login.replace("pending", "complete"))]),
        ),
        (
            "POST /api/pi/providers/openai-codex/login",
            queue(&[(202, login)]),
        ),
        (
            "GET /api/pi/providers/openai-codex/login/l%201",
            queue(&[(200, login)]),
        ),
        (
            "POST /api/pi/providers/openai-codex/logout",
            queue(&[(
                200,
                r#"{"providerId":"openai-codex","authenticated":false}"#,
            )]),
        ),
        (
            "GET /api/pi/providers/openai-codex/status",
            queue(&[(200, r#"{"providerId":"openai-codex","authenticated":true}"#)]),
        ),
    ]);
    let client = HttpClient::new(&server.base, None);

    let refreshed = client.refresh_providers(Some("/repo")).unwrap();
    assert!(refreshed.providers[0].authenticated);
    assert!(client.provider_config("my p").unwrap().config.is_some());
    let set = SetModelsInput {
        provider_id: "my p".into(),
        label: "P".into(),
        base_url: "http://x".into(),
        api: "openai-completions".into(),
        models: vec![],
        api_key_reference: Some("{env:KEY}".into()),
        headers: Some([("X-A".to_owned(), "secret-header".to_owned())].into()),
    };
    assert!(
        !format!("{set:?}").contains("secret-header"),
        "header values stay out of Debug"
    );
    client.set_provider_models(&set).unwrap();
    client
        .add_provider_model(
            "my p",
            &AddModelDetails {
                id: "m1".into(),
                reasoning: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

    let started = client
        .provider_login(&LoginInput::oauth("openai-codex"))
        .unwrap();
    assert_eq!(started.login.state, LoginPhase::Pending);
    let polled = client.provider_login_status("openai-codex", "l 1").unwrap();
    assert_eq!(polled.login.id, "l 1");
    let done = client
        .provider_login_respond("openai-codex", "l 1", "http://localhost:1455/cb?code=abc")
        .unwrap();
    assert_eq!(done.login.state, LoginPhase::Complete);
    assert!(
        client
            .provider_status("openai-codex")
            .unwrap()
            .authenticated
    );
    assert!(
        !client
            .provider_logout("openai-codex")
            .unwrap()
            .authenticated
    );

    let seen = server.seen.lock().unwrap();
    assert_eq!(body_of(&seen[0]), json!({"directory": "/repo"}));
    assert_eq!(body_of(&seen[2])["apiKeyReference"], json!("{env:KEY}"));
    assert_eq!(body_of(&seen[3]), json!({"id": "m1", "reasoning": true}));
    assert_eq!(body_of(&seen[4]), json!({"type": "oauth"}));
    assert_eq!(
        body_of(&seen[6]),
        json!({"value": "http://localhost:1455/cb?code=abc"})
    );
}

#[test]
fn an_api_key_is_sent_once_in_the_body_and_never_retried() {
    let server = serve(vec![(
        "POST /api/pi/providers/p/login",
        queue(&[
            (503, r#"{"error":{"code":"DAEMON_UNAVAILABLE"}}"#),
            (200, "{}"),
        ]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let error = client
        .provider_login(&LoginInput::api_key("p", " sk-test "))
        .unwrap_err();
    assert!(error.is_transient(), "{error:?}");
    let seen = server.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "a credential submission is never replayed");
    assert_eq!(
        body_of(&seen[0]),
        json!({"type": "api_key", "apiKey": "sk-test"})
    );
}

#[test]
fn the_login_flow_drives_the_routes_end_to_end() {
    let pending = r#"{"login":{"id":"l1","providerId":"p","state":"pending"}}"#;
    let complete = r#"{"login":{"id":"l1","providerId":"p","state":"complete"}}"#;
    let server = serve(vec![
        ("POST /api/pi/providers/p/login", queue(&[(202, pending)])),
        (
            "GET /api/pi/providers/p/login/l1",
            queue(&[(200, pending), (200, complete)]),
        ),
    ]);
    let client = HttpClient::new(&server.base, None);
    let mut flow = LoginFlow::default();
    let input = LoginInput::oauth("p");
    assert!(flow.begin_start(&input));
    let first = client.provider_login(&input).map_err(|_| ());
    flow.finish_start("p", first);
    let mut refreshed = false;
    for _ in 0..3 {
        let Some((provider, login)) = flow
            .poll_target()
            .map(|(p, l)| (p.to_owned(), l.to_owned()))
        else {
            break;
        };
        let result = client
            .provider_login_status(&provider, &login)
            .map_err(|_| ());
        refreshed |= flow.finish_poll((&provider, &login), result)
            == pc_settings::LoginEffect::RefreshProviders;
    }
    assert!(refreshed);
    assert_eq!(flow.login().unwrap().state, LoginPhase::Complete);
}

#[test]
fn sandbox_routes_unwrap_their_envelopes() {
    let state = r#"{"projectId":"p1","mode":"nono","availability":{"state":"available"},"choice":"nono","allowHosts":["a.com"],"allowLocalPorts":[80],"extraFolders":[]}"#;
    let profile = r#"{"profile":{"launcher":"nono","custom":true,"path":"/c","builtInPath":"/b","customPath":"/c","content":"{}"}}"#;
    let server = serve(vec![
        (
            "POST /api/pi/sandbox/recheck",
            queue(&[(
                200,
                r#"{"launchers":[{"id":"nono","available":false,"reason":"NOT_INSTALLED"}]}"#,
            )]),
        ),
        (
            "GET /api/pi/sandbox/projects",
            queue(&[(200, &format!(r#"{{"projects":[{state}]}}"#))]),
        ),
        (
            "GET /api/pi/sandbox/defaults",
            queue(&[(
                200,
                r#"{"defaults":{"mode":"off","allowHosts":[],"acceptedLimits":["PROXY_PORT"]}}"#,
            )]),
        ),
        (
            "PUT /api/pi/sandbox/defaults",
            queue(&[(
                200,
                &format!(
                    r#"{{"defaults":{{"mode":"nono","allowHosts":["a.com"]}},"projects":[{state}]}}"#
                ),
            )]),
        ),
        (
            "PUT /api/pi/sandbox/projects/p%2F1",
            queue(&[(200, &format!(r#"{{"project":{state}}}"#))]),
        ),
        (
            "PUT /api/pi/sandbox/profile",
            queue(&[(
                400,
                r#"{"error":{"code":"INVALID_SANDBOX_PROFILE","messages":["bad rule"]}}"#,
            )]),
        ),
        (
            "DELETE /api/pi/sandbox/profile",
            queue(&[(200, r#"{"profile":null}"#)]),
        ),
        ("GET /api/pi/sandbox/profile", queue(&[(200, profile)])),
    ]);
    let client = HttpClient::new(&server.base, None);
    let status = client.sandbox_recheck().unwrap();
    assert_eq!(status.launchers[0].reason.as_deref(), Some("NOT_INSTALLED"));
    assert_eq!(
        client.sandbox_projects().unwrap().projects[0].allow_local_ports,
        vec![80]
    );
    assert_eq!(
        client.sandbox_defaults().unwrap().accepted_limits,
        Some(vec!["PROXY_PORT".to_owned()])
    );
    let saved = client
        .set_sandbox_defaults(&SandboxDefaultsUpdate {
            mode: Some("nono".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(saved.defaults.mode, "nono");
    assert_eq!(saved.projects.len(), 1);
    let project = client
        .set_project_sandbox(
            "p/1",
            &ProjectSandboxUpdate {
                allow_hosts: Some(vec!["a.com".into()]),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(project.project_id, "p1");
    assert!(client.sandbox_profile().unwrap().unwrap().custom);
    match client.save_sandbox_profile("junk").unwrap_err() {
        ClientError::Server {
            status: 400,
            messages: Some(messages),
            ..
        } => assert_eq!(messages, vec!["bad rule"]),
        other => panic!("{other:?}"),
    }
    assert_eq!(client.reset_sandbox_profile().unwrap(), None);

    let seen = server.seen.lock().unwrap();
    assert_eq!(
        body_of(&seen[3]),
        json!({"mode": "nono"}),
        "only the changed field"
    );
    assert_eq!(body_of(&seen[4]), json!({"allowHosts": ["a.com"]}));
    assert_eq!(body_of(&seen[6]), json!({"content": "junk"}));
}

#[test]
fn project_sandbox_refusals_carry_their_reason() {
    let server = serve(vec![(
        "PUT /api/pi/sandbox/projects/p1",
        queue(&[(
            400,
            r#"{"error":{"code":"INVALID_SANDBOX_SETTING","reason":"HOSTS"}}"#,
        )]),
    )]);
    let client = HttpClient::new(&server.base, None);
    let error = client
        .set_project_sandbox("p1", &ProjectSandboxUpdate::default())
        .unwrap_err();
    assert!(
        matches!(&error, ClientError::Server { status: 400, reason: Some(r), .. } if r == "HOSTS")
    );
}

#[test]
fn a_model_edit_reaches_the_server_and_adopts_its_document() {
    let server = serve(vec![
        (
            "GET /api/pi/ui-settings",
            queue(&[(200, r#"{"fontSize":100,"newerServerKey":{"x":1}}"#)]),
        ),
        (
            "PUT /api/pi/ui-settings",
            queue(&[(
                200,
                r#"{"fontSize":120,"newerServerKey":{"x":1},"added":true}"#,
            )]),
        ),
    ]);
    let client = HttpClient::new(&server.base, None);
    let mut model = SettingsModel::new("local");
    let ticket = model.begin_load(LoadKind::Initial, 0).unwrap();
    let read = model.finish_load(ticket, client.ui_settings(), 0);
    assert!(matches!(read, LoadResult::Applied(_)));

    model.edit(Appearance::font_size_patch(120.0), 10).unwrap();
    let request = model.poll(210).unwrap();
    let result = client.put_ui_settings(&request.patch.to_ui_settings());
    assert!(matches!(
        model.finish_write(&request, result, 220),
        WriteResult::Saved(_)
    ));
    assert_eq!(model.save_state(), SaveState::Idle);
    assert_eq!(model.doc().get("added"), Some(&json!(true)));

    let seen = server.seen.lock().unwrap();
    assert_eq!(
        body_of(&seen[1]),
        json!({"fontSize": 120}),
        "a write names only what changed"
    );
}

#[test]
fn a_rejected_write_rolls_back_and_a_dead_server_does_not() {
    let server = serve(vec![
        (
            "GET /api/pi/ui-settings",
            queue(&[(200, r#"{"fontSize":100}"#)]),
        ),
        (
            "PUT /api/pi/ui-settings",
            queue(&[(400, r#"{"error":"Invalid UI settings"}"#)]),
        ),
    ]);
    let client = HttpClient::new(&server.base, None);
    let mut model = SettingsModel::new("local");
    let ticket = model.begin_load(LoadKind::Initial, 0).unwrap();
    model.finish_load(ticket, client.ui_settings(), 0);
    model.edit(Appearance::font_size_patch(150.0), 10).unwrap();
    let request = model.poll(210).unwrap();
    let result = client.put_ui_settings(&request.patch.to_ui_settings());
    assert!(matches!(
        model.finish_write(&request, result, 220),
        WriteResult::RolledBack(_)
    ));
    assert_eq!(model.appearance().font_size, 100.0);

    // The same edit against a port nothing listens on: the outcome is unknown.
    let dead = HttpClient::new("http://127.0.0.1:1", None);
    model.edit(Appearance::font_size_patch(150.0), 300).unwrap();
    let request = model.poll(500).unwrap();
    let result = dead.put_ui_settings(&request.patch.to_ui_settings());
    assert_eq!(
        model.finish_write(&request, result, 510),
        WriteResult::Unknown
    );
    assert_eq!(model.appearance().font_size, 150.0);
    assert!(model.needs_reload());
}
