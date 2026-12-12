# Mobile Wave 2: deep link, test alert, pairing privacy and widget fixes

Issues: #5678, #5673, #5667, #5653, #5652 (all in `apps/mobile`, plus the existing `patches/expo-widgets@58.0.20.patch`).

## Goal

- #5678: Settings › Notifications › **Send test notification** shows a real banner or shade entry while GOAT is
  in front, on Android and iOS. Every other alert keeps the owner's 2026-12-12 rule (silent while the app is active).
- #5673: `goat2://pair?pen=` (empty or whitespace payload) shows "Invalid pairing link. Scan the QR code again."
  instead of the ordinary sheet. `goat2://pair` without the parameter still opens the ordinary sheet.
- #5667: on Android the verification code never appears in the Recents preview, and a pairing link pasted with
  **Paste pairing link** is cleared from the clipboard after that pairing succeeds, when the clipboard still holds it.
- #5653: tapping the Android Subscription usage widget opens GOAT at Usage even when GOAT has not run since a reboot.
- #5652: on iOS, **Paste pairing link** accepts the link however long the person takes to answer the paste prompt,
  and **Don't Allow Paste** gets its own message instead of "Clipboard is empty".

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `6561eb7f60` (2026-12-13). Issue reports come from E2E runs on nightly `20261212.3`
(reported). Every root cause below was re-read on the baseline (inferred from code; observed where a command is named).

| Issue | Root cause on 6561eb7f60 |
|---|---|
| #5678 | `foregroundNotificationBehavior.ts:81` returns SUPPRESS for every notification while the app is active. The Settings test alert (`notificationPermissions.ts:86-91`, identifier `goat-test-notification`, data `{kind:"goat-test"}`) is always sent from Settings, so it never shows, while the row reports success (`GoatBotLocalNotificationsSettings.tsx:56-69`). |
| #5673 | `penPairingLink.ts:20-21` returns `null` for an empty trimmed `pen`; `ConnectionsNewRouteScreen.tsx:777-794` treats `null` as "no deep link". Observed with React Navigation's `getStateFromPath`: `pair?pen=` gives `{pen:""}`, `pair?pen=%20` gives `{pen:" "}`, `pair` gives no params. |
| #5667 Recents | The code renders as plain selectable text (`PairingViewCard.tsx:204-223`, preserved code in `checking` at `:281-303`); nothing holds the existing FLAG_SECURE guard (`components/ui/secretCaptureGuard.ts`, native `SecureWindowFlag.kt`). |
| #5667 clipboard | `handlePastePairingLink` (`ConnectionsNewRouteScreen.tsx:543-565`) submits what it read and nothing clears it after `paired` (`:413-429`). A new sheet resets `penHeldLinkRef` (`:303`), so a second paste resubmits the used invite and the host refuses it. |
| #5653 | The widget card is a `Button` whose click is a broadcast to the generated provider (`expo-widgets` `WidgetInteractionAction.kt`); the provider only forwards it to a JS listener that `publishSubscriptionUsage.android.ts:16-22` installs in the running app. After a reboot the boot receiver re-renders the widget (`WidgetExpiryReceiver.kt:18-28`) but no app process listens, so the tap does nothing. |
| #5652 | `readClipboardTextSafely` races `Clipboard.getStringAsync()` against a fixed 6 s timer (`usePairingLifecycleGuards.ts:95-115`). On iOS that read waits for the system paste prompt, so a person who takes longer than 6 s loses. A denied paste returns "" and lands in "Clipboard is empty". |

## Decisions

Class: C4 for the bundle (pairing secret on screen, clipboard, a patch to a third-party native package); per issue
#5673 C1, #5678 C2, #5652 C2, #5667 C3, #5653 C3. One branch, one commit per issue, one PR to `goat2`.

1. **#5678** Add `isSettingsTestNotification(notification)` next to the sender: identifier `goat-test-notification`,
   `content.data.kind === "goat-test"` and a trigger that is not a push (`null` on iOS, `{channelId}` on Android;
   FCM and APNs deliveries carry `type: "push"`). `foregroundNotificationBehavior` returns SHOW for it after the
   silent-dismiss check and before the active-app rule. OS permission and channel settings still apply.
