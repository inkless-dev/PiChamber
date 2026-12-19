//! A deliberately small, strict parser for `scheme://host/path?query` custom
//! URLs. It replaces the WHATWG `URL` class the Electron app leans on, and
//! rejects the inputs that class silently repairs (embedded whitespace and
//! control characters, userinfo, ports, bad percent escapes).

/// Longest URL accepted from the outside world (argv, OS open-url events).
/// A v2 pairing link is the biggest legitimate payload and stays well under.
pub(crate) const MAX_URL_LEN: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedUrl {
    /// Empty for authority-less forms such as `pichamber:/session/x`.
    pub host: String,
    /// Raw (still percent-encoded) path, without the leading slash run.
    pub path: String,
    pub query: Vec<(String, String)>,
}

impl ParsedUrl {
    /// First value of `key`, like `URLSearchParams.get`.
    pub fn param(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Non-empty path segments, percent-decoded. `None` on a bad escape.
    pub fn segments(&self) -> Option<Vec<String>> {
        self.path
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| percent_decode(s, false))
            .collect()
    }
}

/// Parse `raw` for `scheme` (lowercase, without the colon). The scheme match
/// is case-insensitive, as in URL parsing. `None` when it is not a
/// well-formed URL of that scheme.
pub(crate) fn parse(raw: &str, scheme: &str) -> Option<ParsedUrl> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL_LEN {
        return None;
    }
    // WHATWG URL strips tab/CR/LF anywhere and tolerates other junk; a
    // legitimate link never contains any of it, so refuse instead.
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (found, rest) = raw.split_once(':')?;
    if !found.eq_ignore_ascii_case(scheme) {
        return None;
    }
    let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
    let (before_query, query) = match rest.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (rest, None),
    };
    let (host, path) = if let Some(after) = before_query.strip_prefix("//") {
        match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, ""),
        }
    } else {
        ("", before_query)
    };
    // Userinfo and ports have no meaning here; `pichamber://session@evil`
    // must not parse as a `session` link.
    if host.contains('@') || host.contains(':') || host.contains('%') {
        return None;
    }
    let query = match query {
        Some(q) => parse_query(q)?,
        None => Vec::new(),
    };
    Some(ParsedUrl {
        host: host.to_owned(),
        path: path.to_owned(),
        query,
    })
}

fn parse_query(query: &str) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.push((percent_decode(k, true)?, percent_decode(v, true)?));
    }
    Some(out)
}

/// Decode `%XX` escapes as strict UTF-8 (`decodeURIComponent` throws on bad
/// input; so does this, by returning `None`). `plus_is_space` follows
/// `URLSearchParams`.
pub(crate) fn percent_decode(input: &str, plus_is_space: bool) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hi = hex(*bytes.get(i + 1)?)?;
                let lo = hex(*bytes.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 3;
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `encodeURIComponent`: everything but `A-Za-z0-9 - _ . ! ~ * ' ( )`.
pub(crate) fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `URLSearchParams` serialisation of one value (space becomes `+`).
pub(crate) fn encode_query_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || b"*-._".contains(&b) {
            out.push(char::from(b));
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode base64url (also accepts the standard alphabet and padding, like
/// Node's `Buffer.from(x, 'base64url')`, but rejects any other character
/// instead of skipping it).
pub(crate) fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for c in input.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    // A single dangling sextet cannot encode a byte.
    if input.trim_end_matches('=').len() % 4 == 1 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_host_path_and_query() {
        let u = parse(
            "pichamber://session/abc%20d?dir=%2Frepo&x=a+b#frag",
            "pichamber",
        )
        .unwrap();
        assert_eq!(u.host, "session");
        assert_eq!(u.segments().unwrap(), ["abc d"]);
        assert_eq!(u.param("dir"), Some("/repo"));
        assert_eq!(u.param("x"), Some("a b"));
    }

    #[test]
    fn authority_less_form_has_no_host() {
        let u = parse("pichamber:/session/x", "pichamber").unwrap();
        assert_eq!(u.host, "");
        assert_eq!(u.segments().unwrap(), ["session", "x"]);
    }

    #[test]
    fn refuses_junk() {
        for bad in [
            "",
            "https://session/x",
            "pichamber://us@er/x",
            "pichamber://host:80/x",
            "pichamber://se ssion/x",
            "pichamber://session/a\tb",
            "pichamber://session/\u{0}",
            "pichamber://session/?a=%ff",
        ] {
            assert!(parse(bad, "pichamber").is_none(), "{bad:?} parsed");
        }
    }

    #[test]
    fn base64url_roundtrip_and_rejects() {
        assert_eq!(base64url_decode("aGk").unwrap(), b"hi");
        assert_eq!(base64url_decode("aGk=").unwrap(), b"hi");
        assert_eq!(base64url_decode("_-8").unwrap(), [0xff, 0xef]);
        assert!(base64url_decode("a").is_none());
        assert!(base64url_decode("a*b").is_none());
    }

    #[test]
    fn encoders_match_javascript() {
        assert_eq!(encode_component("a b/c?é"), "a%20b%2Fc%3F%C3%A9");
        assert_eq!(encode_query_value("a b/c"), "a+b%2Fc");
    }
}
