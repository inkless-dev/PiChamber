//! Typed helpers for the stage-1 REST routes, mirroring `PiClient` in
//! `packages/ui/src/lib/pi/client.ts` (paths, query parameters, bodies,
//! timeouts). Sends live in `send.rs`; auth routes in `auth.rs`.

use pc_protocol::rest::*;
use pc_protocol::server::UiSettings;
use pc_protocol::{ModelRef, ThinkingLevel};
use serde::Serialize;

use crate::error::ClientError;
use crate::http::{CallOptions, HttpClient, Method, SANDBOX_START_TIMEOUT, encode_component};

/// `/api/pi/sessions/<id>` with the id encoded.
pub(crate) fn session_path(session_id: &str, suffix: &str) -> String {
    format!(
        "/api/pi/sessions/{}{}",
        encode_component(session_id),
        suffix
    )
}

fn dir_query(directory: Option<&str>) -> Vec<(&str, &str)> {
    directory
        .filter(|d| !d.is_empty())
        .map(|d| vec![("directory", d)])
        .unwrap_or_default()
}

const NO_BODY: Option<&()> = None;

impl HttpClient {
    /// `GET /api/pi/runtime`. A 503 still carries a health body
    /// (`state: unavailable`), which this returns as `Ok`.
    pub fn runtime(&self) -> Result<RuntimeHealth, ClientError> {
        match self.json(
            Method::Get,
            "/api/pi/runtime",
            &[],
            NO_BODY,
            CallOptions::timeout(std::time::Duration::from_secs(10)).no_retry(),
        ) {
            Ok(health) => Ok(health),
            Err(ClientError::Server {
                status: 503,
                code,
                message,
                ..
            }) => Ok(RuntimeHealth {
                protocol_version: pc_protocol::PROTOCOL_VERSION,
                state: pc_protocol::RuntimeState::Unavailable,
                capabilities: Vec::new(),
                stream_epoch: None,
                error: Some(pc_protocol::PiError {
                    code: code.unwrap_or(pc_protocol::ErrorCode::DaemonUnavailable),
                    message,
                    reason: None,
                    messages: None,
                }),
            }),
            Err(other) => Err(other),
        }
    }

