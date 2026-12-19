use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::name::validate_name;

/// Why a document could not be read.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("invalid document name {0:?}")]
    InvalidName(String),
    /// The file exists but could not be read (permissions, I/O). Not the same as missing.
    #[error("cannot read document {name}: {source}")]
    Unreadable { name: String, source: io::Error },
    /// The file was read but is not valid JSON. It is left untouched.
    #[error("document {name} is malformed: {source}")]
    Malformed {
        name: String,
        source: serde_json::Error,
    },
}

/// Why a document could not be written or moved.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("invalid document name {0:?}")]
    InvalidName(String),
    #[error("cannot write document {name}: {source}")]
    Io { name: String, source: io::Error },
}

/// Result of [`Store::write`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    /// A newer revision was already applied; nothing changed on disk.
    Stale,
}

/// A directory of named JSON documents. Cheap to clone; clones share revision state.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    /// Last applied revision per document. Held across the whole write so
    /// concurrent writers are serialized and cannot regress state.
    revisions: Mutex<HashMap<String, u64>>,
    tmp_counter: AtomicU64,
    #[cfg(test)]
    crash_before_rename: std::sync::atomic::AtomicBool,
}

/// Directory the app keeps its documents in: `<data dir>/native-state`, where the
/// data dir follows `pichamber-data-dir.js` (`PICHAMBER_DATA_DIR`, else
/// `~/.config/pichamber`; `USERPROFILE` on Windows).
pub fn default_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let base = match env("PICHAMBER_DATA_DIR") {
        Some(dir) => std::path::absolute(dir).ok()?,
        None => {
            let home = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
            PathBuf::from(home).join(".config").join("pichamber")
        }
    };
    Some(base.join("native-state"))
}

