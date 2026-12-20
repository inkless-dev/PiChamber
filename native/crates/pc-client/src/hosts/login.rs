//! Password sign-in to a protected server, for a client that sends a bearer token
//! (Electron's `loginRemoteAndIssueClientToken`): `POST /auth/session` with
//! `issueClientToken: true` answers with a `clientToken`, valid 12 hours, or 7 days with
//! `trustDevice`.

use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use serde_json::{Value, json};

use super::sanitize_request_headers;
use super::url::endpoint_url;
use crate::http::{CONNECT_TIMEOUT, build_agent_with, map_ureq_error};
use crate::secret::Secret;

const BODY_LIMIT: u64 = 64 * 1024;
const CLIENT_LABEL: &str = "PiChamber Desktop";

/// How a sign-in went.
#[derive(Debug)]
pub enum LoginOutcome {
    /// Signed in; send this as the bearer from now on.
    Token(Secret),
    /// 401: the password is wrong.
    WrongPassword,
    /// 429: too many attempts; wait this many seconds.
    RateLimited(u64),
    /// Any other answer (`400` no password set, `403` tunnel scope, 5xx, no token).
    Unexpected(u16),
    /// No answer.
    Network(String),
}

/// The request body. `dedupe` keeps one server-side record per client across sign-ins.
pub fn login_body(password: &str, trust_device: bool, dedupe: &str) -> String {
    let mut body = json!({
        "password": password,
        "trustDevice": trust_device,
        "issueClientToken": true,
        "clientLabel": CLIENT_LABEL,
        "clientKind": "desktop",
        "deviceName": CLIENT_LABEL,
        "dedupeKey": dedupe,
    });
    if let Some(platform) = super::pairing::platform_name() {
        body["devicePlatform"] = platform.into();
    }
    body.to_string()
}

/// Read a sign-in answer.
pub fn read_login_answer(
    status: u16,
    body: Option<&Value>,
    retry_after: Option<u64>,
) -> LoginOutcome {
    match status {
        200..=299 => body
            .and_then(|b| b.get("clientToken")?.as_str())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map_or(LoginOutcome::Unexpected(status), |t| {
                LoginOutcome::Token(Secret::new(t.to_owned()))
            }),
        401 => LoginOutcome::WrongPassword,
        429 => LoginOutcome::RateLimited(
            body.and_then(|b| b.get("retryAfter")?.as_u64())
                .or(retry_after)
                .unwrap_or(60),
        ),
        other => LoginOutcome::Unexpected(other),
    }
}

/// Sign in to `base` with `password`. Blocking; run on a worker thread.
pub fn password_login(
    base: &str,
    headers: &BTreeMap<String, String>,
    password: &str,
    trust_device: bool,
    dedupe: &str,
    timeout: Duration,
) -> LoginOutcome {
    let Some(target) = endpoint_url(base, "/auth/session") else {
        return LoginOutcome::Network("Invalid URL".into());
    };
    // No redirects: the password must not follow a 3xx to another origin.
    let agent = build_agent_with(CONNECT_TIMEOUT.min(timeout), 0, None);
    let mut builder = agent
        .post(&target)
        .config()
        .timeout_global(Some(timeout))
        .build();
    for (name, value) in sanitize_request_headers(headers) {
        if name.eq_ignore_ascii_case("accept") || name.eq_ignore_ascii_case("content-type") {
            continue;
        }
        builder = builder.header(name.as_str(), value.as_str());
    }
    let response = builder
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .send(login_body(password, trust_device, dedupe).as_str());
    let mut response = match response {
        Ok(r) => r,
        Err(e) => return LoginOutcome::Network(map_ureq_error(e).to_string()),
    };
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let mut bytes = Vec::new();
    let _ = response
        .body_mut()
        .as_reader()
        .take(BODY_LIMIT)
        .read_to_end(&mut bytes);
    let body: Option<Value> = serde_json::from_slice(&bytes).ok();
    read_login_answer(status, body.as_ref(), retry_after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_a_client_token() {
        let body: Value = serde_json::from_str(&login_body("pw", true, "desktop:x")).unwrap();
        assert_eq!(body["password"], "pw");
        assert_eq!(body["trustDevice"], true);
        assert_eq!(body["issueClientToken"], true);
        assert_eq!(body["clientKind"], "desktop");
        assert_eq!(body["dedupeKey"], "desktop:x");
    }

    #[test]
    fn reads_answers() {
        let ok = json!({"authenticated": true, "clientToken": " oc_client_a "});
        assert!(
            matches!(read_login_answer(200, Some(&ok), None), LoginOutcome::Token(t) if t.expose() == "oc_client_a")
        );
        let cookie_only = json!({"authenticated": true});
        assert!(matches!(
            read_login_answer(200, Some(&cookie_only), None),
            LoginOutcome::Unexpected(200)
        ));
        assert!(matches!(
            read_login_answer(401, None, None),
            LoginOutcome::WrongPassword
        ));
        let limited = json!({"retryAfter": 840});
        assert!(matches!(
            read_login_answer(429, Some(&limited), Some(5)),
            LoginOutcome::RateLimited(840)
        ));
        assert!(matches!(
            read_login_answer(429, None, Some(5)),
            LoginOutcome::RateLimited(5)
        ));
        assert!(matches!(
            read_login_answer(403, None, None),
            LoginOutcome::Unexpected(403)
        ));
    }
}
