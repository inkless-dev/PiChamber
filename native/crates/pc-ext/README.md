# pc-ext

The non-UI half of the native extension UI (PLAN N2.3): the declarative block
model, block actions, the blocking-dialog dock, live panels and the rail,
status/widget/notice rules and open-URL requests, plus the two blocking
extension routes on `pc_client::HttpClient`. No UI framework, no timers; views
run calls on `pc_client::Workers` and feed results back into the state here.

Wire types are reused, not redefined: `pc_protocol::extension` (dialogs, panels,
controls, widgets) and `pc_protocol::payloads` (events). Live per-session
extension state that pc-sync stores (`Transcript::extensions()`: statuses,
controls, widgets, dialogs, notices, errors, title, working) is read from
there. pc-sync also reduces `extension.panel` (`extensions().panels`, wire
payloads, in arrival order); [`PanelStore`] parses them into the block model.

## What it mirrors

| Module | Source |
|---|---|
| `blocks.rs` | `lib/pi/extension-blocks.ts` (`parseExtensionBlocks`, `findExtensionItem`), the `parseProps` card parsers of `lib/pi/extension-ui.ts`; item helpers from `ExtensionItems.tsx`, `ExtensionBlocks.tsx` (`ExtensionProgress`) |
| `surface.rs` | `parseExtensionPanel`, `parseExtensionToolView`, `hasExtensionToolView` |
| `card.rs` | `parseExtensionChatItem` (`pichamber.card` / `pichamber.ui` chat items) |
| `tones.rs` | `components/extensions/tones.ts`, `parseTone` |
| `icons.rs`, `icon_names.rs` | `components/extensions/knownIcon.ts`, `resolvePanelIcon`; the 201 sprite names |
| `command.rs` | `lib/pi/extension-command.ts`, `normalizeCommandArgs` |
| `actions.rs` | `parseActions`, `extensionActionKey`, `ExtensionActionButton.tsx` (command flow, open button) |
| `api.rs` | `PiClient.respondToExtensionDialog`, `runExtensionCommand`, `runSessionCommand` (`runCommand.ts`); server checks in `routes.js` |
| `dialog.rs` | `ExtensionPromptDock.tsx`, `extensionDialogRespond.ts`, `extensionPromptKeys.ts`, `extensionDialogTitle.ts`; `dismissExtensionDialog` |
| `panels.rs` | `reduceExtensionPanel`, `extensionPanelsFromSnapshot`, `panelState.ts`, `ExtensionPanelSurface.tsx`, `ExtensionPanelOpener.tsx`, open rules of `ExtensionToolView.tsx` |
| `rail.rs` | `lib/surfaces/panels.ts` (`buildRailPanels`, `reorderRailGroup`, rail ids), `railPanels.ts` (`showingRailPanel`) |
| `feeds.rs` | `ExtensionStatusWidgets.tsx`, `ExtensionsSurface.tsx`, `reduceExtensionWidget`, `ExtensionNoticeRow.tsx` |
| `open_request.rs` | `lib/pi/open-request.ts`, `OpenRequestAlerts.tsx`, `isLoopbackBrowserUrl` |
| `js.rs` | JS string semantics (UTF-16 lengths, `trim`, `\s`, `Number()`, `stripAnsi`, `clip`) so cuts land where React's do |

## Endpoints

Both go through `ExtensionApi` (implemented for `HttpClient`), run blocking
on a worker, and check the server's arguments before sending
(`ClientError::Invalid` otherwise).

| Method and path | Body | Answer | Rust method |
|---|---|---|---|
| POST `/api/pi/extensions/respond` | `DialogResponseInput`: `{ requestId, sessionId, directory?, cancelled?, confirmed?, value?, note?, values? }`; no answer field cancels | 204; 404 `{ error: { code: EXTENSION_DIALOG_NOT_PENDING } }` when nothing is pending | `respond_to_dialog` -> `RespondOutcome::{Answered, NotPending}` |
| POST `/api/pi/extensions/command` | `CommandInput`: `{ sessionId, command, args?, clientId?, directory? }` | `{ ran }`; 409 `COMMAND_UNAVAILABLE` for a command the session's extensions do not register | `run_extension_command` -> `bool` |
| POST `/api/pi/extensions/control` | already `HttpClient::run_extension_control` (composer controls) | `{ ran }` | not in this crate |

Retry: `respond` keeps the one transient retry (a retried answer the daemon
already took comes back `NOT_PENDING`, which counts as done). `command` never
retries: a click runs a command once, and a lost answer must not run it again.
Server limits applied client-side: `sessionId` 256, choice note 2,000 (and it
needs a `value` of at most 64), form key 128 / value 8,000, command args 4,096
(the client sends at most 2,000), `clientId` 128, `directory` 4,096.

## Parity notes

- Blocks never fail to parse. Drops and limits are exactly React's: 200 blocks
  (counted through sections and item details), depth 4, 200 items per block,
  500 items per body, 8 actions per row, 200 steps (the *last* 200), 24 badges,
  200 table rows. Text is cut in UTF-16 units like `String.length`.
- A known card component whose props draw nothing (`kv` with no rows) becomes
  an `Unknown` placeholder, as in React; `section`, `items` and `actions`
  with unusable props are dropped silently.
- `Section::collapsed` means "foldable and starting folded": React folds only
  when `props.collapsed === true`.
- Panel events (reduced in pc-sync, `pc_sync::reduce_panel_event`): `keepBody`, `keepHtml` and `removed` follow `reduceExtensionPanel`
  line for line, including dropping `keepHtml` data for a page this client
  never got. A snapshot's panel list (even empty) is the whole set; an absent
  list leaves the panels.
- Dialogs: the daemon owns the timeout. The countdown is display only and
  sends nothing at zero. The queue is pc-sync's; `DialogDock` hides a dialog
  this client answered until the queue stops listing it (React deletes it from
  its own store; pc-sync's is read-only from here).
- `Enter` in an `input` dialog sends whatever is typed, even empty, while the
  Submit button needs non-blank text (both as in React).
- A reply to a dialog that is no longer on screen never touches the one that
  is (ticket check). React's `finally` would clear the new dialog's sending
  flag; this is intentionally stricter.
- Statuses and widgets: pc-sync stores them in arrival order (`OrderedMap`),
  as React's `Map` iterates, so `feeds::KeyOrder` is no longer needed.

## Not ported

- `sanitizeExtensionMessageRender`, `tidyMessageRender`, `renderRestatesText`
  (ANSI message-render path of extension messages): belongs with the ANSI text
  model in the timeline.
- `ctx.ui.custom()` surfaces (`/api/pi/sessions/:id/extensions/custom/:action`,
  frames): owned by the later pc-ui surface ticket; pc-sync tracks only their ids.
- The `useQuestionDrawn` plugin hook that folds a dialog when a plugin
  component draws the same question: set `DialogPrompt::set_collapsed` yourself.
- The "other sessions waiting" strip (`selectSessionsNeedingInput`): catalog
  pending-input state, not extension data.
- The per-details-object parse cache of `parseExtensionToolView`: cache by tool
  part and revision in the view.
- Non-http(s) URLs in `describe_open_request_url` (the `URL` class would give a
  host for `file:` and others; the open-request path only carries http(s)).
