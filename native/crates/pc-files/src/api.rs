//! [`FilesApi`]: typed, blocking `/api/fs/*` calls on [`HttpClient`],
//! mirroring `packages/web/src/api/files.ts`, `lib/fsApi.ts` and the
//! `readFileEntry`/`readFileStat` helpers of `FilesView.tsx`.
//!
//! Every call takes the workspace `root`, sent as `?directory=` (the server
//! resolves paths against it and rejects paths outside it, answering 400
//! or 403). `GET /api/fs/find` is not wrapped here: use
//! [`pc_client::HttpClient::find_files`] (see [`crate::search`]).
//!
//! Retries and deadlines:
//! - Reads (home, list, stat, read, raw) keep `HttpClient`'s one transient
//!   retry and use [`READ_TIMEOUT`] (raw: [`RAW_TIMEOUT`]).
//! - Mutations (write, mkdir, rename, delete, reveal) never retry, since a
//!   lost reply does not mean nothing happened. After `Timeout` or
//!   `Network`, re-list the parent and re-stat the file instead of assuming
//!   either outcome. A write that failed this way leaves the draft dirty.
//!
//! Every method blocks; run it on `pc_client::Workers`.

use std::time::Duration;

use pc_client::http::{CallOptions, DEFAULT_TIMEOUT};
use pc_client::{BytesResponse, ClientError, HttpClient, Method};
use serde::Serialize;

use crate::model::*;
use crate::path::normalize_path;

/// Home, list, stat and read.
pub const READ_TIMEOUT: Duration = DEFAULT_TIMEOUT;
/// Mutations.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// `GET /api/fs/raw` (images, PDFs).
pub const RAW_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest text body [`FilesApi::fs_read`] downloads. React reads without a
/// limit; a file past this is a placeholder instead of an unbounded buffer.
pub const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;
/// Largest `raw` body the viewers accept (image/PDF bytes).
pub const MAX_RAW_BYTES: u64 = 64 * 1024 * 1024;
/// How often [`FilesApi::fs_read`] repeats when the file changes mid-read.
const READ_ATTEMPTS: usize = 3;

/// Why a text read produced no document.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    /// The file is larger than [`MAX_READ_BYTES`]; nothing was downloaded
    /// (or the body was cut off at the limit).
    TooLarge { size: Option<u64>, limit: u64 },
    /// The file kept changing while it was read, so no content/revision
    /// pair could be trusted. Retry later.
    Unstable,
    /// The request failed.
    Failed(ClientError),
}

impl ReadError {
    /// The server error kind, for `Failed`.
    pub fn kind(&self) -> FsErrorKind {
        match self {
            Self::Failed(e) => FsErrorKind::of(e),
            _ => FsErrorKind::Other,
        }
    }

    /// Text for the viewer's error state.
    pub fn message(&self) -> String {
        match self {
            Self::TooLarge { limit, .. } => format!(
                "File is too large to open (limit {} MB)",
                limit / (1024 * 1024)
            ),
            Self::Unstable => "File changed while it was being read".to_owned(),
            Self::Failed(ClientError::Server {
                message: Some(m), ..
            }) => m.clone(),
            Self::Failed(e) => e.to_string(),
        }
    }
}

impl From<ClientError> for ReadError {
    fn from(error: ClientError) -> Self {
        Self::Failed(error)
    }
}

/// Why a save did not write.
#[derive(Debug, Clone, PartialEq)]
pub enum WriteError {
    /// The typed `file-revision-conflict`. The draft is untouched.
    Conflict(RevisionConflict),
    /// Any other failure. For `Timeout`/`Network` the outcome is unknown.
    Failed(ClientError),
}

impl WriteError {
    /// Text for a toast (`error.message` in React).
    pub fn message(&self) -> String {
        match self {
            Self::Conflict(_) => "File has changed on disk".to_owned(),
            Self::Failed(ClientError::Server {
                message: Some(m), ..
            }) => m.clone(),
            Self::Failed(e) => e.to_string(),
        }
    }
}

