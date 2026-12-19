use super::*;

const NOW: f64 = 1_700_000_000_000.0;

fn b64(json: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in json.as_bytes().chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

fn connect_url(payload: &str) -> String {
    format!("pichamber://connect?v=2&p={}", b64(payload))
}

const GOOD: &str = r#"{"v":2,"pairingId":" p1 ","secret":"s3cret","label":"Home","fingerprint":"ab:cd","expiresAt":"2099-01-01T00:00:00Z","candidates":[{"type":"tunnel","url":"https://b.example.com/#x","priority":5},{"type":"lan","url":"http://192.168.1.2:3000","priority":1},{"type":"bogus","url":"http://x"},{"type":"relay","url":"ftp://nope"},{"type":"lan","url":"https://u:p@evil"},{"type":"lan","url":"http://noprio.example"}]}"#;

#[test]
fn session_and_host_links() {
    assert_eq!(
        parse("pichamber://session/abc-123", NOW),
        Ok(DeepLink::Session {
            session_id: "abc-123".into()
        })
    );
    assert_eq!(
        parse("  pichamber://host/local  ", NOW),
        Ok(DeepLink::Host {
            host_id: "local".into()
        })
    );
    assert_eq!(
        parse("PICHAMBER://session/Abc%20d", NOW),
        Ok(DeepLink::Session {
            session_id: "Abc d".into()
        })
    );
}

#[test]
fn focus_link_carries_optional_reason() {
    assert_eq!(
        parse("pichamber://focus", NOW),
        Ok(DeepLink::Focus { reason: None })
    );
    assert_eq!(
        parse("pichamber://focus/mcp-oauth", NOW),
        Ok(DeepLink::Focus {
            reason: Some("mcp-oauth".into())
        })
    );
}

#[test]
fn connect_link_decodes_validates_and_orders_candidates() {
    let Ok(DeepLink::Connect(c)) = parse(&connect_url(GOOD), NOW) else {
        panic!("expected a connect link");
    };
    assert_eq!(c.pairing_id, "p1");
    assert_eq!(c.label, "Home");
    assert_eq!(c.fingerprint, "ab:cd");
    let urls: Vec<_> = c.candidates.iter().map(|c| c.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "http://192.168.1.2:3000",
            "https://b.example.com/",
            "http://noprio.example"
        ]
    );
    assert_eq!(c.candidates[0].kind, CandidateKind::Lan);
    assert_eq!(c.candidates[2].priority, 100.0);
}

#[test]
fn connect_defaults_and_debug_redaction() {
    let url = connect_url(
        r#"{"v":2,"pairingId":"p","secret":"topsecret","candidates":[{"type":"lan","url":"http://h"}]}"#,
    );
    let Ok(DeepLink::Connect(c)) = parse(&url, NOW) else {
        panic!("expected a connect link");
    };
    assert_eq!(c.label, "PiChamber");
    assert_eq!(c.expires_at, None);
    let debug = format!("{c:?}");
    assert!(!debug.contains("topsecret"));
    assert!(debug.contains("redacted"));
}

#[test]
fn connect_rejects_bad_payloads() {
    let cases: &[(&str, DeepLinkError)] = &[
        ("pichamber://connect", DeepLinkError::BadPairing),
        ("pichamber://connect?v=1&p=e30", DeepLinkError::BadPairing),
        ("pichamber://connect?v=2", DeepLinkError::BadPairing),
        ("pichamber://connect?v=2&p=%%%", DeepLinkError::Malformed),
        ("pichamber://connect?v=2&p=a*b", DeepLinkError::BadPairing),
    ];
    for (url, want) in cases {
        assert_eq!(parse(url, NOW), Err(*want), "{url}");
    }
    for payload in [
        "[]",
        "null",
        "not json",
        r#"{"v":3,"pairingId":"p","secret":"s","candidates":[{"type":"lan","url":"http://h"}]}"#,
        r#"{"v":2,"pairingId":"","secret":"s","candidates":[{"type":"lan","url":"http://h"}]}"#,
        r#"{"v":2,"pairingId":"p","secret":"  ","candidates":[{"type":"lan","url":"http://h"}]}"#,
        r#"{"v":2,"pairingId":"p","secret":"s","candidates":[]}"#,
        r#"{"v":2,"pairingId":"p","secret":"s"}"#,
        r#"{"v":2,"pairingId":"p","secret":"s","candidates":[{"type":"lan","url":"javascript:alert(1)"}]}"#,
        r#"{"v":2,"pairingId":"p","secret":"s","candidates":[{"type":"lan","url":"file:///etc/passwd"}]}"#,
    ] {
        assert_eq!(
            parse(&connect_url(payload), NOW),
            Err(DeepLinkError::BadPairing),
            "{payload}"
        );
    }
}

