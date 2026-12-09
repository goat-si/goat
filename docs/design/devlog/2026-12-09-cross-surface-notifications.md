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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/fc84501b` | Cross-surface notifications lane | Slice N-0 C-Gate PASS (`19674b832e6`); ready for Hermes simulator gate & PR | `19674b832e6` (2026-12-09) |

## Verification Proofs

- `scripts/disk-preflight.sh` -> exit `0` (`kache 2.4.0` daemon ok).
- `cargo fmt --check` -> exit `0`.
- `cargo clippy -p goat2-host-kit -p goat2-host-core --all-targets -- -D warnings` -> exit `0`.
- `cargo check --workspace --all-targets --locked` -> exit `0`.
- `cargo test -p goat2-host-kit --lib` -> exit `0` (`160 passed, 0 failed`).
- `cargo test -p goat2-host-core --lib -- push::doorbell bot::routing::tests::usage_limit_never_rings_doorbell_and_badge_hint_counts_open_asks` -> exit `0` (`11 passed, 0 failed`).
- `(cd pen && test -z "$(gofmt -l internal/relayserver/)" && go vet ./internal/relayserver/... && go test ./internal/relayserver/...)` -> exit `0` (`ok github.com/goat-si/goat/apps/pen/internal/relayserver`).
- `pnpm -r typecheck` -> exit `0`.
- `pnpm check:ratchets` -> exit `0` (`host-core-src-lines 165019 / 165331`, `os-side-effect-apis 0/0`, `unlocked-spawns-and-pipes 0/0`, `crate-layer-violations 0/0`, `react-effect-hooks 183/183`).
- `python3 scripts/v1-lift.py --check` -> exit `0` (`1571 lifted, 228 bridges, 68 externals, 0 problems`).
- `python3 scripts/check-layers.py --manifests` -> exit `0` (`49 crates, 0 without a layer, 0 layer violations`).
- `pnpm check:i18n` -> exit `0` (`9 languages, 8047 keys, 0 missing keys, 0 problems`).
- `node scripts/check-discipline.ts 9036d9bec1cf885635d281f839284e36d3d87b12 19674b832e62e5801aaa0e194644afa57a60d539` -> exit `0` (`discipline: 0 finding(s)`).
- `pnpm --dir apps/web exec vitest run --project unit --project unit-compiled src/v1/seam/goat2/notifications.test.ts src/v1/seam/goat2/notificationSettings.test.tsx src/notifications/prefs.test.ts src/desktop/useDesktopBridges.test.ts src/v1/seam/goat2/inbox/InboxScreen.test.tsx src/bot-home/BotChat.test.tsx` -> exit `0` (all passed).
- `node --experimental-strip-types --test apps/desktop/src/notifications/desktopPlatformIdentity.test.ts apps/desktop/src/ipc/ipcChannels.test.ts scripts/release/windows-nsis-update.test.ts scripts/release/linux-desktop-wrapper.test.ts` -> exit `0` (all passed).
- `pnpm --dir apps/mobile exec vp test run src/features/agent-awareness/ src/hermesRuntimeSafety.test.ts` -> exit `0` (`12 files, 93 passed`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- Formal C-Gate independent review (Grok 4.7 xhigh, `19674b832e6`) -> `VERDICT: PASS` (0 P0, 0 P1; 3 P2s and 4 P3s logged for Slice N-1 fix-forward).
- `NOT RUN:` Live Windows NSIS installer / Action Center toast test and live Linux GNOME/KDE/headless tray test (macOS lane host; covered by unit/contract tests); full `apps/desktop` suite has a pre-existing unrelated failure in `src/updates/applyVerifiedUpdate.test.ts:715`.

## Open Gaps

1. Boot `GOAT Dev iPhone` Hermes Release simulator on final PR head, verify live UI past splash screen with 0 JS errors via GOAT Phone Use, and attach screenshot via `scripts/pr-evidence-upload.sh` after opening PR.
2. Slice N-1 fix-forward items from C-Gate P2/P3 notes:
   - Skip `presence.idle_for()` when `ev.kind == PushKind::NeedsYou` and offload Linux `loginctl` probing off the doorbell async task (plus validate `XDG_SESSION_ID` does not start with `-`).
   - Exclude `RequestKind::UsageLimit` in `bot/routing.rs` restart-reconcile (`unrouted`/`opened`) path as well.
   - Avoid cloning all cards in `HostOutputGate::badge_hint` when `InboxFeed` is mid-coalesce.
   - Clear `homeInboxTabActive` on `useConnectionSurfaceTab` unmount.
3. Follow-up slices N-1 through N-4 (cross-device read/dismiss sync, OS notification settings/channels, mobile deep-link/interruption upgrades, desktop badge/focus parity).
