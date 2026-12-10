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
  - Windows: `reg query` of `PushNotifications\ToastEnabled` (all apps) and
    `Notifications\Settings\<AppUserModelID>\Enabled` (GOAT); an absent value is the default (on); reg not running is
    `unknown`. Focus Assist is not read, and the granted copy says it can still hold banners.
  - Linux: `gdbus` `GetServerInformation` on `org.freedesktop.Notifications` (no server means `unavailable`),
    then GNOME `show-banners` (false means `muted`, Do Not Disturb). The per-app GNOME switch is not read.
  - Electron's `Notification.isSupported()` false is `unavailable` / `unsupported`, kept apart from the OS answer.
- Open settings: macOS `x-apple.systempreferences:com.apple.Notifications-Settings.extension`, Windows
  `ms-settings:notifications`, Linux the current desktop's tool first (`systemsettings kcm_notifications`,
  `gnome-control-center notifications`, `xfce4-notifyd-config`, `cinnamon-settings notifications`). Children get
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
- NOT RUN: the probes on real Windows and Linux desktops (unit tests feed recorded `reg` / `gdbus` / `gsettings`
  replies); the macOS settings URL opened from a packaged build; full cross-platform CI (`scripts/ci-full.sh`).

## Next

- macOS authorization status needs a native probe (helper or addon calling `getNotificationSettings`).
- Windows Focus Assist and the GNOME per-app switch are not read yet.
