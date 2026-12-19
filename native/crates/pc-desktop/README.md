# pc-desktop

The platform-independent half of desktop integration (PLAN N2.12): the
decisions the Electron shell and React app make about notifications, badges,
deep links, window placement and second launches, as pure functions with
ported tests. There is no UI and no OS call here. The shell feeds in state
and acts on what comes back.

## What it mirrors

| Module | Source |
|---|---|
| `notify.rs` | `packages/ui/src/sync/notification-store.ts` (unseen records, `dispatchSessionNotification`, `dispatchInputNeededNotification`, `inputNeededNotificationTag`); `apps/pi-session-store.ts` `promoteSession` and `observeActivity` (when a turn notifies); `components/chat/inputAlertDecision.ts`; `components/chat/NeedsInputAlerts.tsx` (`selectStaleNeedingAlertSessions`, `selectRelabeledAlertToasts`, dismissal rules); `packages/electron/main.mjs` `maybeShowNativeNotification` / `claimNativeNotification` (`requireHidden`, 5 s same-tag dedupe); `lib/pi/server-clock.ts` `toClientTimestamp` |
| `tags.rs` | `packages/electron/notification-tags.mjs` |
| `badge.rs` | `sync/pi-session-catalog.ts` `selectSessionsNeedingInput`; `NeedsInputAlerts.tsx` `NeedsInputBadge`; `packages/electron/dock-badge.mjs`; `components/session/sidebar/sessionAttention.ts`; `packages/electron/tray.mjs` (title, icon state, tooltip, labels, list caps, menu key) |
| `deeplink.rs`, `url.rs` | `packages/electron/main.mjs` `parseDeepLink`, `parseConnectPairingDeepLinkPayload`, `dispatchDeepLink` (desktop vocabulary); `packages/ui/src/apps/deepLinks.ts` (`parseDeepLink`, `buildDeepLink`, shared UI vocabulary) |
| `window_state.rs` | `main.mjs` `readWindowState`, `clampWindowBoundsToVisibleWorkArea`, `writeWindowState`, `debounceWindowStatePersist`, `createBrowserWindow` options; `packages/electron/desktop-window-behavior.mjs` |
| `instance.rs` | `main.mjs` `requestSingleInstanceLock`, `second-instance`, `open-url`, `extractInitialDeepLinks`, `handleDeepLinks`, `pendingDeepLinks`, `shouldStartInBackground` |

## Notification rules

- **Turn settled** (completion or error): derived when a session goes from
  `Active` (busy/retry) to `Idle`/`Error`. `Interrupted` settles silently.
  - An unseen record is kept unless the session is the selected one, at most
    one per session until it is viewed (500 records, 30 days).
  - The OS notification needs `nativeNotificationsEnabled` and the matching
    `notifyOnCompletion`/`notifyOnError`. Titles are `Work completed` / `Work
    failed`, the body is the session title (else `Open PiChamber to review the
    session.`), the tag is `pichamber:<kind>:<session>:<sequence>`.
  - `hidden-only` mode (default) suppresses it while any window is focused;
    `always` does not. The same tag within 5 s is dropped.
- **Needs input**: `decide_input_alert` picks none / toast / toast and notify
  (stale after 10 min, quiet when the session is current, visible and focused).
  Titles are `Input needed` / `Approval needed`, only the session label is
  sent, never dialog content. Tag `pichamber:input:<session>:<since>`. Opening
  the session, a `cleared` transition, or a known-clear catalog row dismisses
  the toast and closes the OS notification.

## Parity notes and deliberate differences

- **Transitions come from baselines, not appearance.** `Notifier::observe`
  needs a previous snapshot, ignores the first snapshot, never treats a
  disappearing row as a deletion (use `session_deleted`), and treats `Unknown`
  pending input as no baseline. React only fires needs-input alerts from live
  `session.input` events, never from list refetches; a snapshot diff cannot
  tell them apart, so it alerts only on `Nothing` to `Waiting` (or a new `since`
  or `kind`). Wire live `session.input` events to `Notifier::input_opened`
  directly for exact behaviour, including first-seen sessions.
