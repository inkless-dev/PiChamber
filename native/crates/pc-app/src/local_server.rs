//! Local mode, the default: run `pichamber serve` as a child process and connect to it
//! (`pc_client::local`). The supervisor restarts a crashed server; every start has a new port
//! and token, which the shell picks up on the UI thread.
//!
//! Where the server comes from, first match wins:
//! 1. `PICHAMBER_NODE` (runtime) and `PICHAMBER_CLI` (`cli.js`).
//! 2. Bundled next to the executable: `resources/node/bin/node` (`node.exe` on Windows) and
//!    `resources/web/bin/cli.js` (packaging, PLAN §N4).
//! 3. A source checkout: `packages/web/bin/cli.js` above the executable, run with `node` (or
//!    `bun`) from `PATH`.
//! 4. An npm global install (`npm i -g @pi-chamber/web`): the `pichamber` command on `PATH`.
//!
//! The data directory is the one the Electron app and CLI share: `PICHAMBER_DATA_DIR`, else
//! `~/.config/pichamber` (`pichamber-data-dir.js`).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::{Context, bail};
use pc_client::{LocalEvent, LocalServerConfig, LocalSupervisor};

/// Find the runtime and `cli.js`.
pub fn config() -> anyhow::Result<LocalServerConfig> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let (program, cli) = match (env_path("PICHAMBER_NODE"), env_path("PICHAMBER_CLI")) {
        (Some(node), Some(cli)) => (node, cli),
        (node, cli) => {
            let bundled = exe_dir.as_deref().and_then(bundled);
            let cli = cli
                .or_else(|| bundled.as_ref().map(|b| b.1.clone()))
                .or_else(|| exe_dir.as_deref().and_then(checkout_cli))
                .or_else(installed_cli)
                .context(
                    "no PiChamber server found (set PICHAMBER_CLI to packages/web/bin/cli.js)",
                )?;
            let node = node
                .or_else(|| bundled.map(|b| b.0))
                .or_else(|| on_path("node", false))
                .or_else(|| on_path("bun", false))
                .context("no Node runtime found (install Node or set PICHAMBER_NODE)")?;
            (node, cli)
        }
    };
    if !cli.is_file() {
        bail!("{} does not exist", cli.display());
    }
    Ok(LocalServerConfig::new(program, cli, data_dir()?))
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn bundled(exe_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let res = exe_dir.join("resources");
    let node = if cfg!(windows) {
        res.join("node").join("node.exe")
    } else {
        res.join("node").join("bin").join("node")
    };
    let cli = res.join("web").join("bin").join("cli.js");
    (node.is_file() && cli.is_file()).then_some((node, cli))
}

fn checkout_cli(exe_dir: &Path) -> Option<PathBuf> {
    exe_dir
        .ancestors()
        .map(|d| d.join("packages").join("web").join("bin").join("cli.js"))
        .find(|p| p.is_file())
}

/// The `cli.js` behind an installed `pichamber` command: a symlink to it on Unix, an npm
/// `.cmd` shim beside `node_modules` on Windows.
fn installed_cli() -> Option<PathBuf> {
    // Located, never run: the server is always the runtime plus `cli.js`.
    let bin = on_path("pichamber", true)?;
    if cfg!(windows) {
        let dir = bin.parent()?;
        let cli = dir.join("node_modules/@pi-chamber/web/bin/cli.js");
        return cli.is_file().then_some(cli);
    }
    let cli = std::fs::canonicalize(&bin).ok()?;
    (cli.file_name()? == "cli.js").then_some(cli)
}

/// `shim`: on Windows also accept a `.cmd` shim. Only for locating files; launching a batch
/// shim would start `cmd.exe` (a console grandchild), so runtimes must be real `.exe`s.
fn on_path(program: &str, shim: bool) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) && shim {
        vec![format!("{program}.cmd")]
    } else if cfg!(windows) {
        vec![format!("{program}.exe")]
    } else {
        vec![program.to_string()]
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

/// `resolvePiChamberDataDir`.
pub fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(dir) = env_path("PICHAMBER_DATA_DIR") {
        return Ok(std::path::absolute(dir)?);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|v| !v.is_empty())
        .context("no home directory")?;
    Ok(PathBuf::from(home).join(".config").join("pichamber"))
}

/// The running supervisor and its events for the UI thread.
pub struct Local {
    supervisor: Option<LocalSupervisor>,
    pub events: Receiver<LocalEvent>,
}

impl Local {
    /// Start supervising; `wake` pings the UI thread after each event.
    pub fn start(config: LocalServerConfig, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx): (Sender<LocalEvent>, _) = channel();
        let supervisor = LocalSupervisor::start(config, move |event| {
            match &event {
                LocalEvent::Started { base_url, .. } => log::info!("local server at {base_url}"),
                LocalEvent::StartFailed { error, retry_in } => {
                    log::warn!("local server failed to start: {error} (retry in {retry_in:?})")
                }
                LocalEvent::Exited { code, retry_in } => {
                    log::warn!("local server exited ({code:?}); restarting in {retry_in:?}")
                }
                LocalEvent::Stopped => {}
            }
            let _ = tx.send(event);
            wake();
        });
        Self {
            supervisor: Some(supervisor),
            events: rx,
        }
    }

    /// Stop the server (graceful shutdown, then signals); blocks up to a few seconds.
    pub fn stop(&mut self) {
        if let Some(s) = self.supervisor.take() {
            s.stop();
        }
    }

    /// The app is quitting: ask the server to stop, without holding the window open while it
    /// does (see `LocalSupervisor::stop_detached`).
    pub fn stop_for_quit(&mut self) {
        if let Some(s) = self.supervisor.take() {
            s.stop_detached(std::time::Duration::from_millis(300));
        }
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_checkout_cli_from_a_target_dir() {
        let exe = std::env::current_exe().unwrap();
        let cli = checkout_cli(exe.parent().unwrap()).expect("running inside the repo");
        assert!(cli.ends_with("packages/web/bin/cli.js"));
    }
}