#[test]
fn connect_rejects_expired_or_unparseable_expiry() {
    let expired = connect_url(
        r#"{"v":2,"pairingId":"p","secret":"s","expiresAt":"2001-01-01T00:00:00Z","candidates":[{"type":"lan","url":"http://h"}]}"#,
    );
    assert_eq!(parse(&expired, NOW), Err(DeepLinkError::Expired));
    let garbage = connect_url(
        r#"{"v":2,"pairingId":"p","secret":"s","expiresAt":"soon","candidates":[{"type":"lan","url":"http://h"}]}"#,
    );
    assert_eq!(parse(&garbage, NOW), Err(DeepLinkError::Expired));
}

#[test]
fn rejects_unknown_malformed_and_malicious_links() {
    let cases: &[(&str, DeepLinkError)] = &[
        ("", DeepLinkError::Malformed),
        ("   ", DeepLinkError::Malformed),
        ("https://session/abc", DeepLinkError::Malformed),
        ("javascript:alert(1)", DeepLinkError::Malformed),
        ("pichamber:", DeepLinkError::Malformed),
        ("pichamber://", DeepLinkError::Malformed),
        ("pichamber:///session/x", DeepLinkError::Malformed),
        ("pichamber://session@evil.com/x", DeepLinkError::Malformed),
        ("pichamber://session:80/x", DeepLinkError::Malformed),
        ("pichamber://session/a b", DeepLinkError::Malformed),
        ("pichamber://session/a\tb", DeepLinkError::Malformed),
        ("pichamber://session/a\nb", DeepLinkError::Malformed),
        ("pichamber://session/\u{0}", DeepLinkError::Malformed),
        ("pichamber://se%73sion/x", DeepLinkError::Malformed),
        ("pichamber://session/%zz", DeepLinkError::BadValue),
        ("pichamber://session/%ff", DeepLinkError::BadValue),
        ("pichamber://session/%00", DeepLinkError::BadValue),
        ("pichamber://session/a%2Fb", DeepLinkError::BadValue),
        ("pichamber://session/a%5Cb", DeepLinkError::BadValue),
        ("pichamber://session/a/b", DeepLinkError::BadValue),
        ("pichamber://session", DeepLinkError::BadValue),
        ("pichamber://session/", DeepLinkError::BadValue),
        ("pichamber://host", DeepLinkError::BadValue),
        ("pichamber://Session/x", DeepLinkError::UnknownRoute),
        ("pichamber://shell/rm", DeepLinkError::UnknownRoute),
        ("pichamber://settings", DeepLinkError::UnknownRoute),
    ];
    for (url, want) in cases {
        assert_eq!(parse(url, NOW), Err(*want), "{url:?}");
    }
}

#[test]
fn rejects_overlong_and_huge_ids() {
    let long = format!("pichamber://session/{}", "a".repeat(MAX_ID_LEN + 1));
    assert_eq!(parse(&long, NOW), Err(DeepLinkError::BadValue));
    let huge = format!("pichamber://session/{}", "a".repeat(20_000));
    assert_eq!(parse(&huge, NOW), Err(DeepLinkError::Malformed));
    let ok = format!("pichamber://session/{}", "a".repeat(MAX_ID_LEN));
    assert!(parse(&ok, NOW).is_ok());
}

#[test]
fn parse_opt_collapses_errors() {
    assert!(parse_opt("pichamber://session/x", NOW).is_some());
    assert!(parse_opt("pichamber://nope", NOW).is_none());
}

#[test]
fn session_link_maps_to_intent() {
    let link = parse("pichamber://session/abc", NOW).unwrap();
    assert_eq!(
        link.as_intent(),
        Some(Intent::Session {
            session_id: "abc".into(),
            directory: None
        })
    );
    assert_eq!(DeepLink::Focus { reason: None }.as_intent(), None);
}

// ---- shared UI vocabulary -------------------------------------------------

#[test]
fn intent_session_forms() {
    assert_eq!(
        parse_intent("pichamber://session/s1?dir=%2Frepo"),
        Ok(Intent::Session {
            session_id: "s1".into(),
            directory: Some("/repo".into())
        })
    );
    assert_eq!(
        parse_intent("pichamber://session?id=s2"),
        Ok(Intent::Session {
            session_id: "s2".into(),
            directory: None
        })
    );
    assert_eq!(
        parse_intent("pichamber:/session/s3"),
        Ok(Intent::Session {
            session_id: "s3".into(),
            directory: None
        })
    );
    assert_eq!(
        parse_intent("pichamber://session"),
        Err(DeepLinkError::BadValue)
    );
}

