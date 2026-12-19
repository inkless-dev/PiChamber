//! Providers page data: the `/api/pi/providers/*` wire types beyond the list
//! pc-client already has, the OAuth/API-key login flow as a UI-free state
//! machine, and the Add model form rules.
//!
//! React sources: `PiProvider*` types in `packages/ui/src/lib/pi/protocol.ts`;
//! the login effects in `components/sections/providers/useProvidersPageState.ts`;
//! `ProviderLoginFlow.tsx`; `add-provider-model.ts` and its test;
//! `providerModelHelpers.ts`. Server shapes: `projectProvider*` in
//! `web/server/lib/pi/routes.js`.
//!
//! API keys are secrets: [`LoginInput`] redacts its key in `Debug`, and
//! nothing here stores one.

use std::collections::BTreeMap;
use std::fmt;

use pc_protocol::{ErrorCode, PiError, Provider};
use serde::{Deserialize, Serialize};

// --- wire types ---------------------------------------------------------------

/// `GET /api/pi/providers/:id/status` and the `logout` answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub provider_id: String,
    pub authenticated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PiError>,
}

/// One model of a custom provider (`PiModel & PiProviderAddModelDetails`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelConfig {
    pub id: String,
    #[serde(default)]
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_thinking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    /// A `null` entry hides that level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level_map: Option<BTreeMap<String, Option<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

/// `PiProviderModelsConfig`. `api` is one of `openai-completions`,
/// `openai-responses`, `anthropic-messages`, `google-generative-ai`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelsConfig {
    pub provider_id: String,
    pub label: String,
    pub base_url: String,
    pub api: String,
    pub models: Vec<ProviderModelConfig>,
}

/// `GET /api/pi/providers/:id/config` and the models writes. `config: null`
/// is a provider with no custom config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfigResponse {
    pub config: Option<ProviderModelsConfig>,
    /// The file is saved but active Pi runtimes await an idle edge: do not
    /// submit an API key until they are idle.
    #[serde(default)]
    pub deferred: bool,
}

/// `PUT /api/pi/providers/:id/models` body (`PiProviderSetModelsInput`).
/// `providerId` in the body is replaced by the path's on the server.
#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelsInput {
    pub provider_id: String,
    pub label: String,
    pub base_url: String,
    pub api: String,
    pub models: Vec<ProviderModelConfig>,
    /// A non-secret `models.json` reference such as `{env:API_KEY}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_reference: Option<String>,
    /// Write-only; values are never returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

impl fmt::Debug for SetModelsInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetModelsInput")
            .field("provider_id", &self.provider_id)
            .field("base_url", &self.base_url)
            .field("models", &self.models.len())
            .field(
                "headers",
                &self.headers.as_ref().map(|h| h.keys().collect::<Vec<_>>()),
            )
            .finish_non_exhaustive()
    }
}

/// `POST /api/pi/providers/:id/models` body: one model appended
/// (`PiProviderAddModelDetails`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddModelDetails {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level_map: Option<BTreeMap<String, Option<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

/// `POST /api/pi/providers/:id/login` body (`PiProviderLoginInput`).
#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginInput {
    #[serde(skip)]
    pub provider_id: String,
    /// `api_key` or `oauth`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Submitted once; the server writes it through Pi's credential runtime
    /// and never returns it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

impl LoginInput {
    pub fn oauth(provider_id: &str) -> Self {
        Self {
            provider_id: provider_id.to_owned(),
            kind: "oauth".into(),
            api_key: None,
        }
    }

    /// The key is trimmed, as `startLogin` does.
    pub fn api_key(provider_id: &str, key: &str) -> Self {
        Self {
            provider_id: provider_id.to_owned(),
            kind: "api_key".into(),
            api_key: Some(key.trim().to_owned()),
        }
    }
}

