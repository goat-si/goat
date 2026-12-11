# Five-platform notification audit (2026-12-11)

## Goal

The owner had never seen the OS notification prompt on a phone, and bot alerts stayed silent with bot alerts turned on.
Audit notification permission and delivery on macOS, Windows, Linux, iOS, Android and the web, and fix every real
defect with a regression that failed first.

## Baseline

`origin/goat2` at `552e2015e14`. Branch `goat2_fix-notifications-5os-audit`.

## Findings

| Platform | Area | Finding | Result |
|---|---|---|---|
| iOS, Android | Local alerts from GOAT 2 computers | `goatBotLocalAlerts.ts` started only when a computer advertised `goatBotAttention`; the GOAT 2 session (`packages/client-runtime/src/goat2/session.ts` initial config) never advertises it and has no `channel.listBotAttention`, so a phone paired to a GOAT 2 computer posted no local alert at all. | FIXED: alerts from the live GOAT 2 thread list (`apps/mobile/src/features/agent-awareness/liveThreadAlerts.ts`) |
| iOS, Android | First permission prompt | The prompt ran only while pairing, when the computer advertised a push gateway (`penPushRuntime.ts`), or from the bot alert switch; local alerts checked `granted` and returned. | FIXED: asked once when a paired computer is connected with the app in front (`notificationPermissionPrompt.ts`) |
| iOS, Android | Settings status | `useNotificationPermissionStatus.ts` reported a never-asked phone as `disabled`, so Settings sent the person to system settings, where iOS does not list the app until it asks. | FIXED: `undetermined` status with Allow notifications |
| iOS, Android | Computer delivery settings | Saving them on the phone never asked for OS permission. | FIXED: asks when the phone never asked |
| iOS, Android | Test notification | None. | ADDED: Send test notification |
| Android | Channels before prompt | Push channels are created before any prompt or token read; the new prompt waits on the same signal (`pushChannelsReady.ts`, moved out of the push registrar so screens can wait on it). | OK |
| iOS, Android | Foreground and taps | `foregroundNotificationBehavior.ts` silences the thread on screen and needs-you on the Inbox; doorbell taps route per `doorbell.ts`; iOS badge sync in `notificationDismissSync.ts`. New local alerts carry the doorbell shape, so all of this applies to them. | OK |
| macOS | Status, deep link, click | Status reports `unknown` (Electron exposes no authorization state); Settings opens the Notifications pane; a click reveals (restore, show, focus) and routes. | OK |
| Windows | AUMID | Process AUMID equals the installer's registry `AppUserModelId` key and Start Menu shortcut name; the shortcut is stamped at startup; status reads the toast setting for that AUMID. | OK |
| Linux | Desktop identity | The packaged app had no `desktopName`, so Electron 45 used a slug of the product name, which matches no shipped `.desktop` file: the notification desktop-entry hint, Wayland app_id and launcher badge did not resolve to GOAT's entry. | FIXED: `desktopName` is `<exe>.desktop` in the packaged `package.json` |
| Linux | Notification icon | Notifications carried no icon; servers other than GNOME show none, and the tarball entry's `Icon=icon` is not an installed theme icon. | FIXED: the bundled PNG on Linux |
| Linux | No notification server | Status reports `no-server` from the bus answer; showing does not throw. | OK |
| Web, desktop | Test notification | None. | ADDED: Send test notification (asks first when the browser never asked; hidden without a secure context) |

## Decisions

- Mobile alert policy mirrors the web coordinator: needs-you always (bot asks follow the bot alert mode), finished turns
  follow `turnCompleteMode` (`long_only` = 60 s), bot results only with `needs_you_and_results`, quiet hours via
  `isMutedByQuietHours`. When the computer does not answer, its defaults apply and bot results stay off.
- The first list of each connection is a baseline: opening the app never replays old work.
- Review rounds 1 and 2 (two P1s each): local alerts stand down for a computer that advertised its own push gateway
  and holds this phone's registration (the app's fallback push account does not count), since its pushes already
  follow the computer's holds and presence. Without push, alerts with the app in front post now (the person is on the
  phone). In the background the phone waits as the computer would for a person at the desktop, then checks what the
  computer reports: an ask waits out `heldEscalationSecs` and posts only if the same request still waits; with
  `phoneOnlyWhenAway` other alerts wait `awayAfterSecs` and post only if the thread is still unseen
  (`hasUnseenCompletion`), since reading it on the desktop means the person is there. A held alert rechecks push
  ownership and permission when it fires and is cancelled when the connection drops. Stopped (fenced), archived and
  snoozed threads never report a finished turn, like the computer's `quiet_or_archived` rule.
- Computers that serve the older attention feed keep it alone, so one bot event never alerts twice.
- The `OS-NOTIFY` allowlist entry for `apps/web/src/NotificationSettingsScreen.tsx` grew from 3 to 5 for the test
  notification banner and its prompt, both from the person's button.

## Follow-ups

- `StartupWMClass` in the Linux entry still names the runtime app name; window grouping now matches through the
  desktop file id. Aligning it changes an existing test expectation, so it is left for its owner.
- Local alerts run only while the app's JavaScript runs; alerts with the app closed still need the push relay.
- The GOAT 2 shell projection carries no run outcome, so a turn the person stopped without a fence reads as finished;
  projecting `latestRunOutcome` would let the phone say "Stopped" as the web announcer does.
- Local needs-you doorbells carry no request id (the doorbell decoder reads none), so dismissing one of several asks
  on one thread leaves the others' banners until the thread has no open ask.

## Verification

- Red first: `apps/mobile/src/features/agent-awareness/goatBotLocalAlerts.test.ts` (5 failing), 
  `apps/mobile/src/features/settings/NotificationPermissionSettings.test.tsx` (3 failing),
  `scripts/release/package-mac-release.test.ts` Linux package (`desktopName` undefined),
  `apps/web/src/notificationSettings.test.tsx` test notification (2 failing); all pass after the fixes.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm run check:i18n` (0 problems), `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`.

NOT RUN: live iOS Simulator and Android emulator (device access is off on this machine).
NOT RUN: real macOS, Windows and Linux notification servers.
