//! Wire models for the `/api/fs/*` routes the Files panel and editor use,
//! matching `packages/web/server/lib/fs/routes.js`.
//!
//! JSON is camelCase. Responses are decoded the way
//! `packages/web/src/api/files.ts` reads them: absent optional fields have
//! React's defaults, but a body that is not the expected shape is a decode
//! error (never an empty success).

use serde::{Deserialize, Serialize};

/// The opaque file revision of the save protocol
/// (`FileContentRevision`): `v1:<size>:<mtimeMs>[:<sha256>]`, compared as
/// an exact string and never parsed by clients.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Revision {
    /// The server did not report one (legacy server, or not loaded). Never
    /// authorizes a guarded save.
    #[default]
    Unknown,
    /// The file did not exist when read (`null` on the wire): create-only.
    Missing,
    /// The revision string, kept exactly as received.
    Known(String),
}

impl Revision {
    /// `Known` for a non-empty string, else `Unknown`.
    pub fn from_header(value: Option<&str>) -> Self {
        match value {
            Some(v) if !v.is_empty() => Self::Known(v.to_owned()),
            _ => Self::Unknown,
        }
    }

    /// `isRevisionUsableForSave`: a string or `null`, not unknown.
    pub fn is_usable_for_save(&self) -> bool {
        !matches!(self, Self::Unknown)
    }

    /// The revision string, when known.
    pub fn as_known(&self) -> Option<&str> {
        match self {
            Self::Known(v) => Some(v),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ home

/// `GET /api/fs/home`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsHome {
    #[serde(default)]
    pub home: Option<String>,
    #[serde(default)]
    pub pichamber_data_dir: Option<String>,
}

impl FsHome {
    /// React trims both and treats blank as absent.
    pub fn trimmed(self) -> Self {
        let clean = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        Self {
            home: clean(self.home),
            pichamber_data_dir: clean(self.pichamber_data_dir),
        }
    }
}

// ------------------------------------------------------------------ list

/// One row of `GET /api/fs/list` (`entries[]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    pub name: String,
    /// In the requested path space (a listing through a symlink keeps the
    /// symlink's spelling).
    pub path: String,
    /// True for directories and for symlinks that point at one.
    #[serde(default)]
    pub is_directory: bool,
    #[serde(default)]
    pub is_file: bool,
    #[serde(default)]
    pub is_symbolic_link: bool,
}

/// Raw `GET /api/fs/list` body. Entries are lenient so one malformed row
/// is skipped like `toDirectoryListResult` does.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct RawFsList {
    #[serde(default)]
    pub directory: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    /// Absent or not an array is an invalid response.
    pub entries: Vec<serde_json::Value>,
}

/// A decoded directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsListing {
    /// The listed directory in the server's path space, normalized.
    pub directory: String,
    pub entries: Vec<FsEntry>,
}

impl FsListing {
    pub(crate) fn from_raw(requested: &str, raw: RawFsList) -> Self {
        let directory = crate::path::normalize_path(
            raw.directory
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(raw.path.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or(requested),
        );
        let entries = raw
            .entries
            .into_iter()
            .filter_map(|v| serde_json::from_value::<FsEntry>(v).ok())
            .map(|mut e| {
                e.path = crate::path::normalize_path(&e.path);
                e
            })
            .collect();
        Self { directory, entries }
    }
}

// ------------------------------------------------------------------ stat

/// `GET /api/fs/stat`. A missing file with `optional=true` answers
/// `{ path, exists: false }`; without it, 404.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsStat {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub is_file: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<f64>,
    /// Absent when the file is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// `exists !== false`.
    #[serde(default = "default_true")]
    pub exists: bool,
}

fn default_true() -> bool {
    true
}

impl FsStat {
    /// The revision as React tracks it: a string, `null` for a missing
    /// file, `undefined` when an existing file reported none.
    pub fn revision_state(&self) -> Revision {
        match (&self.revision, self.exists) {
            (Some(r), _) if !r.is_empty() => Revision::Known(r.clone()),
            (_, false) => Revision::Missing,
            _ => Revision::Unknown,
        }
    }