impl fmt::Debug for LoginInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginInput")
            .field("provider_id", &self.provider_id)
            .field("kind", &self.kind)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// `PiProviderLoginState.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoginPhase {
    Pending,
    Complete,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `PiProviderLoginState.prompt`: `text`, `secret`, `select` or `manual_code`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginPrompt {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<PromptOption>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthUrl {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_seconds: Option<f64>,
}

/// `PiProviderLoginState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginState {
    pub id: String,
    pub provider_id: String,
    pub state: LoginPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<LoginPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_url: Option<AuthUrl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_code: Option<DeviceCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PiError>,
}

/// `{ login }`, the answer of the login routes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginResponse {
    pub login: LoginState,
}

/// `POST /api/pi/providers/refresh` and `GET /api/pi/providers` answers.
pub type ProviderList = pc_protocol::rest::ProviderListResponse;

// --- the login flow -----------------------------------------------------------

/// How often a pending login is polled (`useProvidersPageState`).
pub const LOGIN_POLL_INTERVAL_MS: u64 = 1_000;

fn failed_login(provider_id: &str, id: &str) -> LoginState {
    LoginState {
        id: id.to_owned(),
        provider_id: provider_id.to_owned(),
        state: LoginPhase::Failed,
        prompt: None,
        auth_url: None,
        device_code: None,
        error: Some(PiError {
            code: ErrorCode::ProviderAuthRequired,
            message: None,
            reason: None,
            messages: None,
        }),
    }
}

/// What the caller must do after feeding the flow a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginEffect {
    None,
    /// The login completed: reload the provider list (`refresh()`).
    RefreshProviders,
}

/// The sign-in state of one Providers page: the current login, the prompt
/// text and the busy flag. UI-free; the caller runs each request on a worker
/// and feeds the result back.
///
/// Ordering: one request at a time (`busy`); a poll runs only while the login
/// is `pending`, every [`LOGIN_POLL_INTERVAL_MS`], and its result is dropped
/// if the login it polled is no longer the current one.
#[derive(Debug, Clone, Default)]
pub struct LoginFlow {
    login: Option<LoginState>,
    prompt_value: String,
    busy: bool,
}