/// `/api/fs/*` routes (see the module docs).
pub trait FilesApi {
    /// `GET /home`.
    fn fs_home(&self) -> Result<FsHome, ClientError>;

    /// `GET /list?path=[&respectGitignore=true]`. A failure (including 404
    /// `Directory not found`) is an error, never an empty listing.
    fn fs_list(
        &self,
        root: &str,
        path: &str,
        respect_gitignore: bool,
    ) -> Result<FsListing, ClientError>;

    /// `GET /stat?path=[&knownRevision=]`. With the revision the caller
    /// already holds, the server skips read+hash when size and mtime are
    /// unchanged (the steady-state poll). 404 when the file is missing.
    fn fs_stat(
        &self,
        root: &str,
        path: &str,
        known_revision: Option<&str>,
    ) -> Result<FsStat, ClientError>;

    /// `GET /stat?path=&optional=true`: a missing file answers
    /// `exists: false` instead of 404.
    fn fs_stat_optional(&self, root: &str, path: &str) -> Result<FsStat, ClientError>;

    /// `GET /read?path=`: the text and its revision. See the notes below.
    ///
    /// The server sends the revision in the `x-pichamber-file-revision`
    /// header, which `pc-client` does not expose. The revision is therefore
    /// taken from `stat` calls that bracket the download: the read counts
    /// only when both stats report the same revision (otherwise it is
    /// repeated, then `Unstable`), so a revision never belongs to different
    /// bytes than the content. Costs two cheap stats per open.
    fn fs_read(&self, root: &str, path: &str) -> Result<FileRead, ReadError>;

    /// `POST /write { path, content, expectedRevision?, overwrite? }`.
    /// A 409 becomes [`WriteError::Conflict`] with the current revision
    /// (one extra optional stat, since the 409 body is not exposed).
    fn fs_write(
        &self,
        root: &str,
        path: &str,
        content: &str,
        options: &WriteOptions,
    ) -> Result<FsWriteResponse, WriteError>;

    /// `POST /mkdir { path }` (recursive on the server).
    fn fs_mkdir(&self, root: &str, path: &str) -> Result<FsMutationResponse, ClientError>;

    /// `POST /delete { path }` (files and directories).
    fn fs_delete(&self, root: &str, path: &str) -> Result<FsMutationResponse, ClientError>;

    /// `POST /rename { oldPath, newPath }`.
    fn fs_rename(
        &self,
        root: &str,
        old_path: &str,
        new_path: &str,
    ) -> Result<FsMutationResponse, ClientError>;

    /// `POST /reveal { path }`: show in the host's file manager.
    fn fs_reveal(&self, root: &str, path: &str) -> Result<FsMutationResponse, ClientError>;

    /// `GET /raw?path=`: raw bytes for image and PDF viewers. `oversized`
    /// is set when the body passed `limit`.
    fn fs_raw(&self, root: &str, path: &str, limit: u64) -> Result<BytesResponse, ClientError>;
}

fn required<'a>(value: &'a str, message: &str) -> Result<&'a str, ClientError> {
    if value.trim().is_empty() {
        return Err(ClientError::Invalid(message.to_owned()));
    }
    Ok(value)
}

fn with_directory<'a>(root: &'a str, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut query = Vec::with_capacity(extra.len() + 1);
    query.extend_from_slice(extra);
    if !root.is_empty() {
        query.push(("directory", root));
    }
    query
}

fn post<B: Serialize + ?Sized, T: serde::de::DeserializeOwned>(
    client: &HttpClient,
    route: &str,
    root: &str,
    body: &B,
) -> Result<T, ClientError> {
    client.json(
        Method::Post,
        route,
        &with_directory(root, &[]),
        Some(body),
        CallOptions::timeout(WRITE_TIMEOUT).no_retry(),
    )
}

impl FilesApi for HttpClient {
    fn fs_home(&self) -> Result<FsHome, ClientError> {
        let home: FsHome = self.json(
            Method::Get,
            "/api/fs/home",
            &[],
            None::<&()>,
            CallOptions::timeout(READ_TIMEOUT),
        )?;
        Ok(home.trimmed())
    }