    pub fn list_projects(&self) -> Result<ProjectListResponse, ClientError> {
        self.json(
            Method::Get,
            "/api/pi/projects",
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    pub fn select_project(&self, directory: &str) -> Result<ProjectSelect, ClientError> {
        let body = ProjectSelect {
            directory: directory.to_owned(),
        };
        self.json(
            Method::Post,
            "/api/pi/projects/select",
            &[],
            Some(&body),
            CallOptions::default(),
        )
    }

    /// `GET /api/pi/sessions[?directory=]`.
    pub fn list_sessions(
        &self,
        directory: Option<&str>,
    ) -> Result<SessionListResponse, ClientError> {
        self.json(
            Method::Get,
            "/api/pi/sessions",
            &dir_query(directory),
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `POST /api/pi/sessions` (201 with a detail).
    pub fn create_session(
        &self,
        input: &SessionCreateInput,
    ) -> Result<SessionDetailResponse, ClientError> {
        self.json(
            Method::Post,
            "/api/pi/sessions",
            &[],
            Some(input),
            CallOptions::timeout(SANDBOX_START_TIMEOUT),
        )
    }

    /// `GET /api/pi/sessions/:id[?directory=]`.
    pub fn session(
        &self,
        session_id: &str,
        directory: Option<&str>,
    ) -> Result<SessionDetailResponse, ClientError> {
        self.json(
            Method::Get,
            &session_path(session_id, ""),
            &dir_query(directory),
            NO_BODY,
            CallOptions::timeout(SANDBOX_START_TIMEOUT),
        )
    }

    /// `GET /api/pi/sessions/:id/messages?before=&limit=` (older pages).
    pub fn session_messages(
        &self,
        session_id: &str,
        query: &MessagesQuery,
    ) -> Result<SessionMessagesResponse, ClientError> {
        let limit = query.limit.map(|l| l.to_string());
        let mut pairs = dir_query(query.directory.as_deref());
        if let Some(before) = query.before.as_deref().filter(|b| !b.is_empty()) {
            pairs.push(("before", before));
        }
        if let Some(limit) = limit.as_deref() {
            pairs.push(("limit", limit));
        }
        self.json(
            Method::Get,
            &session_path(session_id, "/messages"),
            &pairs,
            NO_BODY,
            CallOptions::timeout(SANDBOX_START_TIMEOUT),
        )
    }

    /// `PATCH /api/pi/sessions/:id` (204).
    pub fn rename_session(&self, session_id: &str, title: &str) -> Result<(), ClientError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            session_id: &'a str,
            title: &'a str,
        }
        self.empty(
            Method::Patch,
            &session_path(session_id, ""),
            &[],
            Some(&Body { session_id, title }),
            CallOptions::default(),
        )
    }

    /// `DELETE /api/pi/sessions/:id[?directory=]`. A 404 (already gone)
    /// counts as success, like `deleteSession`.
    pub fn delete_session(
        &self,
        session_id: &str,
        directory: Option<&str>,
    ) -> Result<(), ClientError> {
        match self.empty(
            Method::Delete,
            &session_path(session_id, ""),
            &dir_query(directory),
            NO_BODY,
            CallOptions::default(),
        ) {
            Err(ClientError::Server { status: 404, .. }) => Ok(()),
            other => other,
        }
    }

    /// `POST /api/pi/sessions/:id/abort` (204).
    pub fn abort(&self, session_id: &str) -> Result<(), ClientError> {
        self.empty(
            Method::Post,
            &session_path(session_id, "/abort"),
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `POST /api/pi/sessions/:id/bash`: run a user shell command (`!cmd`; `!!cmd` sets
    /// `exclude_from_context`). The answer is the execution id; a busy shell is an error,
    /// not acceptance (`runBash`).
    pub fn run_bash(
        &self,
        session_id: &str,
        command: &str,
        exclude_from_context: bool,
    ) -> Result<String, ClientError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            command: &'a str,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            exclude_from_context: bool,
        }
        #[derive(serde::Deserialize)]
        struct Answer {
            accepted: Option<bool>,
            id: Option<String>,
        }
        let answer: Answer = self.json(
            Method::Post,
            &session_path(session_id, "/bash"),
            &[],
            Some(&Body {
                command,
                exclude_from_context,
            }),
            CallOptions::default(),
        )?;
        match (answer.accepted, answer.id) {
            (Some(true), Some(id)) => Ok(id),
            _ => Err(ClientError::protocol("runBash: not accepted")),
        }
    }

    /// `POST /api/pi/sessions/:id/bash/abort`: stop the running shell command.
    pub fn abort_bash(&self, session_id: &str) -> Result<(), ClientError> {
        self.empty(
            Method::Post,
            &session_path(session_id, "/bash/abort"),
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `POST /api/pi/sessions/:id/discard-draft[?directory=]` (`discardDraftSession`): stop a
    /// draft session that was never sent to. `true` when the server discarded one.
    pub fn discard_draft(
        &self,
        session_id: &str,
        directory: Option<&str>,
    ) -> Result<bool, ClientError> {
        let result: Option<serde_json::Value> = self.json(
            Method::Post,
            &session_path(session_id, "/discard-draft"),
            &dir_query(directory),
            NO_BODY,
            CallOptions::default(),
        )?;
        Ok(result.is_some_and(|v| v["discarded"] == serde_json::Value::Bool(true)))
    }

    /// `POST /api/pi/sessions/:id/model` (204).
    pub fn set_model(&self, session_id: &str, model: &ModelRef) -> Result<(), ClientError> {
        let body = SetModelInput {
            session_id: session_id.to_owned(),
            model: model.clone(),
        };
        self.empty(
            Method::Post,
            &session_path(session_id, "/model"),
            &[],
            Some(&body),
            CallOptions::default(),
        )
    }

    /// `POST /api/pi/sessions/:id/thinking` (204).
    pub fn set_thinking(
        &self,
        session_id: &str,
        thinking: &ThinkingLevel,
    ) -> Result<(), ClientError> {
        let body = SetThinkingInput {
            session_id: session_id.to_owned(),
            thinking: thinking.clone(),
        };
        self.empty(
            Method::Post,
            &session_path(session_id, "/thinking"),
            &[],
            Some(&body),
            CallOptions::default(),
        )
    }

    /// `GET /api/pi/plugins[?directory=]`: plugins with state resolved for `directory`.
    pub fn plugins(
        &self,
        directory: Option<&str>,
    ) -> Result<pc_protocol::plugins::PluginListResponse, ClientError> {
        self.json(
            Method::Get,
            "/api/pi/plugins",
            &dir_query(directory),
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `GET /api/pi/plugins/sessions/:id`: a session's own plugin values.
    pub fn plugin_session_state(
        &self,
        session_id: &str,
    ) -> Result<pc_protocol::plugins::PluginSessionStateResponse, ClientError> {
        self.json(
            Method::Get,
            &format!("/api/pi/plugins/sessions/{}", encode_component(session_id)),
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `PUT /api/pi/plugins/:id/sessions/:sessionId`: set or clear (`None`) one value.
    pub fn set_plugin_session_state(
        &self,
        plugin_id: &str,
        session_id: &str,
        input: &pc_protocol::plugins::PluginSessionStateInput,
    ) -> Result<pc_protocol::plugins::PluginSessionStateUpdate, ClientError> {
        self.json(
            Method::Put,
            &format!(
                "/api/pi/plugins/{}/sessions/{}",
                encode_component(plugin_id),
                encode_component(session_id)
            ),
            &[],
            Some(input),
            CallOptions::default(),
        )
    }

    /// `POST /api/pi/extensions/control`. Never retried: a click runs a command once, and a
    /// lost answer must not run it again.
    pub fn run_extension_control(
        &self,
        input: &pc_protocol::plugins::ExtensionControlInput,
    ) -> Result<bool, ClientError> {
        let result: pc_protocol::plugins::ExtensionControlResult = self.json(
            Method::Post,
            "/api/pi/extensions/control",
            &[],
            Some(input),
            CallOptions::default().no_retry(),
        )?;
        Ok(result.ran == Some(true))
    }

    pub fn providers(&self) -> Result<ProviderListResponse, ClientError> {
        self.json(
            Method::Get,
            "/api/pi/providers",
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `GET /api/pi/commands[?directory=]`.
    pub fn commands(&self, directory: Option<&str>) -> Result<CommandListResponse, ClientError> {
        self.json(
            Method::Get,
            "/api/pi/commands",
            &dir_query(directory),
            NO_BODY,
            CallOptions::default(),
        )
    }

    pub fn ui_settings(&self) -> Result<UiSettings, ClientError> {
        self.json(
            Method::Get,
            "/api/pi/ui-settings",
            &[],
            NO_BODY,
            CallOptions::default(),
        )
    }

    /// `PUT /api/pi/ui-settings`; answers the saved record.
    pub fn put_ui_settings(&self, settings: &UiSettings) -> Result<UiSettings, ClientError> {
        self.json(
            Method::Put,
            "/api/pi/ui-settings",
            &[],
            Some(settings),
            CallOptions::default(),
        )
    }
}
