# Cross-Surface Notifications (Host, Desktop, Web, Mobile & Inbox)

## Goal

Deliver a coherent, policy-driven cross-surface notification system across the Rust host, Pen push
relay, Desktop (macOS, Windows, Linux), Web, and Mobile (iOS, Android) with:

- unified priority tiers (`needs_you`/approval > error/blocker > completion > silent/digest),
- smart cross-device presence suppression (suppressing alerts for the thread actively viewed on any
  focused client without hiding unviewed `needs_you` asks),
- reliable OS-native delivery across all 5 OS surfaces (iOS APNs interruption levels + badge/dismiss
  sync, Android FCM priority channels + grouping, macOS focus/reveal/dock, Windows `AppUserModelID`
  + Toast/taskbar/Settings link, Linux `.desktop` metadata + headless-safe guards),
- cross-device read/dismiss and badge synchronization, and
- full 4-layer vertical wiring (pure logic -> contracts/host -> client/UI -> packaged app & tests)
  without exceeding `host-core-src-lines` or `host-client-lines` ratchets.

## Baseline & Audit Evidence

Baseline commit: `9036d9bec1c` (`origin/goat2`, 2026-12-09). All findings below are inferred from
reading code at `9036d9bec1c` unless noted as observed.

- Observed now: `scripts/disk-preflight.sh` exited `0` (healthy free space and `kache 2.4.0` daemon).

### 1. Rust Host & Pen Push Relay

- **Ratchet ceilings (`scripts/ratchets.json`, `scripts/lib/ratchet-part-hot-w4.ts`):**
  - `host-core-src-lines`: max `165,331` (at ceiling).
  - `host-core-inner-fields`: `61/61`, `host-core-inner-locks`: `29/29`,
    `host-core-inner-pub-fields`: `0/0`, `host-core-internal-deps`: `35/35`.
  - `goat2-host-src-lines`: max `14,355` (~16 lines headroom).
  - `os-side-effect-apis`: max `0` (new OS notification/sound/focus call sites require explicit
    entries in `scripts/lib/os-side-effect-allowlist.ts`).
  - `audit-unwired-seams`: every new `ClientFrame` / `HostFrame` variant must be wired in both
    production Rust and shipped TypeScript in the same slice.
- **Clean crate placement:**
  - `crates/goat2-contracts` (L0): wire contracts, settings, presence/dismiss frames.
  - `crates/goat2-host-kit` (L1, already depended on by `goat2-host-core`, `goat2-host-ports`,
    `goat2-host-ws`, `goat2-host`): pure notification policy, priority/quiet-hours/coalescing logic,
    presence registry, and push doorbell client. Moving `crates/goat2-host-core/src/push/*` and
    `crates/goat2-host-core/src/core/presence.rs` into `goat2-host-kit` yields a net reduction of
    ~500 lines in `goat2-host-core` while reusing `Inner.doorbell` (`0` new `Inner` fields/locks).
  - `crates/goat2-host-ports` (L4) + `crates/goat2-host-ws` (L5): `WsHost` traits, per-connection
    focus/presence aggregation, phone frame policy (`crates/goat2-host-ws/src/ws/phone.rs`), and
    WS fanout.
- **Verified host & relay gaps:**
  - `crates/goat2-host-core/src/push/doorbell.rs:20-292` and `sign.rs:85-135`: binary `PushKind`
    (`BotReply` / `NeedsYou`); ignores `HostSettings.goat_bot_alerts`; hardcodes `badge: None`,
    `ttl: None`, `target_device_ids: None`; no host-side coalescing/quiet hours/digest.
  - `crates/goat2-host-core/src/core/host_publish.rs:450-460`: top-level `RequestOpened` rings
    `NeedsYou` without excluding `RequestKind::UsageLimit` (contradicting
    `crates/goat2-contracts/src/card.rs:239-240` and `docs/structure/71_inbox.md:22`).
  - `crates/goat2-host-core/src/core/presence.rs:3-57`: OS idle probe only (macOS/Windows; `None`
    on Linux). No client window-focus or active-thread presence protocol; `ws/push.rs:32` tracks
    connection-local `subscribe_thread` focus solely for WS card coalescing.
  - `crates/goat2-host-core/src/bot/attention.rs:394-423` & `alerts.rs`: `mark_read` updates
    `ui-state.json` and republishes cards, but triggers no silent badge/dismiss push; no
    cross-device attention/notification dismiss frame exists.
  - `crates/goat2-host-core/src/scheduled_tasks/quiet.rs:24-59`: recognizes `[SILENT]`,
    `nothing_to_do`, `[NOTHING_TO_DO]`, but not `NO_REPORT`; `ImportantUpdates` behaves identically
    to `AllRuns`.
  - `pen/internal/relayserver/push_apns.go:228-280` & `push_fcm.go:385-425`: APNs omits
    `interruption-level` (`time-sensitive`/`active`/`passive`) and silent `content-available: 1`
    badge sync (`pen/mobile/push.go:350-436` defines `SilentBadgeSync`, currently unused).

### 2. Desktop (`apps/desktop/` & Release Scripts)

- **IPC & OS Notifications:**
  - `apps/desktop/src/ipcChannels.ts:1-43`, `preload.cts:780-961`, `main.ts:696-713,1146-1172`:
    only `revealWindow`, `setNotificationBadge`, `openSystemSettings`, `setTrayMenu`, `onTrayAction`,
    and `onDeepLink` exist. No main-process notification bridge, no window focus/visibility/active
    thread presence forwarding.
  - **Windows:** `app.setAppUserModelId(...)` is never called in `apps/desktop/src/main.ts:245-247`;
    `scripts/release/windows-nsis-script.ts:86` creates the Start Menu `.lnk` without an AUMID or
    HKCU AUMID registration; `main.ts:1164` uses an unlocalized `"${count} waiting on you"` overlay
    alt string and does not reapply overlay icons to newly created windows; `openSystemSettings`
    (`apps/desktop/src/permissions/systemSettings.ts:36`) is macOS-only (missing
    `ms-settings:notifications`).
  - **Linux:** `scripts/release/package-platform-release.ts:240-262` sets
    `StartupWMClass=${params.appName}` (mismatching Nightly `app.setName("GOAT 2 Nightly")` in
    `desktopChannel.ts:53`) and omits `MimeType=x-scheme-handler/...` and
    `X-GNOME-UsesNotifications=true`; `main.ts:1923` constructs `new Tray(...)` without a headless
    guard; `trayResidency.ts` (`statusNotifierHostAvailable`) and `trayIcons.ts` are implemented and
    tested but unwired in `main.ts`.
  - **macOS:** `scripts/build-dev-app.sh:938-995` omits `NSUserNotificationAlertStyle`;
    `main.ts:733-739` (`reveal`) does not unhide an app hidden with `Cmd+H` (`app.show()`);
    `app.on("activate")` (`main.ts:1960-1965`) skips hidden/minimized windows;
    `deliverThreadDeepLink` (`main.ts:1364`) skips windows hidden to tray.
  - **Deep links & Tray:** `apps/desktop/src/app/deepLinks.ts:26-94` supports `goat-thread://v1/<id>`
    only (rejects query/fragment, no inbox/approval routes); `preload.cts:809-810` drops optional
    `tabId` on `open-thread` tray actions.