    fn fs_list(
        &self,
        root: &str,
        path: &str,
        respect_gitignore: bool,
    ) -> Result<FsListing, ClientError> {
        let target = normalize_path(path);
        let mut extra: Vec<(&str, &str)> = Vec::new();
        if !target.is_empty() {
            extra.push(("path", target.as_str()));
        }
        if respect_gitignore {
            extra.push(("respectGitignore", "true"));
        }
        let raw: RawFsList = self.json(
            Method::Get,
            "/api/fs/list",
            &with_directory(root, &extra),
            None::<&()>,
            CallOptions::timeout(READ_TIMEOUT),
        )?;
        Ok(FsListing::from_raw(&target, raw))
    }

    fn fs_stat(
        &self,
        root: &str,
        path: &str,
        known_revision: Option<&str>,
    ) -> Result<FsStat, ClientError> {
        let target = normalize_path(required(path, "Path is required")?);
        let mut extra = vec![("path", target.as_str())];
        if let Some(known) = known_revision.filter(|k| !k.is_empty()) {
            extra.push(("knownRevision", known));
        }
        self.json(
            Method::Get,
            "/api/fs/stat",
            &with_directory(root, &extra),
            None::<&()>,
            CallOptions::timeout(READ_TIMEOUT),
        )
    }

    fn fs_stat_optional(&self, root: &str, path: &str) -> Result<FsStat, ClientError> {
        let target = normalize_path(required(path, "Path is required")?);
        let extra = [("path", target.as_str()), ("optional", "true")];
        self.json(
            Method::Get,
            "/api/fs/stat",
            &with_directory(root, &extra),
            None::<&()>,
            CallOptions::timeout(READ_TIMEOUT),
        )
    }

    fn fs_read(&self, root: &str, path: &str) -> Result<FileRead, ReadError> {
        let target = normalize_path(required(path, "Path is required")?);
        for _ in 0..READ_ATTEMPTS {
            let before = self.fs_stat(root, &target, None)?;
            if before.size > MAX_READ_BYTES {
                return Err(ReadError::TooLarge {
                    size: Some(before.size),
                    limit: MAX_READ_BYTES,
                });
            }
            let Some(revision) = before.revision.clone().filter(|r| !r.is_empty()) else {
                return Err(ReadError::Failed(ClientError::Decode(
                    "stat answered without a revision".to_owned(),
                )));
            };
            let extra = [("path", target.as_str())];
            let response = self.get_bytes(
                "/api/fs/read",
                &with_directory(root, &extra),
                &[],
                MAX_READ_BYTES,
                CallOptions::timeout(READ_TIMEOUT),
            )?;
            if response.oversized {
                return Err(ReadError::TooLarge {
                    size: None,
                    limit: MAX_READ_BYTES,
                });
            }
            let after = self.fs_stat(root, &target, Some(&revision))?;
            if after.revision.as_deref() != Some(revision.as_str()) {
                continue;
            }
            let content = String::from_utf8(response.body)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            return Ok(FileRead {
                content,
                revision: Revision::Known(revision),
            });
        }
        Err(ReadError::Unstable)
    }

    fn fs_write(
        &self,
        root: &str,
        path: &str,
        content: &str,
        options: &WriteOptions,
    ) -> Result<FsWriteResponse, WriteError> {
        let target = normalize_path(path);
        if target.is_empty() {
            return Err(WriteError::Failed(ClientError::Invalid(
                "Path is required".to_owned(),
            )));
        }
        let body = options.body(&target, content);
        match post::<_, FsWriteResponse>(self, "/api/fs/write", root, &body) {
            Ok(mut response) => {
                if let Some(p) = response.path.take() {
                    response.path = Some(normalize_path(&p));
                }
                Ok(response)
            }
            Err(error) if FsErrorKind::of(&error) == FsErrorKind::RevisionConflict => {
                // The 409 body (`currentRevision`, `exists`) is not exposed;
                // ask the server for the same facts.
                let (exists, current_revision) = match self.fs_stat_optional(root, &target) {
                    Ok(stat) => (stat.exists, stat.revision.filter(|_| stat.exists)),
                    Err(_) => (true, None),
                };
                Err(WriteError::Conflict(RevisionConflict {
                    path: target,
                    current_revision,
                    exists,
                }))
            }
            Err(error) => Err(WriteError::Failed(error)),
        }
    }

