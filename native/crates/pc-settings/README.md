# pc-settings

The non-UI half of the native settings pages (PLAN N2.11): the settings
document and its typed sections, React's normalisation, the shortcut rules,
the Providers login flow, project sandbox drafts, blocking typed routes on
`pc_client::HttpClient`, and `SettingsModel`, the loaded document with
optimistic edits and serialised writes. No UI framework, no timers, no
threads; the views run the calls on `pc_client::Workers`, own the timers, and
feed results back.

## What it mirrors

| Module | Source (under `packages/`) |
|---|---|
| `fields.rs` | `web/server/lib/pi/ui-settings-store.js` (allowlists), `ui/src/lib/persistence/settingsSanitizers.ts` + `settingsFieldSanitizers.ts` (`sanitizeWebSettings`), `sidebarViewMode.ts`, `wallpaper.ts`, `fontOptions.ts`, `terminalShell.ts`, `messageQueueStore.ts` |
| `model.rs` | `useUIStore.ts` defaults and setter clamps, `PiChamberVisualSettings.tsx`, `NotificationSettings.tsx`, `SessionRetentionSettings.tsx`, `GitSettings.tsx`, `CommandTriggersSettings.tsx` + `lib/pi/command-triggers.ts`, `useProjectsStore.ts`, `lib/projectId.ts` |
| `shortcuts.rs` | `lib/shortcuts.ts`, `KeyboardShortcutsSettings.tsx` |
| `defaults.rs` | `PiSettingsSnapshot` in `lib/pi/protocol.ts`, `web/server/lib/pi/settings-store.js`, `DefaultsSettings.tsx` |
| `providers.rs` | `PiProvider*` in `protocol.ts`, `useProvidersPageState.ts`, `ProviderLoginFlow.tsx`, `add-provider-model.ts`, `providerModelHelpers.ts`, `projectProvider*` in `routes.js` |
| `sandbox.rs` | `PiSandbox*` in `protocol.ts`, `projects/projectSandboxDraft.ts`, `sandboxLimits.ts`, `web/server/lib/pi/sandbox/sandbox-routes.js` |
| `api.rs` | `PiClient` in `lib/pi/client.ts`, routes in `web/server/lib/pi/routes.js` and `sandbox-routes.js` |
| `store.rs` | `lib/persistence.ts` (`updateDesktopSettings`, `syncDesktopSettings`, `refreshDesktopSettings`), `persistence/settingsSaveState.ts`; invariants from `.agents/skills/sync-state-invariants` |

Ported tests: `shortcuts.test.ts`, `sessionRetentionSettings.test.ts`,
`sidebarViewModeSettings.test.ts`, `add-provider-model.test.ts`, the
sandbox draft cases of `projectSandboxDraft.test.ts`, and the sanitiser,
clamp, retired-key, update-channel, hidden-model-cap and write-ordering cases
of `persistence.test.ts` and `useProjectsStore.test.ts` that do not need
React or zustand. `tests/http.rs` runs `SettingsApi` and `SettingsModel`
against a scripted local server.

## Endpoints

Auth is the bearer token `HttpClient` already holds. Errors are
`ClientError::Server { status, code, message, reason, messages }`;
`ui-settings` errors are `{ "error": "text" }`, daemon-backed routes
`{ "error": { code, ... } }`.

| Method and path | Body / query | Response (`pc_settings` type) | Rust method |
|---|---|---|---|
| GET `/api/pi/ui-settings` | | the whole record (`UiSettings`) | `HttpClient::ui_settings` (pc-client) |
| PUT `/api/pi/ui-settings` | patch of changed keys; 400 `Invalid UI settings` | the full merged record | `HttpClient::put_ui_settings` (pc-client), driven by `SettingsModel` |
| GET `/api/pi/providers` | | `ProviderListResponse` | `HttpClient::providers` (pc-client) |
| GET `/api/pi/settings` | | `{ pi: { global, project }, pichamber }` (`PiSettingsSnapshot`) | `pi_settings` |
| PUT `/api/pi/settings/pi` | `{ scope, defaultModel?, defaultThinking?, trust?, directory? }` (`null` clears) | `{ pi, deferred? }` (`PiSettingsUpdated`) | `set_pi_settings` |
| PUT `/api/pi/settings/defaults` | `DefaultsUpdate` (absent = keep, `null` = clear) | `{ pichamber }` (`DefaultsSaved`) | `set_defaults` |
| GET `/api/pi/themes` | | `{ themes: [..] }` (`CustomThemes`) | `custom_themes` |
| POST `/api/pi/providers/refresh` | `{ directory? }` | `ProviderList` | `refresh_providers` |
| GET `/api/pi/providers/:id/status` | | `{ providerId, authenticated, error? }` | `provider_status` |
| GET `/api/pi/providers/:id/config` | | `{ config: ProviderModelsConfig \| null, deferred? }` | `provider_config` |
| PUT `/api/pi/providers/:id/models` | `SetModelsInput` | `ProviderConfigResponse` | `set_provider_models` |
| POST `/api/pi/providers/:id/models` | `AddModelDetails` (201) | `ProviderConfigResponse` | `add_provider_model` |
| POST `/api/pi/providers/:id/login` | `{ type: "api_key" \| "oauth", apiKey? }` (202) | `{ login: LoginState }` | `provider_login` |
| GET `/api/pi/providers/:id/login/:loginId` | | `{ login }` | `provider_login_status` |
| POST `/api/pi/providers/:id/login/:loginId/respond` | `{ value }` | `{ login }` | `provider_login_respond` |
| POST `/api/pi/providers/:id/logout` | | `{ providerId, authenticated }` | `provider_logout` |
| GET `/api/pi/sandbox` | | `{ launchers }` | `sandbox_status` |
| POST `/api/pi/sandbox/recheck` | | `{ launchers }` | `sandbox_recheck` |
| GET `/api/pi/sandbox/projects` | | `{ projects }` | `sandbox_projects` |
| GET `/api/pi/sandbox/defaults` | | `{ defaults }` (unwrapped) | `sandbox_defaults` |
| PUT `/api/pi/sandbox/defaults` | `{ mode?, allowHosts?, acceptedLimits? }` | `{ defaults, projects }` | `set_sandbox_defaults` |
| PUT `/api/pi/sandbox/projects/:projectId` | `{ mode?, allowHosts?, allowLocalPorts?, extraFolders? }` | `{ project }` (unwrapped) | `set_project_sandbox` |
| GET `/api/pi/sandbox/profile` | | `{ profile: SandboxProfile \| null }` (unwrapped) | `sandbox_profile` |
| PUT `/api/pi/sandbox/profile` | `{ content }`; 400 `INVALID_SANDBOX_PROFILE` + `messages` | `{ profile }` | `save_sandbox_profile` |
| DELETE `/api/pi/sandbox/profile` | | `{ profile }` | `reset_sandbox_profile` |