    /// The `FileStatSnapshot` the reconciler compares.
    pub fn snapshot(&self, fallback_path: &str) -> StatSnapshot {
        StatSnapshot {
            path: self.path.as_deref().map_or_else(
                || crate::path::normalize_path(fallback_path),
                crate::path::normalize_path,
            ),
            size: self.size,
            mtime_ms: self.mtime_ms,
            revision: self.revision.clone(),
        }
    }
}

/// `FileStatSnapshot`: what external-change polling compares.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatSnapshot {
    pub path: String,
    pub size: u64,
    pub mtime_ms: Option<f64>,
    pub revision: Option<String>,
}

// ------------------------------------------------------------------ read

/// A successful `GET /api/fs/read`: the text and its revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRead {
    pub content: String,
    /// Retained exactly; never use `Unknown` for a guarded save.
    pub revision: Revision,
}

// ----------------------------------------------------------------- write

/// `POST /api/fs/write` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsWriteBody {
    pub path: String,
    pub content: String,
    /// Present (possibly `null`) for a guarded save; absent is legacy.
    #[serde(
        default,
        with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_revision: Option<Option<String>>,
    /// The explicit force path, only ever sent as `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
}

mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<Option<String>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<String>>, D::Error> {
        Option::<String>::deserialize(deserializer).map(Some)
    }
}

/// `POST /api/fs/write` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsWriteResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub path: Option<String>,
    /// The revision of what is now on disk.
    #[serde(default)]
    pub revision: Option<String>,
    /// Identical content: nothing was rewritten.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub noop: bool,
}

/// `buildGuardedWriteOptions`: how a save is guarded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WriteOptions {
    /// `None`: legacy unconditional write. `Some(None)`: create-only.
    pub expected_revision: Option<Option<String>>,
    pub overwrite: bool,
}

/// What a stale authority sends so the server answers a conflict instead of
/// degrading to a legacy write (`'__stale__'` in `FilesView.tsx`).
pub const STALE_REVISION_SENTINEL: &str = "__stale__";

impl WriteOptions {
    /// `buildGuardedWriteOptions(expectedRevision, overwrite)`.
    pub fn guarded(expected: &Revision, overwrite: bool) -> Self {
        let expected_revision = match expected {
            Revision::Known(v) => Some(Some(v.clone())),
            Revision::Missing => Some(None),
            Revision::Unknown => None,
        };
        Self {
            expected_revision,
            overwrite,
        }
    }

    /// Create-only (`{ expectedRevision: null }`), as the New File flow does.
    pub fn create_only() -> Self {
        Self::guarded(&Revision::Missing, false)
    }

    pub(crate) fn body(&self, path: &str, content: &str) -> FsWriteBody {
        FsWriteBody {
            path: path.to_owned(),
            content: content.to_owned(),
            expected_revision: self.expected_revision.clone(),
            overwrite: self.overwrite.then_some(true),
        }
    }
}

/// The typed `409 file-revision-conflict` of a guarded save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionConflict {
    pub path: String,
    /// `None` when the file no longer exists.
    pub current_revision: Option<String>,
    pub exists: bool,
}

// ------------------------------------------------------- simple mutations

/// `POST /api/fs/mkdir`, `/delete`, `/rename`, `/reveal` answers. Every
/// field is optional; React reads `Boolean(success)` and falls back to the
/// requested path.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsMutationResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub path: Option<String>,
}

/// `POST /api/fs/rename` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsRenameBody {
    pub old_path: String,
    pub new_path: String,
}

/// Body of mkdir, delete and reveal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsPathBody {
    pub path: String,
}

// ---------------------------------------------------------- error reasons