impl LoginFlow {
    pub fn login(&self) -> Option<&LoginState> {
        self.login.as_ref()
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn prompt_value(&self) -> &str {
        &self.prompt_value
    }

    /// The prompt's text field changed.
    pub fn set_prompt_value(&mut self, value: &str) {
        self.prompt_value = value.to_owned();
    }

    /// Whether Start may run: not busy, and for `api_key` a non-empty key.
    pub fn can_start(&self, input: &LoginInput) -> bool {
        !self.busy
            && (input.kind != "api_key" || input.api_key.as_deref().is_some_and(|k| !k.is_empty()))
    }

    /// Marks a start request as sent; `false` when it must not run.
    pub fn begin_start(&mut self, input: &LoginInput) -> bool {
        if !self.can_start(input) {
            return false;
        }
        self.busy = true;
        true
    }

    /// The login request answered (or failed). A failure shows
    /// `PROVIDER_AUTH_REQUIRED` with no login id.
    pub fn finish_start(
        &mut self,
        provider_id: &str,
        result: Result<LoginResponse, ()>,
    ) -> LoginEffect {
        self.busy = false;
        self.prompt_value.clear();
        match result {
            Ok(response) => self.adopt(response.login),
            Err(()) => {
                self.login = Some(failed_login(provider_id, ""));
                LoginEffect::None
            }
        }
    }

    /// A custom provider's key submission after its config saved: shows the
    /// answer like `startLogin` does, without touching the busy flag.
    pub fn adopt_login(&mut self, login: LoginState) -> LoginEffect {
        self.adopt(login)
    }

    fn adopt(&mut self, login: LoginState) -> LoginEffect {
        let complete = login.state == LoginPhase::Complete;
        self.login = Some(login);
        if complete {
            LoginEffect::RefreshProviders
        } else {
            LoginEffect::None
        }
    }

    /// Whether a poll is due: the login is pending and nothing else runs.
    /// `(provider_id, login_id)` is what to poll.
    pub fn poll_target(&self) -> Option<(&str, &str)> {
        self.login
            .as_ref()
            .filter(|l| l.state == LoginPhase::Pending && !l.id.is_empty())
            .map(|l| (l.provider_id.as_str(), l.id.as_str()))
    }

    /// A poll answered. Stale when the current login is not the polled one.
    pub fn finish_poll(
        &mut self,
        polled: (&str, &str),
        result: Result<LoginResponse, ()>,
    ) -> LoginEffect {
        let current = self
            .login
            .as_ref()
            .map(|l| (l.provider_id.as_str(), l.id.as_str()));
        if current != Some(polled) {
            return LoginEffect::None;
        }
        match result {
            Ok(response) => self.adopt(response.login),
            Err(()) => {
                if let Some(login) = self.login.as_mut() {
                    *login = failed_login(&login.provider_id.clone(), &login.id.clone());
                }
                LoginEffect::None
            }
        }
    }

    /// Whether Continue may send the prompt: a prompt exists, the value is not
    /// empty and nothing else runs.
    pub fn can_submit_prompt(&self) -> bool {
        !self.busy
            && !self.prompt_value.is_empty()
            && self.login.as_ref().is_some_and(|l| l.prompt.is_some())
    }

    /// `(provider_id, login_id, value)` to send, marking the flow busy.
    pub fn begin_respond(&mut self) -> Option<(String, String, String)> {
        if !self.can_submit_prompt() {
            return None;
        }
        let login = self.login.as_ref()?;
        self.busy = true;
        Some((
            login.provider_id.clone(),
            login.id.clone(),
            self.prompt_value.clone(),
        ))
    }

    /// The respond request answered. On failure the browser callback may have
    /// settled the login first: the caller then reads its status and feeds it
    /// to [`finish_respond_fallback`](Self::finish_respond_fallback); only
    /// `Err` from that read marks the login failed.
    pub fn finish_respond(&mut self, result: Result<LoginResponse, ()>) -> RespondNext {
        match result {
            Ok(response) => {
                self.busy = false;
                self.prompt_value.clear();
                RespondNext::Done(self.adopt(response.login))
            }
            Err(()) => RespondNext::ReadStatus,
        }
    }

    /// The status read that follows a failed respond.
    pub fn finish_respond_fallback(&mut self, result: Result<LoginResponse, ()>) -> LoginEffect {
        self.busy = false;
        match result {
            Ok(response) => self.adopt(response.login),
            Err(()) => {
                if let Some(login) = self.login.as_mut() {
                    login.state = LoginPhase::Failed;
                    login.error = Some(PiError {
                        code: ErrorCode::ProviderAuthRequired,
                        message: None,
                        reason: None,
                        messages: None,
                    });
                }
                LoginEffect::None
            }
        }
    }

    /// Logout began; `false` while another request runs.
    pub fn begin_logout(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.busy = true;
        true
    }

    /// Logout answered: success clears the login; the caller refreshes the
    /// provider list either way it succeeded.
    pub fn finish_logout(&mut self, ok: bool) -> LoginEffect {
        self.busy = false;
        if ok {
            self.login = None;
            LoginEffect::RefreshProviders
        } else {
            LoginEffect::None
        }
    }

    /// A completed login disappears once the refreshed list shows the
    /// provider authenticated.
    pub fn reconcile_providers(&mut self, providers: &[Provider]) {
        let Some(login) = &self.login else {
            return;
        };
        if login.state != LoginPhase::Complete {
            return;
        }
        if providers
            .iter()
            .any(|p| p.id == login.provider_id && p.authenticated)
        {
            self.login = None;
        }
    }

    /// The login belongs to a provider the page no longer shows.
    pub fn clear(&mut self) {
        self.login = None;
        self.prompt_value.clear();
    }
}

/// What follows a respond request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RespondNext {
    Done(LoginEffect),
    /// Read `GET .../login/:loginId` and call `finish_respond_fallback`.
    ReadStatus,
}

