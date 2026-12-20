//! Fetching a public http(s) resource that isn't on the PiChamber server: a Markdown image in
//! an assistant message, which the web UI loads as an `<img src>`. Redirects are followed
//! (the server agent follows none) and the body is capped.

use std::time::Duration;

use crate::http::build_agent_with;

/// Fetch `url`'s body, at most `limit` bytes. Only http and https.
pub fn fetch_public(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let lower = url.trim_start().to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(format!("not an http(s) URL: {url}"));
    }
    let agent = build_agent_with(Duration::from_secs(10), 5, Some(Duration::from_secs(30)));
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_schemes_are_refused() {
        assert!(fetch_public("file:///etc/passwd", 10).is_err());
        assert!(fetch_public("javascript:alert(1)", 10).is_err());
    }
}
