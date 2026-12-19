//! The HTTP command plane for terminals (`runtime.js` routes, mirrored by
//! `packages/ui/src/lib/terminalApi.ts`). Output and input go over the
//! WebSocket ([`crate::TerminalConnection`]); everything else is REST.
//!
//! | Call | Route |
//! | --- | --- |
//! | [`TerminalApi::terminal_shells`] | `GET /api/terminal/shells` |
//! | [`TerminalApi::create_terminal`] | `POST /api/terminal/create` |
//! | [`TerminalApi::resize_terminal`] | `POST /api/terminal/:id/resize` |
//! | [`TerminalApi::update_terminal_appearance`] | `POST /api/terminal/:id/appearance` |
//! | [`TerminalApi::restart_terminal`] | `POST /api/terminal/:id/restart` |
//! | [`TerminalApi::close_terminal`] | `DELETE /api/terminal/:id` |
//! | [`TerminalApi::force_kill_terminals`] | `POST /api/terminal/force-kill` |
//!
//! Every call blocks; run them on `pc_client::Workers`.

use pc_client::http::encode_component;
use pc_client::{CallOptions, ClientError, HttpClient, Method};
use serde::{Deserialize, Serialize};

/// Shell ids the server accepts (`TERMINAL_SHELL_IDS` plus `auto`).
pub const TERMINAL_SHELLS: &[&str] = &[
    "auto",
    "bash",
    "zsh",
    "sh",
    "fish",
    "pwsh",
    "powershell",
    "cmd",
    "dash",
    "ksh",
    "nu",
];

const NO_BODY: Option<&()> = None;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    Dark,
}

/// `CreateTerminalOptions`. Only `cwd` is required; the server defaults to
/// 80×24, `dark`, `auto`, no login shell, and a random id.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTerminalOptions {
    pub cwd: String,
    /// Client-chosen stable id (≤ 128 chars). Creating an id that is
    /// already running in the same `cwd` returns the existing terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_mode: Option<ThemeMode>,
    /// CSS colour (`#rrggbb`, `#rgb` or `rgb(...)`) the server reports for
    /// OSC 11 before a renderer is attached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_background: Option<String>,
    /// Same, for OSC 10.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_foreground: Option<String>,
    /// One of [`TERMINAL_SHELLS`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_shell: Option<bool>,
}

/// `TerminalSession`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionInfo {
    pub session_id: String,
    pub cols: u16,
    pub rows: u16,
    /// `running`, `exited` or `error`.
    pub status: String,
}

/// `TerminalShellOption`: one row of the shell picker.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellOption {
    pub id: String,
    pub name: String,
    pub supports_login: bool,
}

/// Appearance pushed to a running terminal (answers OSC 10/11 and drives
/// Mode 2031 notifications on the server).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAppearance {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_mode: Option<ThemeMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_foreground: Option<String>,
}

/// `force-kill` target: one id, or every terminal in `cwd`, or all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForceKillOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForceKillResponse {
    #[serde(default)]
    killed_session_ids: Vec<String>,
}

#[derive(Serialize)]
struct ResizeBody {
    cols: u16,
    rows: u16,
}

fn session_path(id: &str, suffix: &str) -> String {
    format!("/api/terminal/{}{suffix}", encode_component(id))
}

/// Terminal routes on [`HttpClient`].
pub trait TerminalApi {
    /// Shells available on the server, filtered to known ids like
    /// `listTerminalShells`.
    fn terminal_shells(&self) -> Result<Vec<ShellOption>, ClientError>;
    /// Start (or join) a PTY. Not retried: a retry could race a different
    /// shell or cwd for the same id.
    fn create_terminal(
        &self,
        options: &CreateTerminalOptions,
    ) -> Result<TerminalSessionInfo, ClientError>;
    /// Bounds: 1–1000 cols, 1–500 rows (400 otherwise).
    fn resize_terminal(&self, id: &str, cols: u16, rows: u16) -> Result<(), ClientError>;
    fn update_terminal_appearance(
        &self,
        id: &str,
        appearance: &TerminalAppearance,
    ) -> Result<(), ClientError>;
    /// Replace the PTY under the same id; attached sockets get `restarted`.
    fn restart_terminal(
        &self,
        id: &str,
        options: &CreateTerminalOptions,
    ) -> Result<TerminalSessionInfo, ClientError>;
    /// SIGTERM then SIGKILL; attached sockets get a fatal `CLOSED` error.
    fn close_terminal(&self, id: &str) -> Result<(), ClientError>;
    /// Returns the ids that were killed.
    fn force_kill_terminals(&self, options: &ForceKillOptions) -> Result<Vec<String>, ClientError>;
}

impl TerminalApi for HttpClient {
    fn terminal_shells(&self) -> Result<Vec<ShellOption>, ClientError> {
        let raw: serde_json::Value = self.json(
            Method::Get,
            "/api/terminal/shells",
            &[],
            NO_BODY,
            CallOptions::default(),
        )?;
        let list = raw.as_array().cloned().unwrap_or_default();
        Ok(list
            .into_iter()
            .filter_map(|v| serde_json::from_value::<ShellOption>(v).ok())
            .filter(|s| TERMINAL_SHELLS.contains(&s.id.as_str()))
            .collect())
    }

    fn create_terminal(
        &self,
        options: &CreateTerminalOptions,
    ) -> Result<TerminalSessionInfo, ClientError> {
        self.json(
            Method::Post,
            "/api/terminal/create",
            &[],
            Some(options),
            CallOptions::default().no_retry(),
        )
    }

    fn resize_terminal(&self, id: &str, cols: u16, rows: u16) -> Result<(), ClientError> {
        self.empty(
            Method::Post,
            &session_path(id, "/resize"),
            &[],
            Some(&ResizeBody { cols, rows }),
            CallOptions::default(),
        )
    }

    fn update_terminal_appearance(
        &self,
        id: &str,
        appearance: &TerminalAppearance,
    ) -> Result<(), ClientError> {
        self.empty(
            Method::Post,
            &session_path(id, "/appearance"),
            &[],
            Some(appearance),
            CallOptions::default(),
        )
    }

    fn restart_terminal(
        &self,
        id: &str,
        options: &CreateTerminalOptions,
    ) -> Result<TerminalSessionInfo, ClientError> {
        self.json(
            Method::Post,
            &session_path(id, "/restart"),
            &[],
            Some(options),
            CallOptions::default().no_retry(),
        )
    }

    fn close_terminal(&self, id: &str) -> Result<(), ClientError> {
        self.empty(
            Method::Delete,
            &session_path(id, ""),
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    fn force_kill_terminals(&self, options: &ForceKillOptions) -> Result<Vec<String>, ClientError> {
        let response: ForceKillResponse = self.json(
            Method::Post,
            "/api/terminal/force-kill",
            &[],
            Some(options),
            CallOptions::default().no_retry(),
        )?;
        Ok(response.killed_session_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_body_is_camel_case_and_sparse() {
        let body = serde_json::to_value(CreateTerminalOptions {
            cwd: "/repo".into(),
            session_id: Some("t1".into()),
            cols: Some(120),
            theme_mode: Some(ThemeMode::Light),
            login_shell: Some(false),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "cwd": "/repo", "sessionId": "t1", "cols": 120,
                "themeMode": "light", "loginShell": false,
            })
        );
    }

    #[test]
    fn session_ids_are_path_encoded() {
        assert_eq!(
            session_path("a b/c", "/resize"),
            "/api/terminal/a%20b%2Fc/resize"
        );
    }
}