/// `parseHttpUrl`: an `http(s)` URL, else `None`.
pub fn is_http_url(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && lower.len() > lower.find("://").map_or(0, |i| i + 3)
}

/// `ProviderBrowserSignIn`: the pasted text is an address that does not start
/// with the redirect URI the prompt announced.
pub fn is_wrong_redirect(prompt: &LoginPrompt, pasted: &str) -> bool {
    let Some(redirect) = prompt.placeholder.as_deref().filter(|p| is_http_url(p)) else {
        return false;
    };
    let trimmed = pasted.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !trimmed.starts_with(redirect)
}

/// `sortProviders`: authenticated first, then by label, case-insensitively.
pub fn sort_providers(providers: &[Provider]) -> Vec<Provider> {
    let mut sorted = providers.to_vec();
    sorted.sort_by(|a, b| {
        b.authenticated
            .cmp(&a.authenticated)
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });
    sorted
}

// --- Add model form -------------------------------------------------------------

pub const DEFAULT_CONTEXT_WINDOW: u64 = 128_000;
pub const DEFAULT_MAX_TOKENS: u64 = 16_384;
const THINKING_LEVEL_KEYS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Default)]
pub struct AddModelForm {
    pub model_id: String,
    pub display_name: String,
    pub context_window_text: String,
    pub max_tokens_text: String,
    pub input_text: bool,
    pub input_image: bool,
    pub supports_thinking: bool,
    pub thinking_level_map_text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddModelErrors {
    pub model_id: Option<String>,
    pub display_name: Option<String>,
    pub context_window: Option<String>,
    pub max_tokens: Option<String>,
    pub thinking_level_map: Option<String>,
}

impl AddModelErrors {
    pub fn is_empty(&self) -> bool {
        *self == AddModelErrors::default()
    }
}

fn positive_integer(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
}

/// `isInsideThinkingLevelQuote`: the text ends inside an open quote.
pub fn is_inside_thinking_level_quote(value: &str) -> bool {
    let (mut quoted, mut escaped) = (false, false);
    for c in value.chars() {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        }
    }
    quoted
}

/// `parseThinkingLevelEntries`: entries split on `,` and newlines outside quotes.
pub fn parse_thinking_level_entries(value: &str) -> Vec<String> {
    let mut entries = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in value.chars() {
        if escaped {
            escaped = false;
            current.push(c);
            continue;
        }
        if quoted && c == '\\' {
            escaped = true;
            current.push(c);
            continue;
        }
        if c == '"' {
            quoted = !quoted;
            current.push(c);
            continue;
        }
        if !quoted && (c == ',' || c == '\n') {
            let entry = current.trim();
            if !entry.is_empty() {
                entries.push(entry.to_owned());
            }
            current.clear();
            continue;
        }
        current.push(c);
    }
    let last = current.trim();
    if !last.is_empty() {
        entries.push(last.to_owned());
    }
    entries
}

type ThinkingMap = BTreeMap<String, Option<String>>;

