# pc-protocol

Serde wire types for the PiChamber server: the `/api/pi/events` SSE stream, the
`/api/pi/*` REST bodies the chat needs, and the `/auth/*`, `/health` and
`/api/version` routes. No I/O and no state; `pc-client` and `pc-sync` build on it.

## Sources

| Rust | Mirrors |
| --- | --- |
| `events.rs`, `payloads.rs` | `PiEventName`, `PiEventEnvelope`, every `Pi*Event` in `packages/ui/src/lib/pi/protocol.ts`; field presence from `projectEventFrame` in `packages/web/server/lib/pi/routes.js`; `stream`/`cursor`/`session.moved` from `merged-event-stream.js` |
| `model.rs` | `packages/ui/src/lib/pi/types.ts`; message projection from `projectSessionDetail` (routes.js) |
| `extension.rs` | extension shapes in protocol.ts; bounds from `extension-protocol.js`, `session-daemon/extension-controls.js`, `session-daemon/extension-panels.js` |
| `rest.rs` | REST shapes in protocol.ts; status codes and bodies from routes.js |
| `server.rs` | `lib/server/core-routes.js`, `lib/ui-auth/ui-auth.js`, `lib/pi/ui-settings-store.js` |
| `error.rs` | `PiError`, `PiErrorCode`; `writeDaemonError` (routes.js) |

## TS to Rust

| TypeScript | Rust |
| --- | --- |
| `PiEventEnvelope<N, P>` | `EventEnvelope` (`event: Event`) |
| `PiSessionEvent` union | `Event` (one variant per name, plus `Unknown`, `Malformed`) |
| `PiEventName` / `PI_EVENT_KINDS` | `EVENT_NAMES` |
| `PiAssistantMessageDeltaPayload`, `PiAssistantThinkingDeltaPayload` | `DeltaPayload` (`delta: Arc<str>`); borrowed `fast::DeltaEvent<'a>` |
| `PiMessageStartPayload` / `PiMessageEndPayload` | `MessageStartPayload` / `MessageEndPayload` |
| `PiToolUpdatePayload` | `ToolUpdatePayload` |
| `PiSessionSnapshot` | `SessionSnapshot` (extension and input state in flattened `LiveExtras`) |
| `PiSessionDetailResponse`, `PiSessionNavigateResponse` | `SessionDetailResponse` (`navigation: Option<_>`, flattened `LiveExtras`) |
| `PiSessionMessagesResponse` | `SessionMessagesResponse` |
| `PiSessionListResponse` / `PiSessionListItem` / `PiSessionListLiveStatus` / `PiSessionListInputState` | `SessionListResponse` / `SessionListItem` / `SessionListLiveStatus` / `SessionListInputState` |
| `PiSession`, `PiModelRef`, `PiSessionPendingSwitch` | `Session`, `ModelRef`, `PendingSwitch` |
| `PiMessageView` | `MessageView` |
| `PiUserMessage` / `PiAssistantMessage` / `PiExtensionMessage` | `Message::{User, Assistant, Extension}` (tag `role`) |
| `PiSessionMessagePart` | `MessagePart::{Text, Thinking, Tool, Attachment, File}` (tag `type`) |
| `PiToolRender`, `PiExtensionMessageRender` | `ToolRender`, `MessageRender` |
| `PiUsage`, `PiAssistantError`, `PiAttachment` | `Usage`, `AssistantError`, `Attachment` |
| `PiRetryInfo`, `PiCompactionInfo` | `RetryInfo`, `CompactionInfo` |
| `PiPendingInputSummary`, `PiSessionInputState` | `PendingInputSummary`, `SessionInputState` |
| `PiBashExecution`, `PiBashRecordedDetails` | `BashExecution`, `BashRecordedDetails` |
| `PiComposerControl` (+ option, menu entry) | `ComposerControl` with flattened `ComposerControlKind` (tag `kind`) |
| `PiExtensionPanelPayload` | `PanelPayload` / `PanelBody` |
| `PiExtensionDialogPayload`, `PiExtensionFormField`, `PiExtensionChoice` | `DialogPayload`, `FormField`, `Choice` |
| `PiExtensionDialogResponseInput` | `extension::DialogResponseInput` |
| `PiExtensionSurfaceMeta` / `…FullFrame \| …PatchFrame` / `…Snapshot` / `…Viewport` | `SurfaceMeta` / `SurfaceFrame` (`is_full()`) / `SurfaceSnapshot` / `SurfaceViewport` |
| `PiRuntimeHealth` | `rest::RuntimeHealth` |
| `PiProjectListResponse`, `PiProjectSelectResponse` | `ProjectListResponse`, `ProjectSelect` |
| `PiSessionCreateInput` | `SessionCreateInput` |
| `PiPromptInput` (+ required `streamEpoch`) / `PiPromptResult` | `PromptInput` / `PromptResult` |
| `PiSendReceiptInput` / `PiSendReceiptResult` | `SendReceiptInput` / `SendReceiptResult` (tag `status`) |
| `PiSetModelInput`, `PiSetThinkingInput`, `PiRenameInput` | `SetModelInput`, `SetThinkingInput`, `RenameInput` |
| `PiProviderListResponse`, `PiProvider`, `PiModel` | `ProviderListResponse`, `Provider`, `Model` |
| `PiCommandListResponse`, `PiCommand` | `CommandListResponse`, `Command` |
| `PiEngineListResponse` | `EngineListResponse` |
| `PiPendingInputListResponse` | `PendingInputListResponse` |
| `PiAttachmentCreateInput` / `…Response` | `AttachmentCreateInput` / `AttachmentCreateResponse` |
| `PiError`, error bodies | `PiError`, `ErrorResponse` (`error`: structured or text) |
| string unions (`PiThinkingLevel`, `PiErrorCode`, ...) | `enums.rs`, each with `Other(String)` |
| `/auth/session`, `/auth/url-token` | `AuthSessionStatus`, `AuthLoginInput`, `AuthLoginResponse`, `UrlTokenResponse` |
| `/health`, `/api/version` | `HealthResponse`, `VersionResponse`, `Compatibility` |
| `/api/pi/ui-settings` | `UiSettings` (JSON object with getters) |