### 3. Web & `@goat2/client` (`apps/web/`, `packages/goat2-client/`)

- **Ratchet boundary:** `host-client-lines` max `178` (`apps/web/src/host/client/`). New host wire
  methods belong in `packages/goat2-client/src/hostClient/`, keeping `apps/web/src/host/client/`
  untouched or minimal re-exports.
- **Coordinator & UX gaps (`apps/web/src/notifications/`):**
  - `ThreadNotifications.tsx:17-25`: `threadsOnScreen` omits `splitThreadId` and `mode === "inbox"`.
  - `cards.ts:110,166-175,207-215` & `coordinator.ts:403-412,491-499`: `backgroundWake` is hardcoded
    `false` (ignoring `ThreadCard.backgroundWake`), and runtime OS notification titles/summaries are
    hardcoded English rather than localized via `webT`.
  - `document.title` is static (`GOAT 2`) and never reflects unread/needs-you count.
  - `NotificationSettingsScreen.tsx:271-277`: default sound preview omits `preferFallbackForDefault`,
    synthesizing Web Audio tones instead of playing the bundled MP3s used at runtime.
  - No Quiet Hours / DND, priority/category granularity, or remote-machine scope on Notifications
    settings (`settingsScope.tsx:40` treats `/settings/notifications` as device-only despite
    `goatBotAlerts` being a host setting).
  - `ThreadMode.tsx:195-248` does not re-issue `mark_read` on window focus return, and `BotChat.tsx`
    never sends `mark_read`; Inbox `skipOrder` (`InboxMode.tsx:32-39`) is ephemeral local state.
  - `apps/web/e2e/notifications.spec.ts:62-64` references pre-consolidation Settings navigation labels.

### 4. Mobile (`apps/mobile/`)

- **Zero-overlap confirmed:** `apps/mobile/modules/goat-terminal/` and
  `apps/mobile/src/features/goat-bot/` hold no push/notification runtime ownership.
- **iOS gaps:** `app.config.ts:255-257` lacks `com.apple.developer.usernotifications.time-sensitive`
  entitlement (and personal-team strip in `plugins/withoutIosPersonalTeamCapabilities.cjs`); no
  `interruptionLevel`, `threadIdentifier`, or `setNotificationCategoryAsync` categories/actions; no
  background silent push handler.
- **Android gaps:** 5 channels fragmented across `pushChannels.ts`, `GoatAgentNotificationsModule.kt`,
  `AgentNotifications.kt`, and `notificationPermissions.ts` (3 unlocalized); no grouping/summary for
  Pen doorbells or local bot alerts; `AgentNotifications.kt:347-348` rejects `/decisions` and `/bot`.
- **Cross-device sync & presence gaps:**
  - `modules/goat-pen` exposes `encodeSilentBadgeSync`/`decodeSilentBadgeSync` with zero JS callers;
    `Notifications.setBadgeCountAsync` and `dismissNotificationAsync` are unused;
    `foregroundNotificationBehavior.ts:10,17` always sets `shouldSetBadge: false`.
  - `foregroundNotificationBehavior.ts:26-45` & `notificationNavigation.ts:49-51` suppress only
    `/threads/:env/:thread`, missing `/bot` and `/decisions`.
  - `connection/background-activity.ts:48-58,133-138` skips `Goat2PenConnectionTarget` and sends no
    active thread ID.
  - `doorbell.ts:79-92` always routes `needs_you` to generic `/decisions` even if thread/request
    context exists; cold-start `consumeLastAgentNotificationResponse` does not retry if navigation is
    not yet ready.
- **Settings UI gap:** `SettingsNotificationsRouteScreen.tsx` renders only a single local-alert
  toggle (`GoatBotLocalNotificationsSettings.tsx`), lacking push status, category/quiet-hours/badge
  controls, or Android channel settings shortcuts (`openAndroidLiveUpdateSettings` is unwired).
- **Hermes & Simulator gates:** All modules reachable from `apps/mobile/index.ts` must satisfy
  `apps/mobile/src/hermesRuntimeSafety.test.ts`; any production change under `apps/mobile/` requires
  a Hermes `GOAT Dev iPhone` boot + screenshot uploaded via `scripts/pr-evidence-upload.sh`.

## Decisions

