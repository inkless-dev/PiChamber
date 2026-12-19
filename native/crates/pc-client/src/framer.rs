//! Incremental `text/event-stream` framer (WHATWG SSE parsing rules).
//!
//! - Lines end in `\n`, `\r\n` or `\r`, including a `\r\n` split across
//!   two reads. A leading UTF-8 BOM is dropped.
//! - `data:` lines accumulate (joined with `\n`) until a blank line
//!   dispatches the frame. One space after the colon is removed.
//! - `event:` sets the frame type (`heartbeat` for the server's 15 s
//!   keep-alive), `id:` is kept, `retry:` is ignored (the reconnect
//!   machine owns timing), `:` lines are comments.
//! - A frame with no data lines and no event type dispatches nothing.
//! - Lines or frames over [`FRAME_LIMIT`] are an error (the stream is torn
//!   down and reopened), as is a line that is not UTF-8.
//! - The line buffer shrinks back to 8 KiB after a frame over 64 KiB.

/// Largest line or frame accepted (OpenCode's `FRAME_LIMIT`).
pub const FRAME_LIMIT: usize = 32 * 1024 * 1024;
const SHRINK_ABOVE: usize = 64 * 1024;
const SHRINK_TO: usize = 8 * 1024;

/// One dispatched SSE frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseFrame {
    /// `event:` value; `None` means the default `message`.
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

impl SseFrame {
    pub fn is_heartbeat(&self) -> bool {
        self.event.as_deref() == Some("heartbeat")
    }
}

/// Framing failure; the stream should be reopened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("SSE line or frame exceeds {FRAME_LIMIT} bytes")]
    TooLarge,
    #[error("SSE line is not UTF-8")]
    NotUtf8,
}

/// The framer state. Feed it byte chunks with [`SseFramer::push`].
#[derive(Debug, Default)]
pub struct SseFramer {
    line: Vec<u8>,
    /// The previous chunk ended in `\r`: skip one leading `\n`.
    after_cr: bool,
    started: bool,
    data: String,
    has_data: bool,
    event: Option<String>,
    id: Option<String>,
}