2. **#5673** `resolvePenPairingDeepLink`: `undefined` stays `null`; a present but empty or whitespace value is
   `{valid:false}`. The screen already shows the invalid-link copy for `{valid:false}`.
3. **#5652** `readClipboardTextSafely` depends on the platform. iOS: no timer (the system prompt is modal and the read
   settles when the person answers); `hasStringAsync()` (no prompt) is read first, and "" after `hasStrings` was true
   is reported as `denied`. Android keeps the 6 s guard (no prompt there). The screen shows a new message for
   `denied` ("Paste was not allowed. Tap Paste pairing link again and choose Allow Paste, or paste the link under
   Advanced."), translated into all 9 catalogs. Leaving the screen still drops a late result (`mountedRef`).
   Not adopted: replacing the button with iOS `ClipboardPasteButton` (system-styled "Paste" control with a different
   label and look; a design change, out of scope for this bug fix).
4. **#5667 Recents** `PairingViewCard` holds `acquireSecretCaptureGuard()` on Android while it shows a verification
   code (`code`, or `checking` with a preserved code) and releases it when the code leaves the card or the card
   unmounts. The native side already clears FLAG_SECURE only after the masked frame is drawn.
5. **#5667 clipboard** Android only (an iOS read would raise the paste prompt again). A pasted Pen link that pairs
   (`finalView.tag === "paired"`) calls a new `GoatNativeControls.clearClipboardIfText(text)`: it compares the current
   primary clip's text with the submitted text and only then clears it (`clearPrimaryClip()` on API 28+, an empty
   plain clip on 24-27). Refused, failed, cancelled, scanned and typed links never touch the clipboard; a different
   item copied during approval is kept.
6. **#5653** Extend the existing `expo-widgets@58.0.20` patch: an Android widget `Button` may carry `widgetURL`; its
   click becomes Glance `actionStartActivity` (immutable PendingIntent, Glance 1.2.0 `ApplyAction.kt`) of an explicit
   `ACTION_VIEW` intent to the app's own launcher activity, used only when that activity claims the URL; otherwise
   the tap opens the launcher activity. The provider class and widget name are unchanged, so placed widgets keep
   working. `SubscriptionUsage.android.tsx` passes `widgetURL` (the snapshot URL, emptied by
   `publishSubscriptionUsage.android.ts` unless `isAllowedInternalAppUrl` accepts it); the JS interaction listener
   goes. A widget placed before an update keeps its stored layout until GOAT opens once after the update.

## Verification plan

RED first (each new test fails on 6561eb7f60, then passes):
- `foregroundNotificationBehavior.test.ts`: the request `sendTestNotification` schedules is shown while active
  (Android and iOS trigger shapes); push deliveries with the same identifier and payload stay hidden.
- New `penPairingLink.test.ts` (absent, empty, whitespace, bare, full URL, malformed) and a screen test for `pen: ""`.
- Clipboard reader and screen tests with a deferred read resolved after 9 s of fake time (iOS accepted, Android timed
  out) and a denied read showing the denied copy.
- `PairingViewCard.test.tsx`: Android holds and releases the secure window around the code; iOS never calls it.
- Screen test: an Android pasted link that pairs calls `clearClipboardIfText` with the pasted text; refused and
  scanned links do not.
- Widget: `SubscriptionUsage.android` passes `widgetURL`; `publishSubscriptionUsage.android` empties untrusted URLs.
- Kotlin: compile the new Android files with kotlinc against `android.jar` and Glance 1.2.0.

Gates on this Mac: full mobile Vitest, `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`,
`pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2`, surface parity,
oxlint. No Rust changes, so no cargo gates. Delivery: Ready PR with Fast CI only (no `ci:*` labels); the
coordinator's simulator lane runs the Release Hermes iOS boot proof before merge.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_mobile-wave2-fixes` | Mobile Wave 2 lane | the five issues above | (pending) |

## Verification Proofs

(pending)

## Open Gaps

- NOT RUN (planned): Android emulator widget tap after reboot and Recents preview, and the iOS simulator paste
  prompt; this thread has no device access and this Mac has no Android SDK.