- **Slice N-0 (P0, C3) Phase P 4-Layer Vertical Wiring Plan (2026-12-09, revised after A-Gate R1):**
  1. **Logic / Core (`crates/goat2-host-kit`, `crates/goat2-host-core`, `apps/desktop/src/notifications/`)**:
     - Move `presence.rs` and `push/{config,credentials,sign}.rs` from `crates/goat2-host-core` into `crates/goat2-host-kit` (adding `ring.workspace = true` to `goat2-host-kit/Cargo.toml`; re-exporting at old paths in `goat2-host-core`; keeping `doorbell.rs` in `goat2-host-core` for `Host` access). Net reduction ~370 lines in `host-core-src-lines` with `0` new `host-core-internal-deps`.
     - `presence.rs`:
       - macOS: `CGEventSourceSecondsSinceLastEventType(1 /* HID */, u32::MAX)` + `CGDisplayIsAsleep(CGMainDisplayID())` + `CGSessionCopyCurrentDictionary()` with public `CoreFoundation` dictionary lookup for `"kCGSSessionOnConsoleKey"` (explicit `false` -> away; absent does not count as `false`) and `"CGSSessionScreenIsLocked"` (explicit `true` -> away), using an owned non-null RAII `CfGuard` so `CFRelease` never runs on `NULL` or borrowed values.
       - Windows: `OpenInputDesktop(0, 0, DESKTOP_READOBJECTS)` paired with immediate `CloseDesktop(h)` (null -> locked/Session-0 -> `None`) before `GetLastInputInfo`.
       - Linux: if `DISPLAY` and `WAYLAND_DISPLAY` are both unset/empty, or `XDG_SESSION_ID` is unset/empty, return `None` immediately (headless); otherwise spawn `loginctl show-session <XDG_SESSION_ID> -p LockedHint -p IdleHint -p IdleSinceHintMonotonic` using `goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())` (never `.output()`), read bounded stdout and wait with bounded timeout outside the lock, parse with pure `parse_linux_logind_session`, and fail open to `None`.
     - `host_publish.rs:450-460`: exclude `RequestKind::UsageLimit` across the entire `RequestOpened` arm; populate `bot_id`; compute `badge_hint` non-blockingly by borrowing `InboxFeed`'s published `watch` (`counted` items, fallback to local cards open asks + resends, clamped `>= 1` on `NeedsYou`, `<= 1_000_000`).
     - New `apps/desktop/src/notifications/desktopPlatformIdentity.ts`:
       - Pre-ready Windows `app.setAppUserModelId(identity.bundleId)` (`si.goat.goat2{.nightly,.dev}`), plus packaged Start Menu `$SMPROGRAMS\<displayName>.lnk` AUMID binding via Electron's built-in `shell.readShortcutLink` / `shell.writeShortcutLink(shortcutPath, "update", { target, appUserModelId })` (only when the `.lnk` exists, points to `process.execPath`, and differs, wrapped in `try/catch`).
       - Headless-safe `new Tray()` guard (`canInstallDesktopTray` checking `DISPLAY`/`WAYLAND_DISPLAY` on Linux + `safeInstallDesktopTray` `try/catch` wrapper).
       - Minimal 2-site call integration in `apps/desktop/src/main.ts` (pre-ready beside `app.setName`, and tray install inside `whenReady`).
  2. **Contracts / Wire / Relay (`crates/goat2-host-kit/src/push/sign.rs`, `pen/internal/relayserver/push*.go`)**:
     - Extend `NotifyBody` and `PushNotifyRequest` with optional opaque IDs `threadId`, `botId`, `environmentId` (validated `[A-Za-z0-9._-]{1,128}`, no leading `.` or `..`; invalid IDs omitted fail-closed rather than failing delivery) and `badgeHint`.
     - Backward-compatible Ed25519 signing: `"pen-push/1 notify"` when all 3 sanitized routing IDs are absent/empty; `"pen-push/2 notify"` appending all 3 fields (`\0threadId\0botId\0environmentId`) whenever any sanitized routing ID is present. Pen relay verifies `environmentId == "" || environmentId == ident.NodeID(pub)` (anti-spoofing) and forwards IDs into APNs JSON (`aps.thread-id` + top-level data keys) and FCM `data`.
  3. **Client / UI / Packaging (`apps/web/`, `apps/mobile/`, `scripts/release/`)**:
     - Packaging: Windows NSIS (`scripts/release/windows-nsis-script.ts`) registers channel `HKCU\Software\Classes\AppUserModelId\<aumid>` (`DisplayName`, `IconUri`) and removes it on uninstall after `ReadRegStr` of `InstallLocation` (updating `scripts/release/windows-nsis-update.test.ts` registry model to key by `(key, name)`); Linux `.desktop` (`scripts/release/package-platform-release.ts`) aligns `StartupWMClass` with `runtimeAppName` (`GOAT 2 Nightly` / `GOAT 2`), adds `X-GNOME-UsesNotifications=true` and `MimeType=x-scheme-handler/<scheme>;`.
     - Web (`apps/web/src/notifications/{ThreadNotifications.tsx,coordinator.ts,openThreadPatch.ts}`, `apps/web/src/inbox/inboxSelection.ts`, `apps/web/src/v1/seam/goat2/inbox/InboxDecisionDetail.tsx`, `apps/web/src/v1/seam/goat2/{NotificationSettingsScreen.tsx,environment.ts}`, `apps/web/src/v1/threadNotifications.ts`, `apps/web/src/v1/components/DiskPressureNotificationCoordinator.tsx`, `apps/web/src/desktop/useDesktopBridges.ts`, `apps/web/src/app/{BotChat.tsx,workspaceParts.tsx}`):
       - Keep Owner Exception 1 (`docs/design/os-side-effects.md:67-69`): `botBannerOk` stays permission-gated (bot alerts still show when thread mode is off, silent, unless viewing that thread or focused on Inbox).
       - `threadsOnScreen` adds `ui.splitThreadId` (in `bots` mode) and the currently selected Inbox thread (in `inbox` mode, via new `apps/web/src/inbox/inboxSelection.ts` updated by `InboxDecisionDetail.tsx` and cleared on unmount, silencing both banner and sound for the selected item). Focusing Inbox suppresses OS banners and completion sounds for non-selected items without swallowing unviewed `needs_you` sound when sound mode is on.
       - `botBanner` upgrades to 16-hex FNV-1a hashed tags (`kit.tag(...)`), `silent: true`, `tracked: true`, and Windows `requireInteraction: env.windows()`; `threadBanner` enables Windows `requireInteraction` for both `input` and `completion`.
       - Sound preview passes `preferFallbackForDefault: true`; `playNotificationSound` runs a bounded (250 ms) `audioContext.resume()` when suspended (updating `scripts/v1-lift.d/notifications.txt` SHA-256).
       - `DiskPressureNotificationCoordinator` drops legacy `window.desktopBridge` fallback (updating `scripts/v1-lift.d/disk_usage.txt` SHA-256); `localMachineLabel` defaults unknown platforms to `"This computer"`; `useDesktopBridges` routes deep links via `openThreadPatch.ts`; `BotChat` sends `mark_read` on mount/arrival, focus return, and leave (`ratchet-allow react-effect-hooks`).
     - Mobile (`apps/mobile/src/features/agent-awareness/{foregroundNotificationBehavior.ts,notificationNavigation.ts}`, `apps/mobile/src/features/workspace/connection-surface.ts`): drive `onInboxScreen` from both `pathname === "/decisions"` and the active Home workspace tab (`isHomeInboxTabActive()` maintained by `useConnectionSurfaceTab` when `tab === "inbox"` on Home), so `needs_you` foreground alerts are suppressed when already viewing that exact `/threads/:env/:thread` or Inbox.
  4. **Defaults / Verification / Dogfooding**:
     - Red-first unit/integration tests across Rust (`goat2-host-kit`, `goat2-host-core`), Go (`pen/internal/relayserver`), Desktop (`apps/desktop`), Release (`scripts/release`), Web (`apps/web`), and Mobile (`apps/mobile` + `hermesRuntimeSafety.test.ts`).
     - Full gates: `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD`, Hermes iOS Simulator boot + screenshot evidence (`GOAT Dev iPhone`), and Grok 4.7 xhigh A-Gate & C-Gate reviews.
