//! Shared, cheaply cloned line text.

use std::fmt;
use std::ops::{Deref, Range};
use std::sync::Arc;

/// A slice of a shared buffer (the patch source or a file's contents). Cloning bumps one
/// reference count; rows hold these so a row clone never copies line text.
#[derive(Clone)]
pub struct Text {
    src: Arc<str>,
    start: u32,
    end: u32,
}

impl Text {
    /// `range` must lie on char boundaries of `src` and fit in `u32`.
    pub fn new(src: &Arc<str>, range: Range<usize>) -> Self {
        debug_assert!(src.is_char_boundary(range.start) && src.is_char_boundary(range.end));
        Self {
            src: Arc::clone(src),
            start: range.start as u32,
            end: range.end as u32,
        }
    }

    /// A standalone text (allocates its own buffer).
    pub fn from_string(s: impl Into<Arc<str>>) -> Self {
        let src: Arc<str> = s.into();
        let end = src.len() as u32;
        Self { src, start: 0, end }
    }

    pub fn as_str(&self) -> &str {
        &self.src[self.start as usize..self.end as usize]
    }
}

impl Default for Text {
    fn default() -> Self {
        Self::from_string("")
    }
}

impl Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Text {}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// Split file contents into lines without terminators. A trailing newline does not add an
/// empty line; `""` has no lines (Pierre's `splitFileContents` plus its empty-file rule).
pub(crate) fn split_contents(src: &Arc<str>) -> (Vec<Text>, bool) {
    let mut out = Vec::new();
    let mut crlf = false;
    let bytes = src.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        let nl = memchr(b'\n', &bytes[start..]).map(|i| start + i);
        let (line_end, next) = match nl {
            Some(i) => (i, i + 1),
            None => (bytes.len(), bytes.len()),
        };
        let mut end = line_end;
        if nl.is_some() && end > start && bytes[end - 1] == b'\r' {
            end -= 1;
            crlf = true;
        }
        out.push(Text::new(src, start..end));
        start = next;
    }
    (out, crlf)
}

#[inline]
pub(crate) fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}