- **Sequence in the tag.** `Observe::sequences` supplies the latest event
  sequence per session (the React tag uses the settling event's sequence). A
  missing entry uses 0, which only weakens the 5 s dedupe for back-to-back turns.
- **`session.error` events** (error payload, not lifecycle) are not a separate
  path. A session whose lifecycle becomes `Error` notifies once through the
  diff; callers that handle `session.error` directly use `turn_settled` and
  must have checked the session was active.
- **Toast label.** React resolves it with `getSessionDisplayTitle` (for example
  `Awaiting first prompt`). The diff path uses the catalog title or
  `Untitled session`; live callers pass their own label.
- **Badge rules.** Only sessions with open pending input count (archived
  included, hidden-for-delete rows excluded). Unread and errors show in the
  tray icon, never in the badge. There is no cap: the count is passed through
  as the app does. The `(N)` document-title prefix is web-only and not ported.
- **Tray snapshot builder not ported.** The React code that builds the
  `desktop_tray_update` snapshot (which sessions are listed, approvals) is not
  in the repo (only `tray.mjs`, which consumes it), so `badge.rs` ports the
  presentation rules over a `TraySnapshot` the shell builds itself.
- **Deep links are stricter than Electron.** Both parsers reject whitespace and
  control characters anywhere (WHATWG `URL` silently strips tab/CR/LF), URLs over
  16 KiB, userinfo/port/percent-escapes in the authority, bad percent
  escapes, and non-http(s) or credentialed `connect` candidate URLs. Session and
  host ids may not contain `/`, `\`, control characters, or exceed 256 bytes
  (Electron joined `%2F` into the value). `focus/<reason>` takes any printable
  text. Shared-vocabulary `changes` paths reject `..`, absolute and backslash
  paths. Route names in the desktop vocabulary are case-sensitive as in
  Electron; the UI vocabulary lowercases as in `deepLinks.ts`.
- **UI vocabulary decodes path segments.** `deepLinks.ts` leaves them
  percent-encoded when parsing although it encodes when building; here
  `parse_intent(build_intent(x)) == x`.
- **`connect` links** are validated and decoded only. The shell must show the
  confirmation dialog before storing or contacting anything; `ConnectPairing`'s
  `Debug` redacts the secret. Candidate URLs are checked and fragment-stripped
  but not otherwise canonicalised (`normalizeHostUrl` uses `URL.toString`).
  `expiresAt` must be RFC 3339 (the server's format); anything else counts as
  expired, as `Date.parse` returning `NaN` does.
- **Window state.** Same constants (min 800x520, restore min 900x560, default
  1280x800, mini chat 520x760 / min 360x480, 300 ms debounce). Only
  `maximized` is restored, `fullscreen` is stored but not restored (as in the
  app). A window saved on a removed monitor has no overlap and lands on the
  nearest display. Electron's `getDisplayMatching` is approximated by largest
  overlap, then nearest centre distance, then primary.
- **Folders in `instance.rs`** are a native addition: Electron only forwards
  `pichamber://` arguments. They are plausibility-checked strings; the shell
  must confirm each is an existing directory. Deep-link detection is
  case-sensitive (`startsWith('pichamber://')`) as in Electron, so an
  upper-case scheme in argv is ignored (OS `open-url` events are not filtered
  this way). One argv forwards at most 16 links and 16 folders.
- **Not ported:** toast raise bookkeeping (`forgetClosedAlertToast`, raise
  counters) is widget state, not a rule. `NotificationOpenSessionBridge`
  (notification click emits `pichamber:open-session`) is the shell calling the
  session-open path.

## Wiring

| OS hook | Call, when |
|---|---|
| Process start, before the single-instance lock | `instance::should_start_in_background(argv, login_state)` to decide whether to show the window |
| Protocol registration (`pichamber`) | Register at startup if not the default handler, as `main.mjs` does |
| Second launch / OS `open-url` | `instance::parse_launch_args(argv)`, then `DeepLinkQueue::handle(&links, now_ms, window_ready)` and dispatch the returned `DeepLink`s; `second_instance_window_action(window_count)` to focus or open |
| Main window finished loading | `DeepLinkQueue::flush()` |
| Creating a window | `window_state::main_window_placement(saved, displays)` (or `mini_chat_placement()`), then maximise if asked |
| Window move/resize/maximise (debounced) / close, minimise | `PersistDebouncer::request(key, immediate)`, then at the timer `is_current` -> `WindowState::capture(...)` and persist |
| Store call returns changes | `Notifier::observe(CatalogSnapshot::from_catalog(store.catalog()), &Observe{..})`, show `notifications`, raise `toasts`, apply `dismissals` |
| Live `session.input` opened / cleared | `Notifier::input_opened(..)` / `input_cleared(id)` |
| User selects a session | `Notifier::session_opened(id)` |
| Session deleted event | `Notifier::session_deleted(id)` |
| Runtime switch | `Notifier::runtime_reset()` |
| After showing an input notification | `tags::is_closeable_input_notification` then `NotificationTagRegistry::set`; close what it returns; on a `Dismissal` call `take(close_tag)` and close |
| Catalog or settings change | `badge::attention_count`, `effective_badge_count(count, dock_badge_enabled, true)`, set the OS badge |
| Tray update | `badge::tray_view(&snapshot)` (title, tooltip, icon), rebuild the menu when `menu_key` changes |
