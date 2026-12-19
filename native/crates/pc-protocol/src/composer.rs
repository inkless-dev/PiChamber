//! Composer routes: `@` file search (`GET /api/fs/find`) and attachment
//! upload (`POST /api/pi/attachments`).
//!
//! Mirrors `ProjectFileSearchHit` in `lib/fsApi.ts` and
//! `PiAttachmentCreateInput` / `PiAttachmentCreateResponse` in
//! `lib/pi/protocol.ts`. The raw-bytes upload carries its metadata in
//! headers; only the answer is JSON.

use serde::{Deserialize, Serialize};

use crate::model::EpochMs;

/// `ProjectFileSearchHit`: one `@` mention candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchHit {
    pub name: String,
    /// Absolute path.
    pub path: String,
    /// Path relative to the searched directory (what the mention inserts).
    pub relative_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
}

/// `GET /api/fs/find` answer. A missing `files` reads as empty, like
/// `Array.isArray(data.files) ? ... : []`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResponse {
    #[serde(default)]
    pub files: Vec<FileSearchHit>,
}

/// Which entries a file search returns (`type` query parameter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileSearchKind {
    #[default]
    File,
    Directory,
}

impl FileSearchKind {
    pub fn as_param(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Directory => "directory",
        }
    }
}

/// `PiAttachment & { expiresAt }`: what the server answers for an upload.
/// `path` is never sent to browsers, so it is absent in practice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadedAttachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    /// Epoch ms after which the unused upload is gone.
    pub expires_at: EpochMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `POST /api/pi/attachments` answer (`PiAttachmentCreateResponse`, 201).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateResponse {
    pub attachment: UploadedAttachment,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_response_round_trip() {
        let json = r#"{"files":[{"name":"main.rs","path":"/p/src/main.rs","relativePath":"src/main.rs","extension":"rs"},{"name":"src","path":"/p/src","relativePath":"src"}]}"#;
        let parsed: FileSearchResponse = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.files.len(), 2);
        assert_eq!(parsed.files[0].relative_path, "src/main.rs");
        assert_eq!(parsed.files[0].extension.as_deref(), Some("rs"));
        assert_eq!(parsed.files[1].extension, None);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
    }

    #[test]
    fn search_response_without_files_is_empty() {
        let parsed: FileSearchResponse = serde_json::from_str("{}").unwrap();
        assert!(parsed.files.is_empty());
    }

    #[test]
    fn attachment_response_round_trip() {
        let json = r#"{"attachment":{"id":"att_1","name":"shot.png","mime":"image/png","size":2048,"expiresAt":1767225600000}}"#;
        let parsed: AttachmentCreateResponse = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.attachment.id, "att_1");
        assert_eq!(parsed.attachment.size, 2048);
        assert_eq!(parsed.attachment.expires_at, 1_767_225_600_000.0);
        assert_eq!(parsed.attachment.path, None);
        let again: AttachmentCreateResponse =
            serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
        assert_eq!(again, parsed);
    }

    #[test]
    fn kind_params() {
        assert_eq!(FileSearchKind::File.as_param(), "file");
        assert_eq!(FileSearchKind::Directory.as_param(), "directory");
    }
}
