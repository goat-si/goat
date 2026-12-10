# Cross-Surface Notifications N-3: desktop OS notification status and settings link

Base: `origin/goat2` at `97814a7b8c` (2026-12-10). Follows [2026-12-09-cross-surface-notifications.md](./2026-12-09-cross-surface-notifications.md).

## Problem

Settings › Notifications only read the renderer's `Notification.permission`. In the desktop app that value
comes from Electron's session permission handler and is always `granted`, whatever the OS says, so a person
whose OS blocks GOAT saw nothing wrong. `openSystemSettings("notifications")` was macOS only and used the legacy pane id.

## Change

- `apps/desktop/src/notifications/desktopNotificationStatus.ts` (new, lazy chunk): one status per platform with only
  what that platform can read.
  - macOS: Electron 45 does not expose `UNUserNotificationCenter`, so the answer is `unknown` / `os-unreadable`.
  - Windows: asks the OS through PowerShell for `ToastNotificationManager.CreateToastNotifier(<AppUserModelID>).Setting`
    (Enabled, DisabledForApplication, DisabledByManifest, DisabledForUser, DisabledByGroupPolicy); any other output,
    a failure or an AppUserModelID that is not a plain id is `unknown`. Focus Assist is not read, and the granted copy
    says it can still hold banners.
  - Linux: never `granted` (nothing there says GOAT's own banners are allowed). `unavailable` / `no-server` only
    when `gdbus` `GetServerInformation` fails with the bus's `ServiceUnknown` / `NameHasNoOwner`; `muted` only on
    GNOME when `show-banners` is false; otherwise `unknown`.
  - Electron's `Notification.isSupported()` false is `unavailable` / `unsupported`, kept apart from the OS answer.
- Open settings: macOS `x-apple.systempreferences:com.apple.Notifications-Settings.extension`, Windows
  `ms-settings:notifications`, Linux only the current desktop's tool (`systemsettings kcm_notifications`,
  `gnome-control-center notifications`, `xfce4-notifyd-config`, `cinnamon-settings notifications`), and no
  button on a desktop it does not know. A launch that exits nonzero within 1.5 s counts as not opened. Children get
  the host identity variables stripped and `windowsHide`.
- IPC: `goat2:notification-status` and `goat2:open-notification-settings`, handled in the already lazy
  `desktopNotificationIpc.ts` behind `trustedInvoke`; the boot chunk only lists the two channels.
- Web: `SystemNotificationsRow` in the Notifications screen (desktop only, re-read on window focus), states
  granted / denied (system off, app off) / muted / unavailable / unknown / read failed, copy in all 9 locales.

## Verification (Node 26.12.1, this branch)

- Boot chunk: 197,209 B before, 197,591 B after (+382 B, budget 200,000 B); `desktopNotificationStatus.ts` is listed
  as lazy in `bootBundle.test.ts`.
- `apps/desktop` `pnpm test` (includes `bootBundle.test.ts`, `ipcChannels.test.ts`, new probe and IPC tests): 0 failures.
- `apps/web` Vitest `systemNotificationsRow.test.tsx`, `notificationSettings.test.tsx`: 0 failures.
- `pnpm -r typecheck`, `pnpm check:i18n` (0 missing, 0 problems), `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts`: see the PR for the exact head.
- Review: Codex gpt-6.1-terra xhigh round 1 blocked on two P1s (Linux reported `granted` from a running server;
  Windows read `reg` exit 1 as enabled) and two P2s (any gdbus failure as no server; spawn as proof of opening); all four
  are fixed as described above.
- Playwright `apps/web/e2e/notifications-os-status.spec.ts` (stub desktop bridge, Light and Dark): 2 passed.
- NOT RUN: the probes on real Windows and Linux desktops (unit tests feed recorded PowerShell / `gdbus` / `gsettings`
  replies); the macOS settings URL opened from a packaged build; full cross-platform CI (`scripts/ci-full.sh`).

## Next

- macOS authorization status needs a native probe (helper or addon calling `getNotificationSettings`).
- Windows Focus Assist and the GNOME per-app switch are not read yet.