/// `validateThinkingMapText`: `Ok(None)` for empty text.
pub fn validate_thinking_map_text(value: &str) -> Result<Option<ThinkingMap>, String> {
    let entries = parse_thinking_level_entries(value);
    if entries.is_empty() {
        return Ok(None);
    }
    let mut result = ThinkingMap::new();
    for entry in entries {
        let separator = entry.find('=');
        let explicit = separator
            .map(|i| entry[..i].trim().to_owned())
            .filter(|k| !k.is_empty());
        let key = match &explicit {
            Some(k) => THINKING_LEVEL_KEYS.iter().find(|c| **c == k),
            None => THINKING_LEVEL_KEYS
                .iter()
                .find(|c| entry == **c || entry.starts_with(&format!("{c}-"))),
        };
        let Some(key) = key else {
            return Err(
                "Use off, minimal, low, medium, high, xhigh, or max, optionally as key=value"
                    .into(),
            );
        };
        if result.contains_key(*key) {
            return Err(format!("Only one {key} value is allowed"));
        }
        let mapped = if let Some(i) = separator {
            let encoded = entry[i + 1..].trim();
            if encoded.is_empty() {
                return Err("Thinking values cannot be empty".into());
            }
            if encoded == "null" {
                None
            } else if encoded.starts_with('"') {
                match serde_json::from_str::<serde_json::Value>(encoded) {
                    Ok(serde_json::Value::String(s)) => Some(s),
                    _ => return Err("Quoted thinking values must be valid strings".into()),
                }
            } else {
                Some(encoded.to_owned())
            }
        } else {
            Some(entry.clone())
        };
        if mapped.as_ref().is_some_and(|m| m.chars().count() > 512) {
            return Err("Thinking values must be 512 characters or fewer".into());
        }
        result.insert((*key).to_owned(), mapped);
    }
    Ok(Some(result))
}

