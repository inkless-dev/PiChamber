//! Markdown images (`![alt](url)` in assistant text), which the web UI shows as `<img>`:
//! http(s) URLs are fetched off the UI thread and `data:` URIs decoded, once per URL per run.
//! The renderer asks [`MdImages::get`] each frame; a fetch that lands wakes the UI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui_kit::{Global, Image, ImageFormat};

use crate::icons::Wake;

/// Largest image fetched.
const LIMIT: u64 = 20 * 1024 * 1024;

#[derive(Clone)]
pub enum Lookup {
    Loading,
    Ready(Arc<Image>),
    /// Unreachable, too big or not an image: the browser shows the alt text.
    Failed,
}

pub struct MdImages {
    entries: Arc<Mutex<HashMap<String, Lookup>>>,
    wake: Wake,
}

impl Global for MdImages {}

impl MdImages {
    pub fn new(wake: Wake) -> Self {
        Self {
            entries: Arc::default(),
            wake,
        }
    }

    /// The image at `url`, starting its load the first time.
    pub fn get(&self, url: &str) -> Lookup {
        let mut entries = self.entries.lock().expect("md images");
        if let Some(found) = entries.get(url) {
            return found.clone();
        }
        if let Some(bytes) = url.strip_prefix("data:") {
            let found = decode_data_uri(bytes)
                .and_then(image)
                .map_or(Lookup::Failed, Lookup::Ready);
            entries.insert(url.to_string(), found.clone());
            return found;
        }
        entries.insert(url.to_string(), Lookup::Loading);
        let (all, wake, url) = (
            Arc::clone(&self.entries),
            self.wake.clone(),
            url.to_string(),
        );
        std::thread::spawn(move || {
            let found = match pc_client::public_fetch::fetch_public(&url, LIMIT) {
                Ok(bytes) => image(bytes).map_or(Lookup::Failed, Lookup::Ready),
                Err(e) => {
                    log::debug!("markdown image {url}: {e}");
                    Lookup::Failed
                }
            };
            all.lock().expect("md images").insert(url, found);
            wake();
        });
        Lookup::Loading
    }
}

/// The bytes as a GPUI image, if they are one it can draw.
fn image(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = sniff(&bytes)?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn sniff(b: &[u8]) -> Option<ImageFormat> {
    Some(if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        ImageFormat::Jpeg
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        ImageFormat::Gif
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else if b.starts_with(b"BM") {
        ImageFormat::Bmp
    } else {
        let head = String::from_utf8_lossy(&b[..b.len().min(512)]).to_ascii_lowercase();
        if head.contains("<svg") {
            ImageFormat::Svg
        } else {
            return None;
        }
    })
}

/// `data:[<mime>][;base64],<data>` → bytes.
fn decode_data_uri(rest: &str) -> Option<Vec<u8>> {
    let (meta, data) = rest.split_once(',')?;
    if meta.ends_with(";base64") {
        base64(data)
    } else {
        Some(percent_decode(data))
    }
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_uris_decode() {
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_data_uri("text/plain,a%20b").unwrap(), b"a b");
        assert_eq!(
            decode_data_uri("image/png;base64,iVBORw0KGgo=").unwrap(),
            b"\x89PNG\r\n\x1a\n"
        );
        assert!(base64("??").is_none());
    }

    #[test]
    fn formats_are_sniffed() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some(ImageFormat::Png));
        assert_eq!(
            sniff(b"<?xml version='1.0'?><svg></svg>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(sniff(b"<html>"), None);
    }
}