#[test]
fn intent_other_routes() {
    assert_eq!(
        parse_intent("pichamber://new?dir=/r&project=p&agent=a&model=m"),
        Ok(Intent::NewSession {
            directory: Some("/r".into()),
            project_id: Some("p".into()),
            agent: Some("a".into()),
            model: Some("m".into())
        })
    );
    assert_eq!(
        parse_intent("pichamber://NEW-SESSION"),
        Ok(Intent::NewSession {
            directory: None,
            project_id: None,
            agent: None,
            model: None
        })
    );
    assert_eq!(
        parse_intent("pichamber://sessions?filter=attention"),
        Ok(Intent::Sessions {
            filter: Some(SessionsFilter::Attention)
        })
    );
    assert_eq!(
        parse_intent("pichamber://sessions?filter=bogus"),
        Ok(Intent::Sessions { filter: None })
    );
    assert_eq!(parse_intent("pichamber://status"), Ok(Intent::Status));
    assert_eq!(
        parse_intent("pichamber://settings/appearance"),
        Ok(Intent::Settings {
            section: Some("appearance".into())
        })
    );
    assert_eq!(
        parse_intent("pichamber://settings?section=git"),
        Ok(Intent::Settings {
            section: Some("git".into())
        })
    );
    assert_eq!(
        parse_intent("pichamber://settings"),
        Ok(Intent::Settings { section: None })
    );
}

#[test]
fn intent_changes_and_views() {
    assert_eq!(
        parse_intent("pichamber://changes/src/main.rs?staged=true"),
        Ok(Intent::Changes {
            path: Some("src/main.rs".into()),
            staged: true
        })
    );
    assert_eq!(
        parse_intent("pichamber://changes?path=a.txt"),
        Ok(Intent::Changes {
            path: Some("a.txt".into()),
            staged: false
        })
    );
    assert_eq!(
        parse_intent("pichamber://view/changes"),
        Ok(Intent::Changes {
            path: None,
            staged: false
        })
    );
    assert_eq!(
        parse_intent("pichamber://view/MCP"),
        Ok(Intent::View {
            target: ViewTarget::Mcp
        })
    );
    assert_eq!(
        parse_intent("pichamber://view/nope"),
        Err(DeepLinkError::UnknownRoute)
    );
    assert_eq!(
        parse_intent("pichamber://view"),
        Err(DeepLinkError::UnknownRoute)
    );
}

#[test]
fn intent_rejects_malicious_input() {
    for bad in [
        "pichamber://changes/../../etc/passwd",
        "pichamber://changes/a/%2e%2e/b",
        "pichamber://changes?path=/etc/passwd",
        "pichamber://changes?path=..%2Fx",
        "pichamber://changes?path=a%5Cb",
        "pichamber://session/s?dir=%00",
        "pichamber://new?dir=a%0Ab",
        "pichamber://session/a%2Fb",
        "pichamber://settings/a%2Fb",
    ] {
        assert!(parse_intent(bad).is_err(), "{bad}");
    }
    assert_eq!(
        parse_intent("pichamber://rm-rf"),
        Err(DeepLinkError::UnknownRoute)
    );
    assert_eq!(parse_intent("http://x"), Err(DeepLinkError::Malformed));
}

#[test]
fn build_matches_react_shapes_and_round_trips() {
    let intents = [
        Intent::Session {
            session_id: "a b/c".into(),
            directory: Some("/my repo".into()),
        },
        Intent::NewSession {
            directory: Some("/r".into()),
            project_id: None,
            agent: Some("x".into()),
            model: None,
        },
        Intent::Sessions {
            filter: Some(SessionsFilter::Recent),
        },
        Intent::Sessions { filter: None },
        Intent::Status,
        Intent::Settings {
            section: Some("a b".into()),
        },
        Intent::Settings { section: None },
        Intent::Changes {
            path: Some("dir/f ile?.rs".into()),
            staged: true,
        },
        Intent::Changes {
            path: None,
            staged: false,
        },
        Intent::View {
            target: ViewTarget::Files,
        },
    ];
    // `a b/c` is not a valid id (it contains `/`), so skip the round trip
    // for it but still check the encoding.
    assert_eq!(
        build_intent(&intents[0]),
        "pichamber://session/a%20b%2Fc?dir=%2Fmy+repo"
    );
    assert_eq!(
        build_intent(&intents[1]),
        "pichamber://new?dir=%2Fr&agent=x"
    );
    assert_eq!(
        build_intent(&intents[2]),
        "pichamber://sessions?filter=recent"
    );
    assert_eq!(build_intent(&intents[3]), "pichamber://sessions");
    assert_eq!(build_intent(&intents[4]), "pichamber://status");
    assert_eq!(build_intent(&intents[5]), "pichamber://settings/a%20b");
    assert_eq!(build_intent(&intents[6]), "pichamber://settings");
    assert_eq!(build_intent(&intents[9]), "pichamber://view/files");
    for intent in &intents[1..] {
        assert_eq!(parse_intent(&build_intent(intent)).as_ref(), Ok(intent));
    }
}