Timestamps are `EpochMs = f64` (JS numbers). Sequences are `u64`; `lastSequence`
is `i64` because read-only details send `-1`.

## Forward compatibility

The stream must never stop because the server is newer than the client.

- Unknown fields are ignored everywhere.
- Optional TS fields are `Option`. Absent and `null` both decode to `None`,
  except where the protocol gives `null` a meaning: `pending: null` (nothing
  pending) is a required `Option` field, while an absent `inputState` is `None`
  one level up (unknown).
- String unions decode unknown values to `Other(String)` and re-encode them as-is.
- Tagged unions (`role`, `type`, `kind`, `status`) decode unknown tags to a unit
  `Unknown` or `Unrecognized` variant. The fields of that value are dropped.
- Event names this build does not know decode to
  `Event::Unknown { name, payload }`.
- A known event whose payload does not match its type decodes to
  `Event::Malformed { name, payload, error }`. Only a broken envelope (not JSON,
  or missing `sequence`, `sessionId`, ...) is an `Err`.

## Event decoding

- `EventEnvelope::from_json(line)` reads the payload as a borrowed `RawValue` and
  parses it once, by name, into its typed struct.
- `Deserialize for EventEnvelope` works from any deserializer, through `Value`.
- `fast::parse_line(line)` is the entry point for the SSE reader. It returns a
  borrowed `DeltaEvent` for `assistant.message.delta` and
  `assistant.thinking.delta`, and otherwise the full envelope. The fast path
  checks for the literal `"name":"assistant.…delta"` pair, then decodes straight
  into `Cow<str>` fields. It builds no `Value` and no owned envelope. Tests check
  that both paths decode every sample to the same envelope.

Deltas are not pure suffixes. Replays and some providers send cumulative
snapshots or chunks that overlap the tail already assembled. Consumers merge
with the `applyAssistantTextDelta` rules in
`packages/ui/src/lib/pi/text-delta.ts`: drop an empty delta, adopt a delta that
starts with the current text, keep the current text when it starts with the
delta, or append after the longest overlap (search bound 256). This crate does
no merging. `assistant.message.end` carries the final text and overrides what
was assembled.

## Secrets

`AuthLoginInput`, `AuthLoginResponse` and `UrlTokenResponse` redact passwords and
tokens in `Debug`. `AttachmentCreateInput` prints only the length of `base64`.

## Tests

`tests/samples/events/<name>.json` holds one hand-written envelope per event
name. `tests/samples/rest/*.json` holds the REST bodies. `tests/samples.rs`
decodes, re-encodes and re-decodes each sample, and checks that no original
field is lost (`assert_covers`). It also tests unknown and malformed events,
unknown enum values, fast and full path agreement, and `Debug` redaction.
