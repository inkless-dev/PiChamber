//! [`SettingsApi`]: the settings routes pc-client lacks, as blocking typed
//! calls on [`HttpClient`]. `ui_settings`, `put_ui_settings` and `providers`
//! already live in `pc_client::api` and are not repeated here.
//!
//! Every method blocks; run it on `pc_client::Workers`. Retry policy:
//! reads and idempotent merges keep `HttpClient`'s one transient retry;
//! anything that creates something, submits a credential or may start a
//! sandbox (`login`, `respond`, `logout`, add model, sandbox writes) never
//! retries, because a lost reply does not mean nothing happened.
//!
//! Error shapes: `{ error: { code, reason?, messages? } }` for daemon-backed
//! routes (`INVALID_ARGUMENT`, `PROVIDER_AUTH_REQUIRED`, ...), and for the
//! sandbox routes `INVALID_SANDBOX_SETTING` / `INVALID_SANDBOX_PROFILE` (400,
//! with `reason` and `messages`), `PROJECT_NOT_FOUND` (404),
//! `SANDBOX_REQUEST_FAILED` (500). They arrive as `ClientError::Server`.

use std::time::Duration;

use pc_client::http::{CallOptions, DEFAULT_TIMEOUT, SANDBOX_START_TIMEOUT, encode_component};
use pc_client::{ClientError, HttpClient, Method};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::defaults::{
    DefaultsSaved, DefaultsUpdate, PiSettingsSnapshot, PiSettingsUpdate, PiSettingsUpdated,
};
use crate::providers::{
    AddModelDetails, LoginInput, LoginResponse, ProviderConfigResponse, ProviderList,
    ProviderStatus, SetModelsInput,
};
use crate::sandbox::{
    ProfileResponse, ProjectSandboxList, ProjectSandboxState, ProjectSandboxUpdate,
    SandboxDefaults, SandboxDefaultsSaved, SandboxDefaultsUpdate, SandboxProfile, SandboxStatus,
};

/// Deadline for a login start: the daemon may open a browser listener.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

const NO_BODY: Option<&()> = None;

/// `GET /api/pi/themes`: custom theme documents served from the data dir.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct CustomThemes {
    pub themes: Vec<Value>,
}

fn call<B: Serialize + ?Sized, T: DeserializeOwned>(
    client: &HttpClient,
    method: Method,
    path: &str,
    body: Option<&B>,
    options: CallOptions,
) -> Result<T, ClientError> {
    client.json(method, path, &[], body, options)
}

fn require<'a>(value: &'a str, what: &str) -> Result<&'a str, ClientError> {
    if value.trim().is_empty() {
        return Err(ClientError::Invalid(format!("{what} is required")));
    }
    Ok(value)
}

fn provider_path(provider_id: &str, suffix: &str) -> Result<String, ClientError> {
    require(provider_id, "A provider id")?;
    Ok(format!(
        "/api/pi/providers/{}{suffix}",
        encode_component(provider_id)
    ))
}

fn login_path(provider_id: &str, login_id: &str, suffix: &str) -> Result<String, ClientError> {
    require(login_id, "A login id")?;
    provider_path(
        provider_id,
        &format!("/login/{}{suffix}", encode_component(login_id)),
    )
}

/// The settings routes (see the module docs).
pub trait SettingsApi {
    /// `GET /api/pi/settings`: Pi's own settings and the PiChamber sidecar.
    fn pi_settings(&self) -> Result<PiSettingsSnapshot, ClientError>;
    /// `PUT /api/pi/settings/pi`.
    fn set_pi_settings(&self, update: &PiSettingsUpdate) -> Result<PiSettingsUpdated, ClientError>;
    /// `PUT /api/pi/settings/defaults`: merges into the sidecar and answers it.
    fn set_defaults(&self, update: &DefaultsUpdate) -> Result<DefaultsSaved, ClientError>;
    /// `GET /api/pi/themes`.
    fn custom_themes(&self) -> Result<CustomThemes, ClientError>;