- **Slice N-1 (C4) Phase P 4-Layer Vertical Wiring Plan (2026-12-10, base `origin/goat2 @ daa25c34dd3`, revised after A-Gate R1):**
  1. **Contracts & Wire (`crates/goat2-contracts`, `packages/contracts-rs`, `crates/goat2-host-ws`, `crates/goat2-host-ports`, `crates/goat2-host-core`)**:
     - `crates/goat2-contracts/src/settings.rs`: add `TurnCompleteNotificationMode` (`Off | Unfocused | LongOnly | Always`, default `Unfocused`), `QuietHoursSettings { enabled: bool, start: String, end: String, timezone: Option<String> }`, and `HostNotificationSettings { quiet_hours: Option<QuietHoursSettings>, turn_complete_mode, phone_only_when_away: bool [default true], away_after_secs: u32 [default 60, clamped 5..=3600], held_escalation_secs: u32 [default 30, clamped 0..=300], mute_exempt_needs_you: bool [default true] }`. Add `notifications: HostNotificationSettings` to `HostSettings` (`#[serde(default)]`, `#[ts(as = "Option<HostNotificationSettings>", optional)]`) and mirror it in `FileSettings` / `read_file_settings` so older `settings.json` files decode cleanly.
     - `crates/goat2-contracts/src/subscribe/client_frame_settings_projects.rs` & `client_frame_impl.rs`: add `notifications: Option<HostNotificationSettings>` to `ClientFrame::UpdateSettings`; add fire-and-forget `ClientFrame::SetClientPresence { seq: u64, device_kind: ClientSurfaceKind /* Desktop | Web | Mobile */, focused: bool, visible: bool, mode: Option<String>, active_thread_ids: Vec<String>, selected_inbox_request_id: Option<String>, voice_active: bool, banners_deliverable: bool }` (`client_request_id() -> None` via `_ => None`, bypassing command lock & dedupe).
     - `crates/goat2-host-core/src/core/commands/execute_8_9_14.rs:171-214`, `crates/goat2-host-core/src/control/provider.rs:305-351`, `control/tests.rs`: explicitly destructure & apply `notifications` in `Command::UpdateSettings` (clamping `away_after_secs` `5..=3600` and `held_escalation_secs` `0..=300`, normalizing valid `HH:MM` quiet hours).
     - Regenerate `packages/contracts-rs/` via `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`; update `packages/goat2-client/src/settings.ts` (`DEFAULT_HOST_SETTINGS`) and `wire.ts` (`CommandFrame` excludes `"set_client_presence"`).
     - **Closed phone `UpdateSettings` allowlist (`crates/goat2-host-ws/src/ws/phone.rs`)**:
       - Exhaustively destructure EVERY field of `ClientFrame::UpdateSettings` (no `..` wildcard, matching `UpdateScheduledTask` at `phone.rs:1386-1416`, so any future field fails to compile until explicitly classified).
       - Allow under `PhoneFramePolicy::Scope("settings:write")` (from `AUTH_STANDARD_CLIENT_SCOPES`, `crates/goat2-contracts/src/phone.rs:279-298`) **ONLY WHEN** `machine.is_none()` AND `(notifications.is_some() || goat_bot_alerts.is_some())` AND every other settings field is `None` (`req_id` and `client_request_id` are frame metadata). Empty frames (`phone.rs:2517`), `machine: Some(_)`, and mixed frames (`notifications` + any other setting such as `computer_use_enabled`, `remote_live_access`, `provider_order`) remain `PhoneFramePolicy::LocalUiOnly`. Add `"notifications"` to `PERSON_ONLY_KEYS` next to `"goatBotAlerts"` in `crates/goat2-host-ports/src/control/settings.rs`.
       - Allow `ClientFrame::SetClientPresence` under `PhoneFramePolicy::SessionControl`. Add an explicit `ClientFrame::SetClientPresence` arm in `crates/goat2-host-ws/src/ws/mod.rs` (above the `_ => unsupported frame` wildcard at `ws/mod.rs:2270`) calling `WsHost::update_presence(conn_id, phone.is_some(), ...)`, and release in `Host::disconnect_ui(conn_id)`.
  2. **Core / Host Kit / Relay (`crates/goat2-host-kit`, `crates/goat2-host-store`, `crates/goat2-host-core`, `pen/internal/relayserver`)**:
     - Keep `host-core-inner-fields` (61/61), `host-core-inner-locks` (29/29), `host-core-internal-deps` (35/35), and `host-core-src-lines` net <= 0 by placing pure N-1 logic in `crates/goat2-host-kit` (layer 1):
       - `crates/goat2-host-kit/src/presence_registry.rs`: multi-client `PresenceRegistry` keyed by `conn_id` (`60s` desktop/web TTL, `30s` mobile TTL). Host enforces `is_phone => ClientSurfaceKind::Mobile` (a phone socket can never spoof desktop presence). `seq < last` is dropped; `seq == last` refreshes TTL; `seq > last` updates snapshot and TTL. `has_active_desktop(now)` is an OR across unexpired `Desktop | Web` connections with `focused && visible` (unfocused/minimized/hidden never holds; `Mobile` never counts as desktop; `voice_active` is recorded but never counts as viewing or suppresses unviewed `NeedsYou`). `disconnect(conn_id)` removes immediately and wakes `Doorbell` so held events flush if no active desktop remains.
       - `crates/goat2-host-kit/src/push/held_queue.rs`: pure `HeldQueue` (`HELD_EVENT_MAX = 32`, configurable `held_escalation_secs` default `30s`, `5m` max cap). Deduplicates by `(thread_id, request_id, kind)`. Priority order: `NeedsYou > TurnFailed > BotReply > TurnCompleted`. Overflow at 32: never evicts `NeedsYou` for a lower-priority event; non-`NeedsYou` evicts oldest strictly lower-priority item or drops incoming; `NeedsYou` evicts oldest non-`NeedsYou` item (if all 32 are `NeedsYou`, flushes oldest `NeedsYou` immediately rather than dropping). Single-send invariant: `cancel_request(thread_id, request_id)` (on `LogEvent::RequestResolved` in `host_publish.rs`) removes any matching held ask before `drain_due`; `cancel_thread_read(thread_id)` (on `attention::mark_read` in `bot/attention.rs`) cancels held `BotReply`/`TurnCompleted`/`TurnFailed` without cancelling unresolved `NeedsYou` asks. Owned inside `Doorbell`'s existing `State`.
       - `crates/goat2-host-kit/src/push/quiet_hours.rs`: IANA-aware Quiet Hours evaluator using `jiff` (already in `Cargo.lock` as `1.0.3` with `jiff-tzdb`, added to `[workspace.dependencies]` + `goat2-host-kit/Cargo.toml`) supporting `None`/`"local"` (host system zone), `"UTC"`, `±HH:MM`, and IANA zones with DST + midnight wrap (`22:00`–`08:00`). Edge cases: `start == end`, invalid `HH:MM`, or unknown timezone fail open (inactive). `mute_exempt_needs_you` (default `true`) exempts `NeedsYou` only (`BotReply`, `TurnCompleted`, `TurnFailed` are muted during quiet hours).
       - `crates/goat2-host-kit/src/push/silence.rs`: exact whole-reply silent-marker & triage parser (moved from `scheduled_tasks/quiet.rs` to lower `host-core-src-lines`). `is_silent_reply(text)` preserves existing `quiet.rs:33-44` behavior: matches raw trimmed whole replies equal (case-insensitive) to `"nothing_to_do"`, `"[NOTHING_TO_DO]"`, `"NO_REPORT"`, `"NO_REPLY"`, or starting with `"[SILENT]"` followed by EOF or whitespace (marker plus optional reason is silent; markers quoted inside code blocks or later in a reply are never matched). `parse_triage_decision(text)` (only for `StoredNotificationPolicy::ImportantUpdates`) checks for `<decision>DONT_NOTIFY</decision>` / `<decision>NOTIFY</decision>` strictly outside fenced/inline code blocks and only as the whole reply or standalone final line. `SilenceMarkerStreamHold` buffers up to 32 bytes while the prefix can still match a silent token (holding emission until either a non-matching character arrives or completion decides via `is_silent_reply`).
     - **Policy Composition across Desktop notifier, v1 quiet gates, and Doorbell**:
       1. Thread/bot eligibility: archived/quiet/snoozed threads stay silent (Desktop `ThreadNotificationCoordinator.logic.ts:78-85` + Host `card.archived_at.is_none()` / `silent_scheduled_bot_answer`). `goat_bot_alerts == Off` suppresses bot `BotReply`, `TurnCompleted`, and `TurnFailed` on Doorbell (preserving Owner Exception 1 for `NeedsYou`).
       2. Host `quiet_hours`: evaluated consistently on BOTH Host Doorbell (`jiff`) and Web/Desktop `coordinator.ts` (`Intl.DateTimeFormat` with explicit `timeZone` or `resolvedOptions().timeZone` for `None`/`"local"`, failing open on invalid zone/`start == end`), with `mute_exempt_needs_you` bypassing for `NeedsYou`.
       3. Host `turn_complete_mode` (`Off | Unfocused | LongOnly (>=60s) | Always`): evaluated on BOTH Desktop `coordinator.ts` (preserving v1's 5s `backgroundWake` grace under `Unfocused`) and Host Doorbell (`Off` suppresses `TurnCompleted` everywhere; `LongOnly` requires `turn_duration_ms >= 60_000`; `Always` notifies on other threads while still suppressing the currently viewed thread/selected Inbox item on a `focused && visible` connection).
       4. Desktop-active hold & OS lock/sleep override: on Doorbell, when `has_active_desktop(now)` is true and `held_escalation_secs > 0`, `Doorbell::worker` runs the OS `SystemProbe` via `tokio::task::spawn_blocking` BEFORE holding — if OS reports locked, asleep, headless (`None`), probe error/timeout, or HID idle `>= away_after_secs`, it overrides stale `focused: true` and sends immediately (never holds). When `has_active_desktop(now)` is false on `NeedsYou`, no OS probe is run and it sends immediately.
       5. Device local `NotificationMode` (`"off" | "notifications" | "sound" | "notifications-and-sound"`, via existing `hasDesktopNotifications` / `hasNotificationSound` in `apps/web/src/v1/threadNotifications.ts:16-21`) remains the final per-device presentation gate on Web/Desktop (Owner Exception 1 preserved).
     - N-0 C-Gate P2/P3 fix-forwards:
       - `crates/goat2-host-kit/src/presence.rs`: reject `XDG_SESSION_ID` starting with `'-'`; run OS probe via `spawn_blocking` from `doorbell.rs`.
       - `crates/goat2-host-core/src/bot/routing.rs`: exclude `RequestKind::UsageLimit` in `opened` (`:135`) and `unrouted` (`:434`) restart-reconcile paths.
       - `crates/goat2-host-store/src/store/mod.rs` & `doorbell.rs`: add `ThreadStore::local_open_asks_count(&self) -> u32` (zero `ThreadCard` clones when `InboxFeed` is mid-coalesce).
     - **End-to-end `PushKind::TurnCompleted` / `PushKind::TurnFailed` (Rust + Pen Relay + Mobile)**:
       - `crates/goat2-host-kit/src/push/sign.rs`: add `TurnCompleted` (`"turn_completed"`) and `TurnFailed` (`"turn_failed"`); keep `pen-push/1` and `pen-push/2` signing wire bytes unchanged.
       - `pen/internal/relayserver/{push_provider.go,push_http.go,push_jwt.go,push.go,push_apns.go,push_fcm.go}`: add `PushKindTurnCompleted`, `PushKindTurnFailed`, `ValidPushKind(kind)`; give `PushService.message` distinct bodies (`"Turn finished"`, `"Turn failed"`) and a `<= 64`-byte per-thread `CollapseID` (`"goat-turn:" + threadID` when `<= 64` bytes, `"goat-turn:" + hex(sha256(threadID)[:16])` for longer thread IDs, fallback `eventID` when `threadID == ""`) instead of shared `"goat-bot-reply"` (satisfying `pushValidateMessage`'s 64-byte cap on APNs and FCM); keep `PushKindNeedsYou` on per-`event_id` (never overwriting another approval); keep 3s coalescing on `PushKindBotReply` only; map `turn_completed`/`turn_failed` on FCM to dedicated `"turn_updates"` Android channel with the same `<= 64`-byte `collapse_key`/`tag`.
       - `apps/mobile/src/features/agent-awareness/{doorbell.ts,foregroundNotificationBehavior.ts,pushChannels.ts}`: support `"turn_completed"` / `"turn_failed"` in `DoorbellKind` (routing tap to `/threads/:env/:thread`), register Android `"turn_updates"` channel, and suppress foreground alerts when viewing that exact thread.
  3. **Clients & UI (`packages/goat2-client`, `packages/v1/client-runtime`, `apps/web`, `apps/mobile`)**:
     - `packages/goat2-client`: add `setClientPresence(...)` on `HostClientCore` (monotonic `seq`, cached and re-sent in `resubscribeAfterOpen` — **0 lines** added to `apps/web/src/host/client*`).
     - Web (`apps/web`): add `subscribeActiveInboxThread` in `apps/web/src/inbox/inboxSelection.ts` and `isVoiceActive`/`subscribeVoiceActivity` in `apps/web/src/voice/voiceCapture.ts`; add pure TS `apps/web/src/notifications/clientPresence.ts` started from the existing `useEffect` in `ThreadNotifications.tsx` (**0 new `useEffect`s**, `react-effect-hooks` unchanged); wire host `quiet_hours` & `turn_complete_mode` into `coordinator.ts`; extend `NotificationSettingsScreen.tsx` + `NotificationsPage.tsx` + `notificationPrefs` + all **9 locale** `settings.notifications.json` files with Quiet Hours, Phone-away / desktop-hold delivery, and Turn-completion controls.
     - Mobile (`apps/mobile` + `packages/v1/client-runtime/src/goat2/`): fix `homeInboxTabActive` unmount cleanup in `apps/mobile/src/features/workspace/connection-surface.ts`; send `set_client_presence` (`deviceKind: "mobile"`) over Pen WS; expose host `notifications` settings read & write via `packages/v1/client-runtime/src/goat2/` (`SubscribeSettings` projection + narrow `UpdateSettings` using `settings:write`) and add Quiet Hours / Phone Delivery / Turn Completion controls to `SettingsNotificationsRouteScreen.tsx` using Hermes-safe `Intl.DateTimeFormat().resolvedOptions().timeZone`.
  4. **Defaults / Verification / Dogfooding**:
     - Red-first unit/integration tests across Rust (`goat2-contracts`, `goat2-host-kit`, `goat2-host-ws`, `goat2-host-core`), Go (`pen/internal/relayserver`), `@goat2/client`, Web (incl. 9-locale `catalogs.test.ts`), and Mobile (incl. `hermesRuntimeSafety.test.ts`).
     - Full gates: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo check --workspace --all-targets --locked`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD`, Release Hermes iOS Simulator boot (`GOAT Dev iPhone`), live Web UI E2E (`aside exec` Light & Dark, 0 console errors), and Grok 4.7 xhigh A-Gate & C-Gate reviews.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/fc84501b` (PR #4856) | Cross-surface notifications lane | Slice N-0 landed on `goat2` | Merged on `origin/goat2` (2026-12-10) |
| `goat/fc84501b-n1` (PR #4885) | Cross-surface notifications lane | Slice N-1 landed on `goat2` | Merged on `origin/goat2` (2026-12-10) |
| `goat/0e15d9f4` (PR #4931) | Cross-surface notifications lane | Slice N-2 landed on `goat2` | Merged on `origin/goat2` (2026-12-10) |
| `goat/804f5218` | Cross-surface notifications lane | Slice N-2b mobile dismiss & badge sync | Base `ad347e3bba3` (2026-12-10) |

## Verification Proofs

### Slice N-0 (landed via PR #4856)
- All Rust, Go, TypeScript, Web, Desktop, Release, Mobile/Hermes (`GOAT Dev iPhone` Release boot, `JS_ERRORS=0`), live Web UI (`aside exec`, 0 console errors), ratchets (`file-lines-over-1000: 0/0`), v1-lift, layers, i18n, discipline, and Grok 4.7 xhigh C-Gate (`VERDICT: PASS`) passed prior to merge.

### Slice N-1 (implemented on `goat/fc84501b-n1`)
- `scripts/disk-preflight.sh` -> exit `0` (`988 GB free`, `kache 2.4.0` daemon ok) on `daa25c34dd3`.
- A-Gate (Grok 4.7 xhigh): Round 1 (6 P1s) and Round 2 (2 P1s: `<= 64`-byte `CollapseID` hash fallback and existing `NotificationMode` literals) all resolved and implemented directly across contracts, host, relay, client core, Web, and Mobile.
- Rust:
  - `cargo fmt --check` -> exit `0`.
  - `cargo test -p goat2-contracts --test generated` -> **6/6 passed** (`packages/contracts-rs` regenerated & in sync).
  - `cargo test -p goat2-host-kit --lib -- presence push` -> **28/28 passed** (`presence_registry`, `held_queue`, `quiet_hours` IANA/DST/midnight-wrap, `silence` whole-reply + code-block stripping + 32B stream hold, `XDG_SESSION_ID` flag hardening).
  - `cargo test -p goat2-host-ports --lib -- push::doorbell` -> **11/11 passed** (host-free doorbell moved to `goat2-host-ports`, including `n1_hold_cancel_lock_override_and_turn_complete`).
  - `cargo test -p goat2-host-ws --lib -- phone_update_settings_allows_only_notification_fields_under_settings_write phone_frame_policy` -> **4/4 passed** (closed exhaustive 46-field `UpdateSettings` allowlist under `settings:write`).
  - `cargo test -p goat2-host-core --lib -- bot::routing::tests::usage_limit_never_rings_doorbell_and_badge_hint_counts_open_asks` -> **1/1 passed** (`UsageLimit` excluded on both live publish & restart reconcile; zero-clone `local_open_asks_count()`).
  - `cargo clippy -p goat2-contracts -p goat2-thread-store -p goat2-host-kit -p goat2-host-store -p goat2-host-ports -p goat2-host-ws -p goat2-host-core --all-targets -- -D warnings` -> exit `0`.
  - `cargo check --workspace --all-targets --locked` -> exit `0`.
- Go Pen Relay:
  - `(cd pen && test -z "$(gofmt -l internal/relayserver/)" && go vet ./internal/relayserver/... && go test ./internal/relayserver/... -run "TestPush|TestAPNs|TestFCM")` -> **PASS** (`turn_completed`/`turn_failed`, `<= 64`-byte `pushTurnCollapseID` with SHA-256 fallback, `"turn_updates"` Android channel).
- TypeScript / Web / Client Core / Mobile:
  - `pnpm -r typecheck` -> exit `0` across all workspace packages.
  - `pnpm --filter @goat2/client test` -> **78/78 files, 614/614 tests passed** (including `quietHours.test.ts` and `setClientPresence` reconnect replay).
  - `pnpm --filter @goat/client-runtime exec vp test run src/goat2/notificationsMethods.test.ts` -> **3/3 passed**.
  - `pnpm --filter @goat2/web exec vitest run src/notifications/quietHoursCoordinator.test.ts src/notifications/clientPresence.test.ts src/v1/seam/goat2/notifications.test.ts src/v1/seam/goat2/notificationSettings.test.tsx src/i18n/catalogs.test.ts` -> **5/5 files, 70/70 tests passed** (9-locale i18n parity verified).
  - `pnpm --filter @goat/mobile exec vp test run src/features/agent-awareness/doorbell.test.ts src/features/agent-awareness/pushChannels.test.ts src/features/agent-awareness/foregroundNotificationBehavior.test.ts src/features/agent-awareness/mobilePresence.test.ts src/features/agent-awareness/notificationNavigation.test.ts src/hermesRuntimeSafety.test.ts` -> **6/6 files, 48/48 tests passed** (`hermesRuntimeSafety.test.ts` 4/4 passed).
- Ratchets & Hygiene:
  - `pnpm check:ratchets` -> exit `0` (`host-core-src-lines: 159001 / 159252`, `rust-file-lines-over-1000: 219 / 219`, `file-lines-over-1000: 0 / 0`, `web-v1-inward-imports: 0 / 0`, `device-action-and-frame-parity: 0 / 0`, `react-effect-hooks: 169 / 169`, `host-core-inner-fields: 61 / 61`, `host-core-inner-locks: 29 / 29`, `host-core-internal-deps: 35 / 35`, `host-client-lines: 178 / 178`, `os-side-effect-apis: 0 / 0`, `unlocked-spawns-and-pipes: 0 / 0`).
  - `python3 scripts/v1-lift.py --check`, `python3 scripts/check-layers.py --manifests`, `pnpm check:i18n` -> all exit `0`.
- Live Verification & C-Gate Fixes:
  - Live Web UI E2E (`aside exec` on prototype server, Dark & Light themes): caught & fixed `NotificationPrefs.changed()` missing `hostNotifications` diff, `FakeHost` dropping `notifications` in `update_settings`, and `w-28` -> `w-36` time input width clipping AM/PM. Re-verified all 5 checks passing with real clicks, zero clipping, 0 console errors, 0 uncaught errors, 0 failed requests (`n1-web-settings-dark.png`, `n1-web-settings-light.png`).
  - Release Hermes iOS Simulator (`GOAT Dev iPhone`): built with `PEN_CHANNEL=release apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh ios` and `node scripts/mobile-testflight.ts --simulator --variant production --build-number 9991`, booted & navigated to Settings › Notifications via Phone Use (`screen.phone()`), verified `APP_RUNNING_MATCHES=1`, `POST_NAV_JS_ERRORS=0`, captured `n1-ios-simulator.png`, shut down simulator, cleaned build scratch.
  - C-Gate Round 1 (Grok 4.7 xhigh) fixed both P1s + 2 P2s: bounded cancel tombstones + inbound-queue eviction in `Doorbell::cancel_request`/`cancel_thread_read` (plus 1s real-hold flush test in `doorbell_tests.rs`), 750ms `probe_idle` timeout, `OutputGate::is_viewing_thread` suppression even when `phone_only_when_away` is false, and 60s `turnCompleteMode === "long_only"` run-duration enforcement in `apps/web/src/notifications/coordinator.ts` (tested in `quietHoursCoordinator.test.ts`).
  - C-Gate Round 2 (Grok 4.7 xhigh on `dcfc982ac18`): **VERDICT: PASS** (0 P0, 0 P1).
  - Post-review merge with `origin/goat2 @ 32c2eb4c6e8`: closed `blocked_browser_hosts` in `ws/phone.rs`, reconciled `control/settings.rs` key array lengths (`28`/`47`/`47`), resolved `packages/goat2-client/src/index.ts` (`993` lines <= 1000), synced 14 mobile catalog hash entries across all 9 locales (`src/i18n/catalogs.test.ts` 8/8 passed), updated `SettingsNotificationsRouteScreen.test.tsx` (`src/features/settings/` 53/53 files, 464/464 tests passed), and added canonical `set_client_presence` + `HostSettings.notifications` fixtures in `goat2-contracts` (`generated` 6/6, `roundtrip` 45/45).
- `NOT RUN:` full cross-platform CI matrix (`scripts/ci-full.sh`, deferred to coordinator wave after PR fast CI).

### Slice N-2 (cross-device dismiss & badge sync, branch `goat/0e15d9f4`, base `5d3a917e1ae`)

Decisions (A-Gate R1 Grok 4.7 xhigh FAIL 4 P1; R2 Grok hit "usage balance exhausted", R2 gpt-6.1-terra xhigh FAIL 4 P1; all eight folded, two-round cap reached):
- Contract: unsolicited `HostFrame::NotificationDismissed {sequence, threadId, requestId?, reason: request_resolved|thread_read, threadOpenAsks, badgeCount?}` (`crates/goat2-contracts/src/subscribe/host_frame_status.rs`), sent only to connections that sent `set_client_presence` (older clients never see it; the TS client ignores unknown types anyway).
- Host: `DismissHub` (`crates/goat2-host-kit/src/notification_dismiss.rs`) lives inside `PresenceRegistry` (0 new `Inner` fields). `crates/goat2-host-ports/src/push/dismiss.rs` `Settle` runs on live `RequestResolved` lines (`publish_inner`, ring only) and on `mark_read` (frame only when the read mark moved). The doorbell ring block moved to `crates/goat2-host-ports/src/push/ring.rs` unchanged, so `host-core-src-lines` went 158979 -> 158945.
- Phone dismiss: `PushKind::Dismiss`; `crates/goat2-host-kit/src/push/phone_threads.rs` tracks per thread delivered / in-flight / pending / queued / generation. Registration shares the doorbell's last cancel-check lock; an alert queued before its thread settled is skipped; a settle during an in-flight send queues the dismiss after delivery; a newer alert supersedes a queued dismiss; a dismiss retires the thread only when the relay's `PushNotifyResult` shows no rate-limited or unavailable device (else retried with the same event id). Overflow eviction and `cancel_thread_read` never drop a dismiss. One dismiss per delivered alert bounds APNs use.
- Relay (`pen/internal/relayserver`): `dismiss` needs `threadId` + `badgeHint`; APNs badge-only (`aps: {badge}`, push-type alert, priority 5, `apns-expiration: 0`, collapse `goat-badge`); alerts carry `interruption-level` (needs_you `time-sensitive`, others `active`; iOS treats time-sensitive as active without the entitlement); FCM dismiss is data-only, priority NORMAL, collapse `goat-dismiss:<thread>`.
- Desktop: `apps/desktop/src/notifications/desktopNotificationService.ts` + `desktopNotificationIpc.ts` (retain by id, macOS same-content redraw guard, Windows `timedOut` retainer, dismiss by thread and kind, clicks queued until the renderer sends `NOTIFICATION_CLICK_READY`, routed to another live window when the owner is gone). Loaded as its own chunk from `mainIpcHandlers.ts`; `main.ts` stays 999 lines, `preload.cts` 976. Tray tooltip appends "Needs you N".
- Web: `watchNotificationDismissed` in `@goat2/client`; `apps/web/src/notifications/coordinator.ts` closes reply/completion banners on `thread_read` and ask banners when `threadOpenAsks` is 0, and forwards to the desktop service; `ThreadNotifications.tsx` routes desktop banners through `goat2Desktop`.
- Mobile production code split to N-2b (needs a Mac simulator screenshot): background silent push that removes delivered notifications, foreground `notification_dismissed` handling, two-count badge (`SilentBadgeSync`).

Verification (this machine, Linux):
- `cargo test -p goat2-contracts --test generated --test roundtrip --test n2_notification_dismissed` -> 6/6, 45/45, 3/3 (roundtrip also needed three client_frame fixtures missing on base: `account_join_answer`, `screen_tab_favicon`, `surface_icon_url`).
- `cargo test -p goat2-host-ports --lib push::` (doorbell 15/15 incl. 4 dismiss tests, dismiss 2/2); `cargo test -p goat2-host-kit --lib push notification_dismiss`; `cargo test -p goat2-host-ws --lib notification_dismissed` 1/1 (red with the forwarder disabled); `cargo test -p goat2-host-core --lib -- bot::routing bot::attention bot::work_ledger bot::pool_brain push::` 105/105.
- `cargo clippy -p goat2-contracts -p goat2-host-kit -p goat2-host-ports -p goat2-host-ws -p goat2-host-core --all-targets --no-deps -- -D warnings`, `cargo fmt --all --check` -> exit 0.
- `(cd pen && go vet ./internal/relayserver/... && go test ./internal/relayserver/...)` -> ok.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `python3 scripts/check-layers.py --manifests` -> exit 0.
- Desktop `node --test "src/**/*.test.ts"`: 1343 pass, 2 fail, both failing on base too (`bootBundle.test.ts` budget: base 203744 B, this branch 205287 B; `ScreenRelay.test.ts` favicon). Web `vitest run src/notifications/`: `prefs.test.ts` defaults case fails on base too.
- NOT RUN: macOS/Windows desktop OS notification smoke (Linux machine), APNs/FCM against real gateways, mobile simulator (no mobile code), full CI matrix.

### Slice N-2b (mobile dismiss & badge sync, branch `goat/804f5218`, base `ad347e3bba3`)

Decisions (A-Gate R1/R2 & C-Gate R1/R2 via `codex / gpt-6.1-terra` xhigh, two-round caps reached, all P1 findings folded):
- Host ordering (`crates/goat2-host-kit/src/notification_dismiss.rs`): replaced `AtomicU64` + unlocked `broadcast::Sender::send` in `DismissHub::emit` with a `std::sync::Mutex<u64>` guarding both sequence allocation and broadcast emission so concurrent emitters always deliver strictly monotonic sequences.
- Client runtime (`packages/v1/client-runtime/src/goat2/wire.ts`, `notificationsMethods.ts`): decoded `HostFrame::NotificationDismissed` into a `notificationDismissals` stream with a bounded 32-frame early buffer (plus `consumeNotificationDismissalsOverflow()` overflow flag) and exposed `subscribeDismissals` / `consumeDismissalsOverflow` via `GOAT2_NOTIFICATIONS_METHODS`.
- Push decoding & foreground suppression (`apps/mobile/src/features/agent-awareness/doorbell.ts`, `foregroundNotificationBehavior.ts`): inspected all three platform payload locations (`content.data`, iOS direct APNs `trigger.payload`, Android FCM `trigger.remoteMessage.data`) via `notificationDataCandidates()`, added `decodeSilentDismissPush()` / `silentDismissFromNotification()` (parsing bounded `0..=1_000_000` badge hints and optional `seq`/`sequence`), and unconditionally suppressed OS banner/list/sound/auto-badge presentation for `kind === "dismiss"` payloads.
- Dismiss coordinator & fail-closed reconciliation (`apps/mobile/src/features/agent-awareness/notificationDismissSync.ts`, `mobileNotificationDismissRuntime.ts`, `notificationNavigation.ts`):
  - Mounted `startMobileNotificationDismissSync` once in `useAgentNotificationNavigation`, attaching `subscribeDismissals` via `Stream.merge` on each live `EnvironmentSupervisor` session BEFORE emitting `set_client_presence` (fixing cold-start and reconnect presence/dismiss drop) and consuming early-buffer overflow flags.
  - Handles live WS `NotificationDismissed` (exact sequence dedup without dropping distinct concurrent same-thread `requestId` events, stale-sequence badge fencing, live revalidation against loaded feed/shells, initial & mid-stream sequence gap detection, immediate disconnect `sessionEpoch` invalidation and per-item epoch checks) and silent APNs/FCM `dismiss` pushes (bounded 256-entry `eventId` dedup, fail-closed live revalidation when connected, Unix-second vs ms date normalization, fail-closed missing `environmentId` when multiple environments are paired).
  - Authoritative reconciliation (`syncAuthoritativeState`) uses monotonic sync generations without mutating `connectedEnvs` or `sessionEpoch`, requires complete loaded feed (`handoffsTotal` + `handoffs`) and live environment shells before clearing thread-level open-ask doorbells or updating summary badge counts, supports `decodeRemoteMachineThreadId`, and never splits `threadIdentifier` on `:`.
  - Platform-safe badge sync: iOS calls `setBadgeCountAsync(count)` including `0`-clear (swallowing errors without poisoning `lastAppliedBadge`, using `Math.max` across disconnected host hints); Android skips `setBadgeCountAsync` so Expo's `BadgeHelper.cancelAll()` never destroys ongoing `t3-agent-activity` Live Updates or leaves stale `ShortcutBadger` counts. Native Android background `AgentMessagingService` FCM dismiss and `ShortcutBadger`-free badge updates remain scoped to N-3.

Verification (base `ad347e3bba3`, branch `goat/804f5218`):
- Rust (`goat2-host-kit`): `cargo fmt --check`, `cargo clippy -p goat2-host-kit --all-targets -- -D warnings`, `cargo test -p goat2-host-kit --lib notification_dismiss` -> **4/4 passed** (incl. `concurrent_emitters_deliver_strictly_monotonic_sequences`); `dSYM = 0`.
- TypeScript / Mobile unit & safety suites:
  - `pnpm --filter @goat/client-runtime exec vp test run src/goat2/wire.test.ts src/goat2/notificationsMethods.test.ts` -> **2/2 files, 33/33 tests passed**.
  - `pnpm --filter @goat/mobile exec vp test run src/features/agent-awareness/ src/hermesRuntimeSafety.test.ts` -> **14/14 files, 113/113 tests passed** (incl. 11 new `notificationDismissSync.test.ts` tests and 4/4 `hermesRuntimeSafety.test.ts`).
  - `pnpm --filter @goat/mobile exec vp test run src/colorClassCoverage.test.ts src/reactCompilerCoverage.test.ts src/i18n/catalogs.test.ts` -> **1,755/1,759 passed**; 0 violations/bailouts in any N-2b file (only 4 pre-existing failures on untouched `apps/mobile/src/features/connection/MobileAccountSignInCard.tsx` from base `ad347e3bba3`).
  - `pnpm --filter @goat/client-runtime typecheck`, `pnpm --filter @goat/mobile typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` (`react-compiler-bailouts: 0/0`, `host-core-inner-locks: 29/29`, `file-lines-over-1000: 0/0`, `casts-to-any: 0/0`), `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> all exit `0`.
- Live iOS Simulator (Release Hermes `GOAT2Dev.app`, `APP_VARIANT=development`, `PEN_CHANNEL=dev`):
  - Built `GoatPen.xcframework` (`dev` channel) and Release `GOAT2Dev.app` (`xcodebuild -configuration Release -sdk iphonesimulator`), installed on shared `GOAT Dev iPhone`, paired to an isolated scratch seeded `GOAT Dev` host (`scripts/mobile-paired-e2e.ts --platform ios --device "GOAT Dev iPhone" --route settings/notifications`), verified Settings › Notifications populated with live host controls (`Delivery & quiet hours`, `Finished turns`, `Desktop grace before phone alert`), ran live >18s with `0` crashes and `0` JS errors, captured screenshot evidence, shut down simulators, and cleaned scratch/DerivedData.
- `NOT RUN:` Android native Gradle compile/emulator E2E (JDK 21 unavailable on host; native Android background FCM dismiss deferred to N-3), live APNs/FCM gateway push delivery, full cross-platform CI matrix (`scripts/ci-full.sh`).

## Open Gaps

1. N-3 through N-5 (native Android background `AgentMessagingService` FCM dismiss & `ShortcutBadger`-free badge sync, 5-OS native hardening, alert-storm/incident inbox, E2EE NSE & inline actions).