    fn fs_mkdir(&self, root: &str, path: &str) -> Result<FsMutationResponse, ClientError> {
        let body = FsPathBody {
            path: normalize_path(required(path, "Path is required")?),
        };
        post(self, "/api/fs/mkdir", root, &body)
    }

    fn fs_delete(&self, root: &str, path: &str) -> Result<FsMutationResponse, ClientError> {
        let body = FsPathBody {
            path: normalize_path(required(path, "Path is required")?),
        };
        post(self, "/api/fs/delete", root, &body)
    }

    fn fs_rename(
        &self,
        root: &str,
        old_path: &str,
        new_path: &str,
    ) -> Result<FsMutationResponse, ClientError> {
        // React sends both paths as given (no normalization).
        let body = FsRenameBody {
            old_path: required(old_path, "oldPath is required")?.to_owned(),
            new_path: required(new_path, "newPath is required")?.to_owned(),
        };
        post(self, "/api/fs/rename", root, &body)
    }

    fn fs_reveal(&self, root: &str, path: &str) -> Result<FsMutationResponse, ClientError> {
        let body = FsPathBody {
            path: normalize_path(required(path, "Path is required")?),
        };
        post(self, "/api/fs/reveal", root, &body)
    }

    fn fs_raw(&self, root: &str, path: &str, limit: u64) -> Result<BytesResponse, ClientError> {
        let target = normalize_path(required(path, "Path is required")?);
        let extra = [("path", target.as_str())];
        self.get_bytes(
            "/api/fs/raw",
            &with_directory(root, &extra),
            &[],
            limit,
            CallOptions::timeout(RAW_TIMEOUT),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_checks_fail_before_sending() {
        // Port 1 is never listened on; every case must fail before connecting.
        let client = HttpClient::new("http://127.0.0.1:1", None);
        let invalid =
            |r: Result<FsMutationResponse, ClientError>| matches!(r, Err(ClientError::Invalid(_)));
        assert!(invalid(client.fs_mkdir("/repo", "  ")));
        assert!(invalid(client.fs_delete("/repo", "")));
        assert!(invalid(client.fs_reveal("/repo", "")));
        assert!(invalid(client.fs_rename("/repo", "", "/b")));
        assert!(invalid(client.fs_rename("/repo", "/a", " ")));
        assert!(matches!(
            client.fs_stat("/repo", "", None),
            Err(ClientError::Invalid(_))
        ));
        assert!(matches!(
            client.fs_read("/repo", " "),
            Err(ReadError::Failed(ClientError::Invalid(_)))
        ));
        assert!(matches!(
            client.fs_write("/repo", "", "x", &WriteOptions::default()),
            Err(WriteError::Failed(ClientError::Invalid(_)))
        ));
    }

    #[test]
    fn directory_query_is_omitted_for_an_empty_root() {
        assert_eq!(with_directory("", &[("path", "/a")]), vec![("path", "/a")]);
        assert_eq!(
            with_directory("/r", &[("path", "/a")]),
            vec![("path", "/a"), ("directory", "/r")]
        );
    }

    #[test]
    fn read_error_messages() {
        assert!(
            ReadError::TooLarge {
                size: Some(1),
                limit: MAX_READ_BYTES
            }
            .message()
            .contains("32 MB")
        );
        assert_eq!(
            ReadError::Failed(ClientError::from_response(
                404,
                r#"{"error":"File not found"}"#,
                None
            ))
            .message(),
            "File not found"
        );
    }
}
