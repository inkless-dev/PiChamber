# pc-timeline

Transcript view model for the native chat. This is a pure Rust port of the
React transcript projection, so GPUI views only draw rows. The crate has no
UI framework, clock, timezone database or I/O. Its dependencies are
`pc-protocol`, `pc-sync` and `serde_json`.

```text
Transcript ──entries_from_transcript + overlays──▶ Vec<Entry>       borrowed, per update
           ──project_turns───────────────────────▶ TurnProjection   Arc<TurnRecord>, reused
           ──project / TimelineCache::update──────▶ Timeline         live state + block layout
Timeline + ViewStates ──Timeline::rows────────────▶ Vec<Row>         flat, keyed
```

## What it mirrors

| Rust | TypeScript (`packages/ui/src/…`) |
|---|---|
| `entry` | `lib/chat/pi-to-renderable.ts` (`piMessageToRecord`, `mapPart`) |
| `overlay` | `chat/lib/turns/apply{Retry,Compaction,ExtensionNotice,BashExecution}Overlay.ts` |
| `turns` | `projectTurnRecords.ts`, `projectTurnIndexes.ts`, steering and notice attachment |
| `activity` | `projectTurnActivity.ts`, `projectTurnSummary`, `summarizeTurnActivity.ts` |
| `tools` | `toolDisplay` names and icons, `ToolPart.tsx` description and justification |
| `tool_format` | `ToolPart.tsx` / `StaticToolRow.tsx` diff stats, write line counts and durations |
| `messages` | `partUtils.ts`, `messagePreview.ts`, `chatMessageTextContent.ts` error banners, turn durations |
| `body` | `ChatMessage.tsx` part selection, `useAssistantMessageLifecycle.ts` footer facts |
| `working` | `assistantWorkingState.ts` (`resolveSessionWorkingPresentation`, …) |
| `notices` | `placeTurnNotices.ts` |
| `disclosure` | `turnActivityDisclosure.ts` with the `TurnItem` layout effect, `turnActivityModel.ts`, `foldHistoryTurns.ts`, `chatToolExpansion.ts` |
| `bash` | `BashExecutionRow.tsx` `toView` |
| `time_format` | `message/timeFormat.ts`, `lib/timeFormat.ts` (en-US) |
| `timeline` | `MessageList.tsx` overlay order, `staticRenderEntries.ts`, `turnProjectionCache.ts` / `useTurnRecords` |
| `rows` | `TurnBlock` → `TurnItem` (user slot, `TurnWorkingHeader`, `TurnActivityRail`, `TurnAssistantBlock`), `UngroupedMessageRow` |

## API

- `project(&Transcript, &ProjectOptions, previous, dirty_from) -> Timeline`
  builds one projection. `ProjectOptions` holds:
  - `agent_responses`: `Final` or `All`, for Show all agent responses
  - `connection` and `transport`
  - `awaiting_prompt_echo`
  - `retry_observed_at`: when this client first saw the retry state. Pi
    sends no timestamp for it, so this places the synthetic retry notice.
- `TimelineCache::update(&Transcript, &ProjectOptions, Dirty) -> &Timeline`
  is the incremental entry point. Build `Dirty` from
  `pc_sync::SessionChange` with `Dirty::from` and combine several with
  `Dirty::merge`.
- `ViewStates` holds per-turn view state, keyed by turn id: rail
  disclosure, visible tool count, revealed assistants and revealed history.
  Call `observe(&timeline)` after each update; it returns true when a rail
  opened or closed.
- `Timeline::rows(&ViewStates) -> Vec<Row>` returns rows in display order.
  Each `Row` has a stable `key`, an optional `turn_id` and a `RowKind`:
  - `HistoryGate`
  - `User`
  - `Header`: `HeaderStatus`, which gives `label()`, `summary_text()` and
    `failure_text()`
  - `Rail`: `RailItem`s for tools (`ToolView`), reasoning, progress text and
    notices
  - `Assistant`: body parts, error banner, working state, liveness and footer
  - `LoadEarlierResponse`
  - `Notice`
  - `Ungrouped`: a notice, a shell row (`BashRow`), an extension message or
    another role
- Text is never copied into rows. Rows carry a `PartRef` (message id and
  slot). Resolve it with `resolve_part(&Transcript, &PartRef)` and resolve
  shell output with `bash_output`.

## Invariants

- **Entries borrow.** An `Entry` borrows the `Transcript`. Parts are produced
  lazily; message-level `text` and `thinking` become synthetic
  `${id}:text` / `${id}:thinking` parts only when the message has no part of
  that kind, as in `piMessageToRecord`.
- **Overlay order** matches `MessageList`: retry (only in `Lifecycle::Retry`),
  then compaction, then notices (placed by daemon clock, stable for ties),
  then live shell executions.
