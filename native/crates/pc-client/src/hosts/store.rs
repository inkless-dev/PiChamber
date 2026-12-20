//! Settings-file access shared with the Electron desktop app.
//!
//! Port of `settingsFilePath`, `runtimeStateFilePath`, `readJsonFile`,
//! `writeJsonFile`, `readSettingsRoot`, `mutateSettingsRoot`,
//! `readDesktopHostsConfig` and `writeDesktopHostsConfig`.
//!
//! The desktop keeps two files in the data directory:
//! - `settings.json`: the portable settings. When it carries
//!   `__pichamberSettingsScope: "portable-v1"` the server has already split
//!   local keys out of it.
//! - `runtime-state.json`: local-only state (hosts, window state, tokens).
//!
//! Reading: the runtime state alone when the portable file is split,
//! otherwise portable keys with the runtime state on top (not yet split).
//! Writing always goes to `runtime-state.json`, never to `settings.json`,
//! and only after a fresh read, so every other key survives.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context;
use serde_json::{Map, Value};

use super::HostsConfig;

const SETTINGS_FILE: &str = "settings.json";
const RUNTIME_STATE_FILE: &str = "runtime-state.json";
const SCOPE_KEY: &str = "__pichamberSettingsScope";
const SCOPE_PORTABLE: &str = "portable-v1";

/// Serialises read-modify-write within this process (Electron does the same
/// with a promise chain). Another process editing the files is not locked
/// against; the atomic rename keeps each file whole.
static MUTATION_LOCK: Mutex<()> = Mutex::new(());
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The two files, under the PiChamber data directory
/// (`PICHAMBER_DATA_DIR`, else `~/.config/pichamber`; see
/// `pc-app/src/local_server.rs::data_dir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsPaths {
    pub settings: PathBuf,
    pub runtime_state: PathBuf,
}

impl SettingsPaths {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        let dir = data_dir.as_ref();
        Self {
            settings: dir.join(SETTINGS_FILE),
            runtime_state: dir.join(RUNTIME_STATE_FILE),
        }
    }
}

/// `readJsonFile` + `asSettingsRecord`: a missing, unreadable, malformed or
/// non-object file is `{}`.
fn read_object(path: &Path) -> Map<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        Ok(_) => Map::new(),
        Err(error) => {
            log::warn!("failed to parse {}: {error}", path.display());
            Map::new()
        }
    }
}

/// `readSettingsRoot`.
pub fn read_settings_root(paths: &SettingsPaths) -> Map<String, Value> {
    let runtime = read_object(&paths.runtime_state);
    let portable = read_object(&paths.settings);
    if portable.get(SCOPE_KEY).and_then(Value::as_str) == Some(SCOPE_PORTABLE) {
        return runtime;
    }
    let mut merged = portable;
    merged.extend(runtime);
    merged
}

/// `mutateSettingsRoot`: read the root, let `mutate` edit it, write it to
/// `runtime-state.json` atomically.
pub fn mutate_settings_root(
    paths: &SettingsPaths,
    mutate: impl FnOnce(&mut Map<String, Value>),
) -> anyhow::Result<()> {
    let _guard = MUTATION_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut root = read_settings_root(paths);
    mutate(&mut root);
    write_json_file(&paths.runtime_state, &Value::Object(root))
}

/// `writeJsonFile`: directory 0700, temp file 0600, rename, 0600.
fn write_json_file(path: &Path, data: &Value) -> anyhow::Result<()> {
    let directory = path.parent().context("settings path has no directory")?;
    create_private_dir(directory)?;
    let text = serde_json::to_string_pretty(data)?;
    let tmp = path.with_file_name(format!(
        "{}.tmp-{}-{}-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed),
        super::random_hex(6),
    ));
    let result = (|| -> anyhow::Result<()> {
        let mut file = open_private(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        set_mode(path, 0o600)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.with_context(|| format!("writing {}", path.display()))
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    set_mode(dir, 0o700)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> anyhow::Result<()> {
    Ok(std::fs::create_dir_all(dir)?)
}

#[cfg(unix)]
fn open_private(path: &Path) -> anyhow::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    Ok(std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> anyhow::Result<std::fs::File> {
    Ok(std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(mode),
    )?)
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> anyhow::Result<()> {
    Ok(())
}

/// `readDesktopHostsConfig`.
pub fn read_hosts(paths: &SettingsPaths) -> HostsConfig {
    HostsConfig::from_root(&read_settings_root(paths))
}

/// `writeDesktopHostsConfig`: replaces `desktopHosts` and
/// `desktopDefaultHostId`, sets `desktopInitialHostChoiceCompleted`, and
/// leaves every other key (including the local client token) as found.
/// Hosts that fail sanitising are dropped, exactly as Electron drops them.
pub fn write_hosts(paths: &SettingsPaths, config: &HostsConfig) -> anyhow::Result<()> {
    mutate_settings_root(paths, |root| config.apply_to_root(root))
}
