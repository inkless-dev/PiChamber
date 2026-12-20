//! Composer routes: `@` file search and attachment upload, mirroring
//! `searchFiles` in `lib/fsApi.ts` and `uploadAttachment` / `deleteAttachment`
//! in `lib/pi/client.ts`.
//!
//! Failure handling differs from React on purpose: `searchFiles` answers `[]`
//! on any failure, which makes a failed search look like "no matches".
//! [`HttpClient::find_files`] returns the error; the caller decides whether to
//! show an empty list.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pc_protocol::composer::{
    AttachmentCreateResponse, FileSearchHit, FileSearchKind, FileSearchResponse, UploadedAttachment,
};

use crate::error::ClientError;
use crate::http::{CallOptions, HttpClient, Method, encode_component, map_ureq_error};

/// One `GET /api/fs/find` request. The server clamps `limit` to 1..=500.
#[derive(Debug, Clone, Copy)]
pub struct FileSearch<'a> {
    pub directory: &'a str,
    /// Already normalized (see `composer_data::normalize_file_query`).
    pub query: &'a str,
    pub limit: u32,
    pub kind: FileSearchKind,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
}

/// Uploads have no React deadline (`runtimeFetch` without a signal timeout);
/// bound them anyway so a stalled socket cannot pin a worker forever.
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Error bodies of an upload are read up to this size.
const UPLOAD_ERROR_LIMIT: u64 = 64 * 1024;

/// Reports bytes read and stops the body when `cancel` is set.
struct UploadReader<'a, R> {
    inner: R,
    sent: u64,
    total: u64,
    on_progress: &'a mut dyn FnMut(u64, u64),
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for UploadReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, UPLOAD_CANCELLED));
        }
        let n = self.inner.read(buf)?;
        self.sent += n as u64;
        (self.on_progress)(self.sent, self.total);
        Ok(n)
    }
}

const UPLOAD_CANCELLED: &str = "upload cancelled";

impl HttpClient {
    /// `GET /api/fs/find`: files or directories under `search.directory`.
    /// An empty directory answers `[]` without a request, like React.
    pub fn find_files(&self, search: &FileSearch<'_>) -> Result<Vec<FileSearchHit>, ClientError> {
        if search.directory.is_empty() {
            return Ok(Vec::new());
        }
        let limit = search.limit.to_string();
        let query = [
            ("directory", search.directory),
            ("query", search.query),
            ("limit", limit.as_str()),
            (
                "includeHidden",
                if search.include_hidden {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "respectGitignore",
                if search.respect_gitignore {
                    "true"
                } else {
                    "false"
                },
            ),
            ("type", search.kind.as_param()),
        ];
        let response: FileSearchResponse = self.json(
            Method::Get,
            "/api/fs/find",
            &query,
            None::<&()>,
            CallOptions::default(),
        )?;
        Ok(response.files)
    }

    /// `POST /api/pi/attachments` with the raw bytes (`runtimeUpload`):
    /// `Content-Type: application/octet-stream`, `X-PiChamber-Filename`
    /// (percent-encoded) and `X-PiChamber-Mime`. Answers 201.
    ///
    /// `reader` must yield exactly `len` bytes. `on_progress(sent, total)` runs
    /// on the calling thread as the body is read; set `cancel` to abort (the
    /// call then fails with [`ClientError::Invalid`] "upload cancelled").
    /// Never retried: a retry would need a fresh reader, so the caller retries.
    /// Blocks; run on a worker.
    pub fn upload_attachment<R: Read>(
        &self,
        reader: R,
        len: u64,
        filename: &str,
        mime: &str,
        on_progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<UploadedAttachment, ClientError> {
        let url = self.url("/api/pi/attachments", &[]);
        let mut body = UploadReader {
            inner: reader,
            sent: 0,
            total: len,
            on_progress,
            cancel,
        };
        (body.on_progress)(0, len);
        let mut request = self
            .agent()
            .post(&url)
            .config()
            .timeout_global(Some(UPLOAD_TIMEOUT))
            .build()
            .header("Accept", "application/json")
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", len.to_string())
            .header("X-PiChamber-Filename", encode_component(filename))
            .header("X-PiChamber-Mime", mime);
        for (name, value) in self.extra_headers() {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(token) = self.token() {
            request = request.header("Authorization", format!("Bearer {}", token.expose()));
        }
        let result = request.send(ureq::SendBody::from_reader(&mut body));
        if cancel.load(Ordering::Relaxed) {
            return Err(ClientError::Invalid(UPLOAD_CANCELLED.to_owned()));
        }
        let mut response = result.map_err(map_ureq_error)?;
        let status = response.status().as_u16();
        let retry_after = crate::http::retry_after_header(response.headers());
        if !(200..300).contains(&status) {
            let mut bytes = Vec::new();
            let _ = response
                .body_mut()
                .as_reader()
                .take(UPLOAD_ERROR_LIMIT)
                .read_to_end(&mut bytes);
            let text = String::from_utf8_lossy(&bytes);
            return Err(ClientError::from_response(status, &text, retry_after));
        }
        (body.on_progress)(len, len);
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| ClientError::Network(e.to_string()))?;
        let parsed: AttachmentCreateResponse =
            serde_json::from_str(&text).map_err(|e| ClientError::Decode(e.to_string()))?;
        Ok(parsed.attachment)
    }

    /// `DELETE /api/pi/attachments/:id` (204). A 404 counts as success: the
    /// upload is gone either way. Callers ignore failures like React does.
    pub fn delete_attachment(&self, id: &str) -> Result<(), ClientError> {
        match self.empty(
            Method::Delete,
            &format!("/api/pi/attachments/{}", encode_component(id)),
            &[],
            None::<&()>,
            CallOptions::default(),
        ) {
            Err(ClientError::Server { status: 404, .. }) => Ok(()),
            other => other,
        }
    }
}

#[cfg(test)]
#[path = "api_composer_tests.rs"]
mod tests;