- **Grouping.** A turn is keyed by its user message. An assistant joins the
  turn of its canonical `parent_id`. An orphan assistant renders nowhere.
  Other roles outside a turn are ungrouped. Hidden users (no parts) merge
  into the previous turn; the chat enables this, `projectTurnRecords` does
  not by default.
- **Steering and notices are recomputed on every projection** from each
  turn's own stream state. A reused `Arc` is copied (`Arc::make_mut`) only
  when its origin, stream or notices actually change.
- **Reuse.** A turn is reused by pointer when all of these hold:
  - its user id matches a previous turn;
  - its member signature matches. The signature covers ids, finish,
    completion, error, streaming and part count;
  - no member's transcript index is at or after the dirty index.

  Text-only growth therefore re-hydrates only the turn that holds the
  growing message. A change of session or of `agent_responses` re-hydrates
  every turn.
- **The cache equals a full rebuild.** `tests/fixtures.rs` replays every
  recorded frame and checks this after each one.
- **Explicit states.** These are enums rather than flags: `StreamPhase`,
  `TurnOrigin`, `SessionWorking`, `Connection`, `Transport`, `Liveness`,
  `RailToggle`, `HeaderStatus`, `ToolStatus`, `BashStatus`, `BodyKind` and
  `AgentResponses`.
- **Failure counts.** Only mapped status `Error` counts as a failure. Pi has
  no `failed` or `timeout` tool states, and `mapPart` reads unknown states
  as completed.

## Tests

`cargo test -p pc-timeline`

| Rust test file | Ported TypeScript tests (cases) |
|---|---|
| `tests/turns.rs` | `lib/turns/projectTurnRecords.test.ts` (all 27 cases); `lib/turns/windowTurns.test.ts` (3); plus a dirty-index reuse case |
| `tests/activity.rs` | `lib/turns/projectTurnActivity.test.ts` (4); `lib/turns/summarizeTurnActivity.test.ts` (7, one adapted) |
| `tests/view_state.rs` | `lib/turns/assistantWorkingState.test.ts` (11); `lib/turns/placeTurnNotices.test.ts` (6); `lib/turns/foldHistoryTurns.test.ts` (5); `components/turnActivityDisclosure.test.ts` (3); `components/turnActivityModel.test.ts` (2); plus `TurnDisclosure` and `ExpandedTools` cases |
| `tests/overlays.rs` | `lib/turns/applyExtensionNoticeOverlay.test.ts` (9 of 12); `lib/turns/applyBashExecutionOverlay.test.ts` (2 of 3); `lib/turns/staticRenderEntries.test.ts` (4) |
| `tests/messages.rs` | `message/partUtils.test.ts` (4); `lib/messagePreview.test.ts` (3); `components/TurnWorkingHeader.test.tsx` (8 label cases of 10) |
| `tests/timeline.rs` | End to end through a `pc_sync::Store`: live tail turn and reuse, retry banner, turn and idle notices, recorded shell rows, history gate, Show all agent responses, steering; `lib/turns/turnProjectionCache.test.ts` (the show-all case) |
| `tests/fixtures.rs` | Recorded fixtures: the markdown rows, the tools labels, the error banner and retried state, and cache-vs-rebuild after every frame of all five streams |
| `tests/formatting.rs` | Tool row text, live shell rows, timestamps |

### Adapted or not ported

- `summarizeTurnActivity` "counts failed calls": Pi has no `failed` state,
  so an unknown state reads as completed (see Invariants).
- Reference-identity cases are not ported. In
  `applyExtensionNoticeOverlay` these are "same array reference" ×2 and
  "reuses the projected entry"; in `applyBashExecutionOverlay` it is "keeps
  the projected entry reference". Entries are borrowed views rebuilt each
  projection, so there is no reference to keep. Turn reuse is what matters
  and is tested with `Arc::ptr_eq`. The "without a session id" case does
  not apply, because a `Transcript` always has one.
- `partUtils` `compaction` part: Pi sends no compaction parts.
- `TurnWorkingHeader` markup and ARIA attributes (`aria-controls`,
  `data-*`, toggle position) are view concerns; the label and count logic
  is ported.
- `streamingTailEntry.test.ts`, `turnProjectionCache.test.ts` (key cases)
  and `continuingMessageLiveStatus.test.ts` test React identity tricks
  (frozen tail entries, string cache keys, remounts). `TimelineCache` with
  `Dirty` replaces them. The fixture replay and `tests/timeline.rs` cover
  the behaviour: one turn re-hydrates per delta and live status holds
  through a stream.
- `turnAssistantReveal.test.ts`: a React mount registry; reveal is
  `ViewStates::turns[..].revealed_assistants`.
- `messageListHelpers.test.ts`: OpenCode-only cases.
- Not ported from the TypeScript: lsp descriptions, plugin artifacts
  (`useTurnArtifacts`), OpenCode synthetic, subtask, shell-bridge and
  compaction-part normalization, and GitHub-context parts. Pi produces
  none of them.
- Tool justification reads `input.description` only, because Pi has no
  `state.title`.