    /// `POST /api/pi/providers/refresh` (`{ directory? }`).
    fn refresh_providers(&self, directory: Option<&str>) -> Result<ProviderList, ClientError>;
    /// `GET /api/pi/providers/:id/status`.
    fn provider_status(&self, provider_id: &str) -> Result<ProviderStatus, ClientError>;
    /// `GET /api/pi/providers/:id/config`.
    fn provider_config(&self, provider_id: &str) -> Result<ProviderConfigResponse, ClientError>;
    /// `PUT /api/pi/providers/:id/models`: replaces the custom provider config.
    fn set_provider_models(
        &self,
        input: &SetModelsInput,
    ) -> Result<ProviderConfigResponse, ClientError>;
    /// `POST /api/pi/providers/:id/models` (201): appends one model.
    fn add_provider_model(
        &self,
        provider_id: &str,
        model: &AddModelDetails,
    ) -> Result<ProviderConfigResponse, ClientError>;
    /// `POST /api/pi/providers/:id/login` (202): starts an API-key or OAuth login.
    fn provider_login(&self, input: &LoginInput) -> Result<LoginResponse, ClientError>;
    /// `GET /api/pi/providers/:id/login/:loginId`: the poll.
    fn provider_login_status(
        &self,
        provider_id: &str,
        login_id: &str,
    ) -> Result<LoginResponse, ClientError>;
    /// `POST /api/pi/providers/:id/login/:loginId/respond { value }`: answers
    /// a prompt (a pasted code or redirect URL). `value` is a credential.
    fn provider_login_respond(
        &self,
        provider_id: &str,
        login_id: &str,
        value: &str,
    ) -> Result<LoginResponse, ClientError>;
    /// `POST /api/pi/providers/:id/logout`.
    fn provider_logout(&self, provider_id: &str) -> Result<ProviderStatus, ClientError>;

    /// `GET /api/pi/sandbox`.
    fn sandbox_status(&self) -> Result<SandboxStatus, ClientError>;
    /// `POST /api/pi/sandbox/recheck`.
    fn sandbox_recheck(&self) -> Result<SandboxStatus, ClientError>;
    /// `GET /api/pi/sandbox/projects`.
    fn sandbox_projects(&self) -> Result<ProjectSandboxList, ClientError>;
    /// `GET /api/pi/sandbox/defaults`.
    fn sandbox_defaults(&self) -> Result<SandboxDefaults, ClientError>;
    /// `PUT /api/pi/sandbox/defaults`: the saved default and every project's state.
    fn set_sandbox_defaults(
        &self,
        update: &SandboxDefaultsUpdate,
    ) -> Result<SandboxDefaultsSaved, ClientError>;
    /// `PUT /api/pi/sandbox/projects/:projectId`: only the fields of `update`.
    fn set_project_sandbox(
        &self,
        project_id: &str,
        update: &ProjectSandboxUpdate,
    ) -> Result<ProjectSandboxState, ClientError>;
    /// `GET /api/pi/sandbox/profile`.
    fn sandbox_profile(&self) -> Result<Option<SandboxProfile>, ClientError>;
    /// `PUT /api/pi/sandbox/profile { content }`: 400 `INVALID_SANDBOX_PROFILE`
    /// carries `messages` naming what the launcher refused.
    fn save_sandbox_profile(&self, content: &str) -> Result<Option<SandboxProfile>, ClientError>;
    /// `DELETE /api/pi/sandbox/profile`: back to the built-in profile.
    fn reset_sandbox_profile(&self) -> Result<Option<SandboxProfile>, ClientError>;
}

impl SettingsApi for HttpClient {
    fn pi_settings(&self) -> Result<PiSettingsSnapshot, ClientError> {
        call(
            self,
            Method::Get,
            "/api/pi/settings",
            NO_BODY,
            CallOptions::default(),
        )
    }