impl SseFramer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Consume `bytes`, calling `emit` for each complete frame.
    pub fn push(
        &mut self,
        mut bytes: &[u8],
        mut emit: impl FnMut(SseFrame),
    ) -> Result<(), FrameError> {
        if !self.started && !bytes.is_empty() {
            // The BOM may only be stripped once all three bytes are here.
            let have = self.line.len() + bytes.len();
            if have < 3 && b"\xEF\xBB\xBF".starts_with(&[&self.line[..], bytes].concat()) {
                self.line.extend_from_slice(bytes);
                return Ok(());
            }
            self.started = true;
            let mut head = std::mem::take(&mut self.line);
            head.extend_from_slice(bytes);
            let start = if head.starts_with(b"\xEF\xBB\xBF") {
                3
            } else {
                0
            };
            return self.push(&head[start..], emit);
        }
        if self.after_cr {
            self.after_cr = false;
            if let Some(rest) = bytes.strip_prefix(b"\n") {
                bytes = rest;
            }
        }
        while let Some(pos) = bytes.iter().position(|&b| b == b'\n' || b == b'\r') {
            let terminator = bytes[pos];
            if self.line.len() + pos > FRAME_LIMIT {
                return Err(FrameError::TooLarge);
            }
            self.line.extend_from_slice(&bytes[..pos]);
            bytes = &bytes[pos + 1..];
            if terminator == b'\r' {
                match bytes.first() {
                    Some(b'\n') => bytes = &bytes[1..],
                    None => self.after_cr = true,
                    Some(_) => {}
                }
            }
            self.take_line(&mut emit)?;
        }
        if self.line.len() + bytes.len() > FRAME_LIMIT {
            return Err(FrameError::TooLarge);
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    /// End of stream: an unterminated frame is discarded (per spec).
    pub fn finish(&mut self) {
        *self = Self {
            started: self.started,
            ..Self::default()
        };
    }

    fn take_line(&mut self, emit: &mut impl FnMut(SseFrame)) -> Result<(), FrameError> {
        let line = std::str::from_utf8(&self.line).map_err(|_| FrameError::NotUtf8)?;
        if line.is_empty() {
            self.dispatch(emit);
        } else if !line.starts_with(':') {
            let (field, value) = match line.split_once(':') {
                Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                None => (line, ""),
            };
            match field {
                "data" => {
                    if self.has_data {
                        self.data.push('\n');
                    }
                    if self.data.len() + value.len() > FRAME_LIMIT {
                        return Err(FrameError::TooLarge);
                    }
                    self.data.push_str(value);
                    self.has_data = true;
                }
                "event" => self.event = Some(value.to_owned()),
                "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
                _ => {}
            }
        }
        let big = self.line.capacity() > SHRINK_ABOVE;
        self.line.clear();
        if big {
            self.line.shrink_to(SHRINK_TO);
        }
        Ok(())
    }

    fn dispatch(&mut self, emit: &mut impl FnMut(SseFrame)) {
        let event = self.event.take().filter(|e| !e.is_empty());
        if !self.has_data && event.is_none() {
            return;
        }
        self.has_data = false;
        let data = std::mem::take(&mut self.data);
        if data.capacity() > SHRINK_ABOVE {
            self.data = String::with_capacity(SHRINK_TO);
        }
        emit(SseFrame {
            event,
            data,
            id: self.id.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(chunks: &[&[u8]]) -> Vec<SseFrame> {
        let mut framer = SseFramer::new();
        let mut out = Vec::new();
        for chunk in chunks {
            framer.push(chunk, |f| out.push(f)).unwrap();
        }
        out
    }

    fn data(text: &str) -> SseFrame {
        SseFrame {
            data: text.into(),
            ..SseFrame::default()
        }
    }

    #[test]
    fn basic_and_multiline() {
        assert_eq!(frames(&[b"data: {\"a\":1}\n\n"]), vec![data("{\"a\":1}")]);
        assert_eq!(
            frames(&[b"data: a\ndata:b\ndata:  c\n\n"]),
            vec![data("a\nb\n c")]
        );
        assert_eq!(frames(&[b"data\n\n"]), vec![data("")]);
    }

    #[test]
    fn line_endings_and_splits() {
        let expected = vec![data("x"), data("y"), data("z")];
        assert_eq!(
            frames(&[b"data: x\r\n\r\ndata: y\r\rdata: z\n\n"]),
            expected
        );
        // `\r` / `\n` split across reads, and a byte-at-a-time feed.
        assert_eq!(
            frames(&[
                b"data: x\r",
                b"\n\r",
                b"\ndata: y\r",
                b"\r",
                b"data: z\n",
                b"\n"
            ]),
            expected
        );
        let all = b"data: x\r\n\r\ndata: y\r\rdata: z\n\n";
        let bytes: Vec<&[u8]> = all.chunks(1).collect();
        assert_eq!(frames(&bytes), expected);
    }

    #[test]
    fn comments_heartbeat_bom_and_ids() {
        let out = frames(&[
            b"\xEF\xBB",
            b"\xBF: keep-alive\n\nevent: heartbeat\ndata: {}\n\nid: 7\ndata: q\n\n",
        ]);
        assert_eq!(out.len(), 2);
        assert!(out[0].is_heartbeat());
        assert_eq!(out[0].data, "{}");
        assert_eq!(out[1].id.as_deref(), Some("7"));
        assert_eq!(out[1].event, None);
        // Event type without data still dispatches; empty frames do not.
        let out = frames(&[b"event: heartbeat\n\n\n\nretry: 10\n\n"]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn multibyte_split_and_errors() {
        let text = "data: héllo ✓\n\n".as_bytes();
        let (a, b) = text.split_at(9);
        assert_eq!(frames(&[a, b]), vec![data("héllo ✓")]);
        let mut framer = SseFramer::new();
        assert_eq!(
            framer.push(b"data: \xff\n", |_| {}),
            Err(FrameError::NotUtf8)
        );
    }

    #[test]
    fn unterminated_frame_is_dropped_on_finish() {
        let mut framer = SseFramer::new();
        let mut out = Vec::new();
        framer.push(b"data: partial\n", |f| out.push(f)).unwrap();
        framer.finish();
        framer.push(b"data: next\n\n", |f| out.push(f)).unwrap();
        assert_eq!(out, vec![data("next")]);
    }
}