Sandbox errors: 400 `INVALID_SANDBOX_SETTING` / `INVALID_SANDBOX_PROFILE`
(with `reason` / `messages`), 404 `PROJECT_NOT_FOUND`, 500
`SANDBOX_REQUEST_FAILED`. Provider routes answer 400 `INVALID_ARGUMENT`,
daemon failures through the usual error envelope.

Retry policy: reads and idempotent merges keep `HttpClient`'s one transient
retry. Login, respond, logout, add model, refresh and every sandbox write
never retry; a credential or a created thing must not be replayed.

## Settings keys

The server stores only the allowlist in `fields.rs` (`PORTABLE_FIELDS` travel
with `settings.json`; `LOCAL_FIELDS` stay on one host). `SettingsDoc` keeps
every key it was sent and a `Patch` names only the keys it changes, so keys
this client does not know (a newer server's or web UI's) are never dropped:
the server merges per key. `projects[*]` keeps unknown per-project keys
(`sandbox`, `defaultModel`) in `Project::extra` and writes them back; the
server itself carries `sandbox` by project id and ignores any value sent.

## Parity notes and intentional differences

- **No rollback in React; here there is.** React shows an error indicator and
  leaves the optimistic value. `SettingsModel` rolls a key back to its shadow
  only on a definitive rejection (server error or client refusal) and only if
  no newer write of the key is pending and no authoritative read arrived since
  the send. A timeout, network failure or undecodable answer is an unknown
  outcome: values stay, `needs_reload()` is set, and the error indicator shows.
- **Writes are serialised.** React lets debounced flushes overlap; here one
  PUT is in flight at a time and later edits follow in order.
- **No-op suppression** matches React: keys equal to the last authoritative
  image are dropped before sending; an unloaded model waits up to 3 s for the
  boot read, then sends unsuppressed.
- **First read overlays local edits** instead of React's "apply, then
  re-derive"; refreshes are dropped when a write is pending or began meanwhile,
  and limited to one per 5 s.
- **Strings are counted in `char`s**, not UTF-16 units, for the length caps of
  command triggers and the PWA name.
- **Projects ids** use React's base64url (`path_` + unpadded base64url of the
  `/`-separated, slash-trimmed path). The root `/` has no id and is dropped by
  `sanitize_projects`, as in React.
- **Platform**: `shortcuts::Platform` stands in for `isMacOS()` and
  `isDesktopShell()`; the native client is always a desktop shell, so `mod` is
  Cmd on macOS and Ctrl elsewhere and display uses symbols only on macOS.
- **Enter-to-send** is not a setting in React (the Enter behaviour is fixed;
  `submit_message` is a non-customisable shortcut), so there is none here.

## Not ported (and why)

- `draftStarters` is kept as an opaque list (`sanitizeStarterRefs` and its
  built-in starters belong to the new-session screen).
- `usageModelGroups` and the other `usage*` maps are validated only for shape.
- The legacy `legacyUiModelDefaultsPatch` migration (UI-settings model
  defaults into the sidecar) is not ported; the sidecar is authoritative.
- `custom-provider-form.ts` (custom provider form planning) is not ported;
  `SetModelsInput` and `validate_add_model` cover the wire and the Add model
  dialog.
- Skills, snippets, prompt templates and Pi extensions pages
  (`/api/pi/resources`, `/api/pi/snippets`, `/api/pi/extensions/*`), the
  plugin routes (`pc_client` has `plugins`), Servers, Remote access, tunnels,
  dictation (`/api/stt/*`), update channel, passkeys and About have no model
  here yet; their ui-settings keys are preserved but untyped.
- Desktop-only keys (`desktop*`, `tunnel*`, `pwa*`, tray, mobile keyboard) are
  allowlisted and sanitised but have no typed section beyond
  `mobile_keyboard_mode`, the terminal shell and fonts.