impl Store {
    /// Open (creating if needed) `dir`, and remove temp files left by a crashed write.
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Store> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        for entry in fs::read_dir(&dir)?.flatten() {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            if file.starts_with('.') && file.contains(".json.tmp-") {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(Store {
            inner: Arc::new(Inner {
                dir,
                revisions: Mutex::new(HashMap::new()),
                tmp_counter: AtomicU64::new(0),
                #[cfg(test)]
                crash_before_rename: std::sync::atomic::AtomicBool::new(false),
            }),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    /// Path of a document file.
    pub fn path(&self, name: &str) -> Result<PathBuf, WriteError> {
        validate_name(name)?;
        Ok(self.inner.dir.join(format!("{name}.json")))
    }

    /// `Ok(None)` when the document does not exist.
    pub fn load(&self, name: &str) -> Result<Option<Value>, LoadError> {
        let path = self
            .path(name)
            .map_err(|_| LoadError::InvalidName(name.chars().take(80).collect()))?;
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(LoadError::Unreadable {
                    name: name.into(),
                    source,
                });
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|source| LoadError::Malformed {
                name: name.into(),
                source,
            })
    }

    /// Move a (malformed) document to `<name>.corrupt-<unix ms>.json` so a fresh
    /// one can be written. Returns the new path, or `None` if there was no file.
    pub fn quarantine(&self, name: &str) -> Result<Option<PathBuf>, WriteError> {
        let path = self.path(name)?;
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let mut target = self.inner.dir.join(format!("{name}.corrupt-{ms}.json"));
        let mut n = 1;
        while target.exists() {
            target = self.inner.dir.join(format!("{name}.corrupt-{ms}-{n}.json"));
            n += 1;
        }
        match fs::rename(&path, &target) {
            Ok(()) => Ok(Some(target)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(WriteError::Io {
                name: name.into(),
                source,
            }),
        }
    }

    /// Atomically replace the document, unless a newer revision was already applied
    /// by this store (then [`WriteOutcome::Stale`]). Equal revisions are applied.
    /// The first write after `open` is always accepted.
    pub fn write(
        &self,
        name: &str,
        revision: u64,
        value: &Value,
    ) -> Result<WriteOutcome, WriteError> {
        let path = self.path(name)?;
        let io_err = |source| WriteError::Io {
            name: name.into(),
            source,
        };
        let bytes = serde_json::to_vec(value).map_err(|e| io_err(e.into()))?;
        let mut revisions = self
            .inner
            .revisions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if revisions.get(name).is_some_and(|&last| last > revision) {
            return Ok(WriteOutcome::Stale);
        }
        let n = self.inner.tmp_counter.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .inner
            .dir
            .join(format!(".{name}.json.tmp-{}-{n}", std::process::id()));
        let result = self.replace(&tmp, &path, &bytes);
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(io_err)?;
        revisions.insert(name.to_string(), revision);
        Ok(WriteOutcome::Written)
    }

    fn replace(&self, tmp: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut file = File::create(tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(test)]
        if self.inner.crash_before_rename.load(Ordering::SeqCst) {
            return Err(io::Error::other("simulated crash before rename"));
        }
        // std::fs::rename replaces an existing target on Unix (rename(2)) and on
        // Windows (MoveFileExW with MOVEFILE_REPLACE_EXISTING).
        fs::rename(tmp, path)?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_crash_before_rename(&self, on: bool) {
        self.inner.crash_before_rename.store(on, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pc-store-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_then_roundtrip() {
        let s = Store::open(tmp("rt")).unwrap();
        assert!(s.load("a").unwrap().is_none());
        assert_eq!(
            s.write("a", 1, &json!({"x": 1})).unwrap(),
            WriteOutcome::Written
        );
        assert_eq!(s.load("a").unwrap(), Some(json!({"x": 1})));
    }

    #[test]
    fn crash_between_temp_and_rename_keeps_old_file() {
        let dir = tmp("crash");
        let s = Store::open(&dir).unwrap();
        s.write("a", 1, &json!("old")).unwrap();
        s.set_crash_before_rename(true);
        assert!(s.write("a", 2, &json!("new")).is_err());
        assert_eq!(s.load("a").unwrap(), Some(json!("old")));
        // Revision 2 was not applied, so a retry of revision 2 still lands.
        s.set_crash_before_rename(false);
        assert_eq!(
            s.write("a", 2, &json!("new")).unwrap(),
            WriteOutcome::Written
        );
        assert_eq!(s.load("a").unwrap(), Some(json!("new")));
    }

    #[test]
    fn open_removes_leftover_temp_files() {
        let dir = tmp("leftover");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".a.json.tmp-1-0"), "partial").unwrap();
        fs::write(dir.join("a.json"), "1").unwrap();
        let s = Store::open(&dir).unwrap();
        assert!(!dir.join(".a.json.tmp-1-0").exists());
        assert_eq!(s.load("a").unwrap(), Some(json!(1)));
    }

    #[test]
    fn older_revision_is_dropped() {
        let s = Store::open(tmp("rev")).unwrap();
        s.write("a", 5, &json!(5)).unwrap();
        assert_eq!(s.write("a", 4, &json!(4)).unwrap(), WriteOutcome::Stale);
        assert_eq!(s.write("a", 5, &json!(50)).unwrap(), WriteOutcome::Written);
        assert_eq!(s.load("a").unwrap(), Some(json!(50)));
        // Other documents are independent.
        assert_eq!(s.write("b", 1, &json!(1)).unwrap(), WriteOutcome::Written);
    }

    #[test]
    fn malformed_is_reported_and_kept_until_quarantined() {
        let dir = tmp("bad");
        let s = Store::open(&dir).unwrap();
        fs::write(dir.join("a.json"), "{not json").unwrap();
        assert!(matches!(s.load("a"), Err(LoadError::Malformed { .. })));
        assert!(matches!(s.load("a"), Err(LoadError::Malformed { .. })));
        assert_eq!(fs::read_to_string(dir.join("a.json")).unwrap(), "{not json");
        let moved = s.quarantine("a").unwrap().unwrap();
        assert!(
            moved
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("a.corrupt-")
        );
        assert_eq!(fs::read_to_string(&moved).unwrap(), "{not json");
        assert!(s.load("a").unwrap().is_none());
        assert!(s.quarantine("a").unwrap().is_none());
    }

    #[test]
    fn unreadable_is_not_missing() {
        let dir = tmp("unread");
        let s = Store::open(&dir).unwrap();
        fs::create_dir(dir.join("a.json")).unwrap(); // a directory cannot be read as a file
        assert!(matches!(s.load("a"), Err(LoadError::Unreadable { .. })));
    }

    #[test]
    fn names_are_validated() {
        let s = Store::open(tmp("names")).unwrap();
        for bad in [
            "",
            "../x",
            "a/b",
            "a\\b",
            "a.b",
            ".hidden",
            "con",
            "NUL",
            &"x".repeat(65),
        ] {
            assert!(
                matches!(s.load(bad), Err(LoadError::InvalidName(_))),
                "{bad}"
            );
            assert!(
                matches!(s.write(bad, 1, &json!(1)), Err(WriteError::InvalidName(_))),
                "{bad}"
            );
        }
        for good in ["message-queue-store", "drafts_2", &"x".repeat(64)] {
            assert!(s.write(good, 1, &json!(1)).is_ok(), "{good}");
        }
    }
}