/// `validateAddProviderModel`.
pub fn validate_add_model(form: &AddModelForm) -> Result<AddModelDetails, AddModelErrors> {
    let id = form.model_id.trim();
    let name = form.display_name.trim();
    let context_window = positive_integer(&form.context_window_text);
    let max_tokens = positive_integer(&form.max_tokens_text);
    let thinking = validate_thinking_map_text(&form.thinking_level_map_text);
    let mut errors = AddModelErrors::default();
    if id.is_empty() {
        errors.model_id = Some("Required".into());
    } else if id.chars().count() > 512 {
        errors.model_id = Some("Use 512 characters or fewer".into());
    }
    if name.chars().count() > 512 {
        errors.display_name = Some("Use 512 characters or fewer".into());
    }
    if !form.context_window_text.trim().is_empty() && context_window.is_none() {
        errors.context_window = Some("Enter a positive whole number".into());
    }
    if !form.max_tokens_text.trim().is_empty() && max_tokens.is_none() {
        errors.max_tokens = Some("Enter a positive whole number".into());
    }
    match &thinking {
        Err(message) => errors.thinking_level_map = Some(message.clone()),
        Ok(Some(_)) if !form.supports_thinking => {
            errors.thinking_level_map =
                Some("Enable Supports thinking to add thinking levels".into());
        }
        Ok(_) => {}
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut modalities = Vec::new();
    if form.input_text {
        modalities.push("text".to_owned());
    }
    if form.input_image {
        modalities.push("image".to_owned());
    }
    Ok(AddModelDetails {
        id: id.to_owned(),
        name: (!name.is_empty()).then(|| name.to_owned()),
        reasoning: form.supports_thinking.then_some(true),
        thinking_level_map: thinking.ok().flatten(),
        input: (!modalities.is_empty()).then_some(modalities),
        context_window,
        max_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(state: LoginPhase, id: &str) -> LoginState {
        LoginState {
            id: id.into(),
            provider_id: "anthropic".into(),
            state,
            prompt: None,
            auth_url: None,
            device_code: None,
            error: None,
        }
    }

    fn ok(state: LoginPhase, id: &str) -> Result<LoginResponse, ()> {
        Ok(LoginResponse {
            login: login(state, id),
        })
    }

    // --- the login flow ------------------------------------------------------

    #[test]
    fn api_key_login_needs_a_key_and_is_serialised() {
        let mut flow = LoginFlow::default();
        let blank = LoginInput::api_key("p", "   ");
        assert!(!flow.begin_start(&blank));
        let input = LoginInput::api_key("p", " sk-1 ");
        assert!(flow.begin_start(&input));
        assert!(flow.is_busy());
        assert!(!flow.begin_start(&input), "one request at a time");
        let effect = flow.finish_start("p", ok(LoginPhase::Complete, "l1"));
        assert_eq!(effect, LoginEffect::RefreshProviders);
        assert!(!flow.is_busy());
        assert_eq!(
            serde_json::to_value(&input).unwrap(),
            serde_json::json!({"type":"api_key","apiKey":"sk-1"})
        );
        assert!(!format!("{input:?}").contains("sk-1"));
    }

    #[test]
    fn a_failed_start_shows_provider_auth_required() {
        let mut flow = LoginFlow::default();
        flow.begin_start(&LoginInput::oauth("p"));
        flow.finish_start("p", Err(()));
        let login = flow.login().unwrap();
        assert_eq!(login.state, LoginPhase::Failed);
        assert_eq!(login.id, "");
        assert_eq!(
            login.error.as_ref().unwrap().code,
            ErrorCode::ProviderAuthRequired
        );
        assert!(flow.poll_target().is_none());
    }

    #[test]
    fn only_a_pending_login_is_polled_and_stale_polls_are_dropped() {
        let mut flow = LoginFlow::default();
        flow.begin_start(&LoginInput::oauth("anthropic"));
        flow.finish_start("anthropic", ok(LoginPhase::Pending, "l1"));
        assert_eq!(flow.poll_target(), Some(("anthropic", "l1")));
        // A newer login replaced it; the old poll's answer is ignored.
        flow.finish_start("anthropic", ok(LoginPhase::Pending, "l2"));
        let effect = flow.finish_poll(("anthropic", "l1"), ok(LoginPhase::Complete, "l1"));
        assert_eq!(effect, LoginEffect::None);
        assert_eq!(flow.login().unwrap().id, "l2");
        let effect = flow.finish_poll(("anthropic", "l2"), ok(LoginPhase::Complete, "l2"));
        assert_eq!(effect, LoginEffect::RefreshProviders);
        assert!(flow.poll_target().is_none());
    }

    #[test]
    fn a_failed_poll_fails_the_login_with_auth_required() {
        let mut flow = LoginFlow::default();
        flow.finish_start("anthropic", ok(LoginPhase::Pending, "l1"));
        flow.finish_poll(("anthropic", "l1"), Err(()));
        let login = flow.login().unwrap();
        assert_eq!((login.state, login.id.as_str()), (LoginPhase::Failed, "l1"));
        assert_eq!(
            login.error.as_ref().unwrap().code,
            ErrorCode::ProviderAuthRequired
        );
    }

    #[test]
    fn responding_to_a_prompt_reads_the_status_when_the_respond_fails() {
        let mut flow = LoginFlow::default();
        let mut pending = login(LoginPhase::Pending, "l1");
        pending.prompt = Some(LoginPrompt {
            kind: "manual_code".into(),
            message: None,
            placeholder: Some("http://localhost:1455/cb".into()),
            options: None,
        });
        flow.adopt_login(pending);
        assert!(flow.begin_respond().is_none(), "empty value");
        flow.set_prompt_value("http://localhost:1455/cb?code=x");
        let (provider, id, value) = flow.begin_respond().unwrap();
        assert_eq!((provider.as_str(), id.as_str()), ("anthropic", "l1"));
        assert!(value.ends_with("code=x"));
        assert!(flow.begin_respond().is_none(), "busy");
        // The respond failed; the callback already completed the login.
        assert_eq!(flow.finish_respond(Err(())), RespondNext::ReadStatus);
        assert!(flow.is_busy());
        let effect = flow.finish_respond_fallback(ok(LoginPhase::Complete, "l1"));
        assert_eq!(effect, LoginEffect::RefreshProviders);
        assert!(!flow.is_busy());
        // And if the status cannot be read either, the login fails.
        let mut pending = login(LoginPhase::Pending, "l2");
        pending.prompt = Some(LoginPrompt {
            kind: "text".into(),
            message: None,
            placeholder: None,
            options: None,
        });
        flow.adopt_login(pending);
        flow.set_prompt_value("abc");
        flow.begin_respond().unwrap();
        flow.finish_respond(Err(()));
        flow.finish_respond_fallback(Err(()));
        assert_eq!(flow.login().unwrap().state, LoginPhase::Failed);
    }

    #[test]
    fn logout_clears_the_login_only_on_success() {
        let mut flow = LoginFlow::default();
        flow.finish_start("anthropic", ok(LoginPhase::Pending, "l1"));
        assert!(flow.begin_logout());
        assert!(!flow.begin_logout());
        assert_eq!(flow.finish_logout(false), LoginEffect::None);
        assert!(flow.login().is_some());
        flow.begin_logout();
        assert_eq!(flow.finish_logout(true), LoginEffect::RefreshProviders);
        assert!(flow.login().is_none());
    }

    #[test]
    fn a_completed_login_clears_once_the_provider_is_authenticated() {
        let mut flow = LoginFlow::default();
        flow.finish_start("anthropic", ok(LoginPhase::Complete, "l1"));
        let mut provider: Provider = serde_json::from_str(
            r#"{"id":"anthropic","label":"Anthropic","authenticated":false,"models":[]}"#,
        )
        .unwrap();
        flow.reconcile_providers(std::slice::from_ref(&provider));
        assert!(flow.login().is_some());
        provider.authenticated = true;
        flow.reconcile_providers(&[provider]);
        assert!(flow.login().is_none());
    }

    #[test]
    fn redirect_urls_are_checked_against_the_announced_prefix() {
        let prompt = LoginPrompt {
            kind: "manual_code".into(),
            message: None,
            placeholder: Some("http://localhost:1455/auth/callback".into()),
            options: None,
        };
        assert!(!is_wrong_redirect(
            &prompt,
            "http://localhost:1455/auth/callback?code=1"
        ));
        assert!(is_wrong_redirect(&prompt, "https://example.com/?code=1"));
        assert!(!is_wrong_redirect(&prompt, "just-a-code"));
        let no_url = LoginPrompt {
            placeholder: Some("paste code".into()),
            ..prompt
        };
        assert!(!is_wrong_redirect(&no_url, "https://example.com"));
        assert!(is_http_url("https://a.b") && !is_http_url("ftp://a") && !is_http_url("http://"));
    }

    #[test]
    fn providers_sort_authenticated_first_then_label() {
        let make = |id: &str, label: &str, auth: bool| -> Provider {
            serde_json::from_value(
                serde_json::json!({"id":id,"label":label,"authenticated":auth,"models":[]}),
            )
            .unwrap()
        };
        let sorted = sort_providers(&[
            make("c", "Zed", true),
            make("a", "alpha", false),
            make("b", "Beta", true),
        ]);
        let ids: Vec<_> = sorted.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
    }

    // --- add-provider-model.test.ts --------------------------------------------

    fn form(id: &str) -> AddModelForm {
        AddModelForm {
            model_id: id.into(),
            ..AddModelForm::default()
        }
    }

    #[test]
    fn model_id_is_required_and_bounded() {
        assert_eq!(
            validate_add_model(&form("  "))
                .unwrap_err()
                .model_id
                .as_deref(),
            Some("Required")
        );
        let long = "x".repeat(513);
        assert_eq!(
            validate_add_model(&form(&long))
                .unwrap_err()
                .model_id
                .as_deref(),
            Some("Use 512 characters or fewer")
        );
        let details = validate_add_model(&form(" gpt-x ")).unwrap();
        assert_eq!(
            details,
            AddModelDetails {
                id: "gpt-x".into(),
                ..Default::default()
            }
        );
    }

    #[test]
    fn numbers_must_be_positive_whole_numbers() {
        let mut f = form("m");
        f.context_window_text = "1e5".into();
        f.max_tokens_text = "0".into();
        let errors = validate_add_model(&f).unwrap_err();
        assert_eq!(
            errors.context_window.as_deref(),
            Some("Enter a positive whole number")
        );
        assert_eq!(
            errors.max_tokens.as_deref(),
            Some("Enter a positive whole number")
        );
        f.context_window_text = " 200000 ".into();
        f.max_tokens_text = "".into();
        let details = validate_add_model(&f).unwrap();
        assert_eq!(
            (details.context_window, details.max_tokens),
            (Some(200_000), None)
        );
    }

    #[test]
    fn modalities_and_thinking_flags_are_carried() {
        let mut f = form("m");
        f.input_text = true;
        f.input_image = true;
        f.supports_thinking = true;
        f.display_name = " Model ".into();
        let details = validate_add_model(&f).unwrap();
        assert_eq!(
            details.input,
            Some(vec!["text".to_owned(), "image".to_owned()])
        );
        assert_eq!(details.reasoning, Some(true));
        assert_eq!(details.name.as_deref(), Some("Model"));
    }

    #[test]
    fn thinking_levels_need_the_supports_thinking_flag() {
        let mut f = form("m");
        f.thinking_level_map_text = "high".into();
        assert_eq!(
            validate_add_model(&f)
                .unwrap_err()
                .thinking_level_map
                .as_deref(),
            Some("Enable Supports thinking to add thinking levels")
        );
        f.supports_thinking = true;
        let details = validate_add_model(&f).unwrap();
        assert_eq!(
            details.thinking_level_map,
            Some(ThinkingMap::from([(
                "high".to_owned(),
                Some("high".to_owned())
            )]))
        );
    }

    #[test]
    fn thinking_map_text_parses_keys_values_and_quotes() {
        let parsed = validate_thinking_map_text("off=null, low=\"a,b\"\nhigh-effort, xhigh=max-v")
            .unwrap()
            .unwrap();
        assert_eq!(parsed["off"], None);
        assert_eq!(parsed["low"].as_deref(), Some("a,b"));
        assert_eq!(parsed["high"].as_deref(), Some("high-effort"));
        assert_eq!(parsed["xhigh"].as_deref(), Some("max-v"));
        assert_eq!(validate_thinking_map_text("  ").unwrap(), None);
        assert!(
            validate_thinking_map_text("bogus")
                .unwrap_err()
                .starts_with("Use off, minimal")
        );
        assert_eq!(
            validate_thinking_map_text("low, low=x").unwrap_err(),
            "Only one low value is allowed"
        );
        assert_eq!(
            validate_thinking_map_text("low=").unwrap_err(),
            "Thinking values cannot be empty"
        );
        assert_eq!(
            validate_thinking_map_text("low=\"oops").unwrap_err(),
            "Quoted thinking values must be valid strings"
        );
        let long = format!("low={}", "x".repeat(513));
        assert_eq!(
            validate_thinking_map_text(&long).unwrap_err(),
            "Thinking values must be 512 characters or fewer"
        );
    }

    #[test]
    fn quote_state_helpers() {
        assert!(is_inside_thinking_level_quote("low=\"a"));
        assert!(!is_inside_thinking_level_quote("low=\"a\""));
        assert!(!is_inside_thinking_level_quote("low=\"a\\\"b\""));
        assert!(is_inside_thinking_level_quote("low=\"a\\\"b"));
        assert_eq!(
            parse_thinking_level_entries("a, \"b,c\"\n\nd"),
            vec!["a", "\"b,c\"", "d"]
        );
    }

    #[test]
    fn config_responses_decode() {
        let response: ProviderConfigResponse = serde_json::from_str(
            r#"{"config":{"providerId":"p","label":"P","baseUrl":"http://x","api":"openai-completions",
               "models":[{"id":"m","providerId":"p","supportsThinking":true,"thinkingLevelMap":{"off":null,"low":"l"},
               "contextWindow":1000}]},"deferred":true}"#,
        )
        .unwrap();
        assert!(response.deferred);
        let model = &response.config.unwrap().models[0];
        assert!(model.supports_thinking);
        assert_eq!(model.thinking_level_map.as_ref().unwrap()["off"], None);
        let empty: ProviderConfigResponse = serde_json::from_str(r#"{"config":null}"#).unwrap();
        assert!(empty.config.is_none() && !empty.deferred);
    }
}