    fn set_pi_settings(&self, update: &PiSettingsUpdate) -> Result<PiSettingsUpdated, ClientError> {
        call(
            self,
            Method::Put,
            "/api/pi/settings/pi",
            Some(update),
            CallOptions::default(),
        )
    }

    fn set_defaults(&self, update: &DefaultsUpdate) -> Result<DefaultsSaved, ClientError> {
        crate::defaults::validate_update(update)
            .map_err(|e| ClientError::Invalid(e.to_string()))?;
        call(
            self,
            Method::Put,
            "/api/pi/settings/defaults",
            Some(update),
            CallOptions::default(),
        )
    }

    fn custom_themes(&self) -> Result<CustomThemes, ClientError> {
        call(
            self,
            Method::Get,
            "/api/pi/themes",
            NO_BODY,
            CallOptions::default(),
        )
    }

    fn refresh_providers(&self, directory: Option<&str>) -> Result<ProviderList, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            directory: Option<&'a str>,
        }
        let directory = directory.filter(|d| !d.is_empty());
        call(
            self,
            Method::Post,
            "/api/pi/providers/refresh",
            Some(&Body { directory }),
            CallOptions::timeout(SANDBOX_START_TIMEOUT).no_retry(),
        )
    }

    fn provider_status(&self, provider_id: &str) -> Result<ProviderStatus, ClientError> {
        let path = provider_path(provider_id, "/status")?;
        call(self, Method::Get, &path, NO_BODY, CallOptions::default())
    }

    fn provider_config(&self, provider_id: &str) -> Result<ProviderConfigResponse, ClientError> {
        let path = provider_path(provider_id, "/config")?;
        call(self, Method::Get, &path, NO_BODY, CallOptions::default())
    }

    fn set_provider_models(
        &self,
        input: &SetModelsInput,
    ) -> Result<ProviderConfigResponse, ClientError> {
        let path = provider_path(&input.provider_id, "/models")?;
        call(
            self,
            Method::Put,
            &path,
            Some(input),
            CallOptions::default(),
        )
    }

    fn add_provider_model(
        &self,
        provider_id: &str,
        model: &AddModelDetails,
    ) -> Result<ProviderConfigResponse, ClientError> {
        require(&model.id, "A model id")?;
        let path = provider_path(provider_id, "/models")?;
        call(
            self,
            Method::Post,
            &path,
            Some(model),
            CallOptions::default().no_retry(),
        )
    }

    fn provider_login(&self, input: &LoginInput) -> Result<LoginResponse, ClientError> {
        let path = provider_path(&input.provider_id, "/login")?;
        call(
            self,
            Method::Post,
            &path,
            Some(input),
            CallOptions::timeout(LOGIN_TIMEOUT).no_retry(),
        )
    }

    fn provider_login_status(
        &self,
        provider_id: &str,
        login_id: &str,
    ) -> Result<LoginResponse, ClientError> {
        let path = login_path(provider_id, login_id, "")?;
        call(
            self,
            Method::Get,
            &path,
            NO_BODY,
            CallOptions::timeout(DEFAULT_TIMEOUT),
        )
    }

    fn provider_login_respond(
        &self,
        provider_id: &str,
        login_id: &str,
        value: &str,
    ) -> Result<LoginResponse, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            value: &'a str,
        }
        let path = login_path(provider_id, login_id, "/respond")?;
        call(
            self,
            Method::Post,
            &path,
            Some(&Body { value }),
            CallOptions::default().no_retry(),
        )
    }

    fn provider_logout(&self, provider_id: &str) -> Result<ProviderStatus, ClientError> {
        let path = provider_path(provider_id, "/logout")?;
        call(
            self,
            Method::Post,
            &path,
            NO_BODY,
            CallOptions::default().no_retry(),
        )
    }

    fn sandbox_status(&self) -> Result<SandboxStatus, ClientError> {
        call(
            self,
            Method::Get,
            "/api/pi/sandbox",
            NO_BODY,
            CallOptions::default(),
        )
    }

    fn sandbox_recheck(&self) -> Result<SandboxStatus, ClientError> {
        call(
            self,
            Method::Post,
            "/api/pi/sandbox/recheck",
            NO_BODY,
            CallOptions::default().no_retry(),
        )
    }

    fn sandbox_projects(&self) -> Result<ProjectSandboxList, ClientError> {
        call(
            self,
            Method::Get,
            "/api/pi/sandbox/projects",
            NO_BODY,
            CallOptions::default(),
        )
    }

    fn sandbox_defaults(&self) -> Result<SandboxDefaults, ClientError> {
        #[derive(serde::Deserialize)]
        struct Wrapped {
            defaults: SandboxDefaults,
        }
        let wrapped: Wrapped = call(
            self,
            Method::Get,
            "/api/pi/sandbox/defaults",
            NO_BODY,
            CallOptions::default(),
        )?;
        Ok(wrapped.defaults)
    }

    fn set_sandbox_defaults(
        &self,
        update: &SandboxDefaultsUpdate,
    ) -> Result<SandboxDefaultsSaved, ClientError> {
        call(
            self,
            Method::Put,
            "/api/pi/sandbox/defaults",
            Some(update),
            CallOptions::timeout(SANDBOX_START_TIMEOUT).no_retry(),
        )
    }

    fn set_project_sandbox(
        &self,
        project_id: &str,
        update: &ProjectSandboxUpdate,
    ) -> Result<ProjectSandboxState, ClientError> {
        #[derive(serde::Deserialize)]
        struct Wrapped {
            project: ProjectSandboxState,
        }
        require(project_id, "A project id")?;
        let path = format!("/api/pi/sandbox/projects/{}", encode_component(project_id));
        let wrapped: Wrapped = call(
            self,
            Method::Put,
            &path,
            Some(update),
            CallOptions::timeout(SANDBOX_START_TIMEOUT).no_retry(),
        )?;
        Ok(wrapped.project)
    }

    fn sandbox_profile(&self) -> Result<Option<SandboxProfile>, ClientError> {
        let r: ProfileResponse = call(
            self,
            Method::Get,
            "/api/pi/sandbox/profile",
            NO_BODY,
            CallOptions::default(),
        )?;
        Ok(r.profile)
    }

    fn save_sandbox_profile(&self, content: &str) -> Result<Option<SandboxProfile>, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            content: &'a str,
        }
        let r: ProfileResponse = call(
            self,
            Method::Put,
            "/api/pi/sandbox/profile",
            Some(&Body { content }),
            CallOptions::default().no_retry(),
        )?;
        Ok(r.profile)
    }

    fn reset_sandbox_profile(&self) -> Result<Option<SandboxProfile>, ClientError> {
        let r: ProfileResponse = call(
            self,
            Method::Delete,
            "/api/pi/sandbox/profile",
            NO_BODY,
            CallOptions::default().no_retry(),
        )?;
        Ok(r.profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_checks_fail_before_sending() {
        // Port 1 is never listened on; every case must fail before connecting.
        let client = HttpClient::new("http://127.0.0.1:1", None);
        let invalid = |r: Result<(), ClientError>| matches!(r, Err(ClientError::Invalid(_)));
        assert!(invalid(client.provider_status(" ").map(|_| ())));
        assert!(invalid(client.provider_login_status("p", "").map(|_| ())));
        assert!(invalid(client.provider_logout("").map(|_| ())));
        assert!(invalid(
            client
                .add_provider_model("p", &AddModelDetails::default())
                .map(|_| ())
        ));
        assert!(invalid(
            client
                .set_project_sandbox("", &ProjectSandboxUpdate::default())
                .map(|_| ())
        ));
        let bad = DefaultsUpdate {
            default_retry_limit: Some(Some(99)),
            ..Default::default()
        };
        assert!(invalid(client.set_defaults(&bad).map(|_| ())));
    }
}
