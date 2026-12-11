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
| iOS, Android | Local alerts from GOAT 2 computers | `goatBotLocalAlerts.ts` started only when a computer advertised `goatBotAttention`; the GOAT 2 session (`packages/client-runtime/src/goat2/session.ts` initial config) never advertises it and has no `channel.listBotAttention`, so a phone paired to a GOAT 2 computer posted no local alert at all. | FIXED: the computer decides each phone alert and sends it on the phone socket (phone_alerts/1); the phone shows it |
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

- Phone alerts are the computer's decision (review rounds 1 to 3 showed the phone cannot rebuild it: it cannot see
  desktop presence, a failed turn without output leaves no unread mark, and a stored push registration can be stale).
  The doorbell now always runs: with a push relay it pushes as before, and every alert it admits (output gate, bot
  alerts, finished-turn mode, quiet hours, desktop hold and presence) is published to paired phones' live sockets as an
  unsolicited HostFrame::PhoneAlert (capability phone_alerts/1) inside admit(), under the lock a settle cancels
  through, so the phone gets an alert before the dismissal that answers it, or never. One forwarder sends alerts
  before dismissals whenever both wait. viaPush says the host also sends it to its relay under the same eventId.
  Without a relay the same admission runs and only the socket gets it. goat2-host-core is unchanged: the hub is
  created in goat2-host and handed to the doorbell (goat2-host-ports) and the Pen phone router (goat2-host-ws
  WsOptions, which lost Copy).
- Only pairings whose live grant holds orchestration:read get phone alerts (they name threads, bots and requests),
  checked for every alert, so a grant changed while connected applies at once. Desktop and web connections never get the frame.
- Rounds 4 and 5 showed the relay's account-wide counters (no device identity) cannot say whether one phone got a
  push. So the phone shows each alert unless the computer pushes it and the app is in the background with a
  registration at that relay (a stored fingerprint counts). Whenever a push does not reach every registered device
  (relay error, unreadable credentials, a rate-limited or unavailable device, or no device at all), the doorbell
  resends the alert to the socket with viaPush false and the same eventId, under the state lock and only while the
  alert still stands. While the app runs the first of push and socket alert for an eventId wins (claimAlertEvent and
  the foreground handler), and finished turns and bot replies use the relay's APNs collapse ids, so iOS keeps one
  banner. Older computers without phone_alerts/1 send nothing new.
- Computers that serve the older attention feed keep it alone, so one bot event never alerts twice.
- The `OS-NOTIFY` allowlist entry for `apps/web/src/NotificationSettingsScreen.tsx` grew from 3 to 5 for the test
  notification banner and its prompt, both from the person's button.

## Follow-ups

- `StartupWMClass` in the Linux entry still names the runtime app name; window grouping now matches through the
  desktop file id. Aligning it changes an existing test expectation, so it is left for its owner.
- Local alerts run only while the app's JavaScript runs; alerts with the app closed still need the push relay.
- needs_you has no relay collapse id: if a push lands in the short window after the app went to the background with
  the socket alert already shown, or a partial relay failure resends an ask this phone did get, the OS can show both.
- A socket alert is scheduled asynchronously; a dismissal processed before it is scheduled leaves it until the
  dismissal coordinator's next authoritative sync (feeds and thread shells) closes it.
- Pre-existing on goat2 after the second merge (untouched here): 29 mobile test files fail (GoatBot screens:
  __DEV__ at import, a session mock without usePreparedConnection, react-native parsed as Flow). They fail the same
  with every mobile source file this branch changes reverted to origin/goat2.

## Verification

- Red first: `apps/mobile/src/features/agent-awareness/goatBotLocalAlerts.test.ts` (5 failing), 
  `apps/mobile/src/features/settings/NotificationPermissionSettings.test.tsx` (3 failing),
  `scripts/release/package-mac-release.test.ts` Linux package (`desktopName` undefined),
  `apps/web/src/notificationSettings.test.tsx` test notification (2 failing); all pass after the fixes.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm run check:i18n` (0 problems), `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`.

NOT RUN: live iOS Simulator and Android emulator (device access is off on this machine).
NOT RUN: real macOS, Windows and Linux notification servers.