/// `FilesystemErrorReason`, from a failed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsErrorKind {
    /// 403 (`os-permission`, or outside the workspace).
    Permission,
    /// 404.
    NotFound,
    /// 400 `Specified path is not a directory`.
    NotDirectory,
    /// 400 `Specified path is not a file` (React's `EISDIR` check).
    NotFile,
    /// 409 on write.
    RevisionConflict,
    /// Anything else (including network and timeouts).
    Other,
}

impl FsErrorKind {
    /// Classify a failure. The server's `reason` field is not available
    /// through `ClientError` for text errors, so status and the server's
    /// message decide (`isDirectoryReadError` / `isFileMissingError`).
    pub fn of(error: &pc_client::ClientError) -> Self {
        let pc_client::ClientError::Server {
            status, message, ..
        } = error
        else {
            return Self::Other;
        };
        let text = message.as_deref().unwrap_or("").to_lowercase();
        match *status {
            403 => Self::Permission,
            404 => Self::NotFound,
            409 => Self::RevisionConflict,
            400 if text.contains("not a directory") => Self::NotDirectory,
            400 if text.contains("not a file") || text.contains("is a directory") => Self::NotFile,
            _ if text.contains("file not found") || text.contains("enoent") => Self::NotFound,
            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_client::ClientError;
    use serde_json::json;

    fn server(status: u16, message: &str) -> ClientError {
        ClientError::from_response(status, &json!({ "error": message }).to_string(), None)
    }

    #[test]
    fn list_response_shape() {
        let raw: RawFsList = serde_json::from_value(json!({
            "path": "/repo",
            "entries": [
                { "name": "src", "path": "/repo/src", "isDirectory": true, "isFile": false, "isSymbolicLink": false },
                { "name": "a.ts", "path": "/repo/a.ts", "isDirectory": false, "isFile": true, "isSymbolicLink": false },
                { "name": "link", "path": "/repo/link", "isDirectory": true, "isFile": false, "isSymbolicLink": true },
                { "path": "/repo/nameless" },
                7
            ]
        }))
        .unwrap();
        let listing = FsListing::from_raw("/requested", raw);
        assert_eq!(listing.directory, "/repo");
        assert_eq!(listing.entries.len(), 3);
        assert!(listing.entries[0].is_directory);
        assert!(listing.entries[2].is_symbolic_link && listing.entries[2].is_directory);
    }

    #[test]
    fn list_without_entries_is_invalid_not_empty() {
        assert!(serde_json::from_value::<RawFsList>(json!({ "path": "/repo" })).is_err());
        assert!(
            serde_json::from_value::<RawFsList>(json!({ "path": "/repo", "entries": "x" }))
                .is_err()
        );
        let empty: RawFsList = serde_json::from_value(json!({ "entries": [] })).unwrap();
        assert_eq!(FsListing::from_raw("/d/", empty).directory, "/d");
    }

    #[test]
    fn stat_shapes() {
        let present: FsStat = serde_json::from_value(json!({
            "path": "/repo/a.txt", "isFile": true, "size": 5, "mtimeMs": 1700000000123.5,
            "revision": "v1:5:1700000000123.5:abc", "exists": true
        }))
        .unwrap();
        assert_eq!(
            present.revision_state(),
            Revision::Known("v1:5:1700000000123.5:abc".into())
        );
        assert_eq!(present.snapshot("x").size, 5);

        let missing: FsStat =
            serde_json::from_value(json!({ "path": "/repo/gone", "exists": false })).unwrap();
        assert!(!missing.exists);
        assert_eq!(missing.revision_state(), Revision::Missing);

        let legacy: FsStat =
            serde_json::from_value(json!({ "path": "/a", "isFile": true, "size": 1 })).unwrap();
        assert!(legacy.exists);
        assert_eq!(legacy.revision_state(), Revision::Unknown);
    }

    #[test]
    fn write_body_guards() {
        let legacy = WriteOptions::guarded(&Revision::Unknown, false).body("/a", "x");
        assert_eq!(
            serde_json::to_value(&legacy).unwrap(),
            json!({ "path": "/a", "content": "x" })
        );
        let guarded =
            WriteOptions::guarded(&Revision::Known("v1:1:2:ab".into()), false).body("/a", "x");
        assert_eq!(
            serde_json::to_value(&guarded).unwrap(),
            json!({ "path": "/a", "content": "x", "expectedRevision": "v1:1:2:ab" })
        );
        let create = WriteOptions::create_only().body("/a", "");
        assert_eq!(
            serde_json::to_value(&create).unwrap(),
            json!({ "path": "/a", "content": "", "expectedRevision": null })
        );
        let forced = WriteOptions::guarded(&Revision::Known("v1:1:2".into()), true).body("/a", "x");
        assert_eq!(
            serde_json::to_value(&forced).unwrap(),
            json!({ "path": "/a", "content": "x", "expectedRevision": "v1:1:2", "overwrite": true })
        );
        let force_unknown = WriteOptions::guarded(&Revision::Unknown, true).body("/a", "x");
        assert_eq!(
            serde_json::to_value(&force_unknown).unwrap(),
            json!({ "path": "/a", "content": "x", "overwrite": true })
        );
        let back: FsWriteBody = serde_json::from_value(json!({
            "path": "/a", "content": "", "expectedRevision": null
        }))
        .unwrap();
        assert_eq!(back.expected_revision, Some(None));
    }

    #[test]
    fn write_response_round_trip() {
        let value =
            json!({ "success": true, "path": "/repo/a", "revision": "v1:1:2:ab", "noop": true });
        let parsed: FsWriteResponse = serde_json::from_value(value.clone()).unwrap();
        assert!(parsed.noop);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
        let plain: FsWriteResponse =
            serde_json::from_value(json!({ "success": true, "path": "/a", "revision": "v1:1:2" }))
                .unwrap();
        assert!(!plain.noop);
    }

    #[test]
    fn mutation_and_home_shapes() {
        let m: FsMutationResponse =
            serde_json::from_value(json!({ "success": true, "path": "/a/b" })).unwrap();
        assert!(m.success);
        let m: FsMutationResponse = serde_json::from_value(json!({})).unwrap();
        assert!(!m.success);
        let home: FsHome =
            serde_json::from_value(json!({ "home": " /root ", "pichamberDataDir": "  " })).unwrap();
        let home = home.trimmed();
        assert_eq!(home.home.as_deref(), Some("/root"));
        assert_eq!(home.pichamber_data_dir, None);
        assert_eq!(
            serde_json::to_value(FsRenameBody {
                old_path: "/a".into(),
                new_path: "/b".into()
            })
            .unwrap(),
            json!({ "oldPath": "/a", "newPath": "/b" })
        );
    }

    #[test]
    fn error_kinds() {
        assert_eq!(
            FsErrorKind::of(&server(404, "Directory not found")),
            FsErrorKind::NotFound
        );
        assert_eq!(
            FsErrorKind::of(&server(403, "Access to file denied")),
            FsErrorKind::Permission
        );
        assert_eq!(
            FsErrorKind::of(&server(409, "File has changed on disk")),
            FsErrorKind::RevisionConflict
        );
        assert_eq!(
            FsErrorKind::of(&server(400, "Specified path is not a directory")),
            FsErrorKind::NotDirectory
        );
        assert_eq!(
            FsErrorKind::of(&server(400, "Specified path is not a file")),
            FsErrorKind::NotFile
        );
        assert_eq!(FsErrorKind::of(&server(500, "boom")), FsErrorKind::Other);
        assert_eq!(FsErrorKind::of(&ClientError::Timeout), FsErrorKind::Other);
    }

    #[test]
    fn revision_helpers() {
        assert_eq!(Revision::from_header(Some("")), Revision::Unknown);
        assert_eq!(Revision::from_header(None), Revision::Unknown);
        assert_eq!(
            Revision::from_header(Some("v1:1:2")).as_known(),
            Some("v1:1:2")
        );
        assert!(Revision::Missing.is_usable_for_save());
        assert!(!Revision::Unknown.is_usable_for_save());
    }
}
