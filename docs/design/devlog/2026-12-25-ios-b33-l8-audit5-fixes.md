# iOS Build 33, lane 8: a bot's push, slow media, theme reset, and typed text that was lost

## Goal

Fix four P1 and three P2 findings of the fifth pre-launch audit in `apps/mobile-ios`.

## Baseline & Audit Evidence

Base 009d00126f. All seven were confirmed in the code and then by tests that failed on the unchanged production code.

| Finding | Cause on the base | Seen failing |
|---|---|---|
| P1-1: a push about a bot's reply opens the bot's first chat | `GoatDeepLink.swift` and `HostPhoneAlertEvent.deepLink` dropped the thread of the push | the asked chat was nil, for a push, an alert and a cold start |
| P1-2: media results after two minutes are lost | `mediaStudioGenerateTimeoutMs` was 120 s. Rust allows 300 s (`MAX_HTTP_TIMEOUT_MS`) | 120000 for image, edit and video |
| P1-7: Reset to default resets another computer | `LiveHostAppearanceService` took the first computer that is online | the reset went to the first of two computers, with the second one active |
| P1-8: closing a line comment, a PR edit or a commit loses the text | no swipe lock and no question on Cancel | in real sheets: a swipe could close all four, and Cancel closed the PR edit and the commit |
| P2-5: a PR comment can be posted twice | the phone gave up after 15 s, the host after 30 s (`GH_CLI_TIMEOUT`) | 15000 for six kinds of write |
| P2-6: text for a remote page is lost when it cannot be sent | `sendText` emptied the field and forgot the text | the field stayed empty |
| P2-7: a pasted password loses its outer spaces | trimmed on paste, and a plain secret again on send | "pass word" instead of " pass word " |

## Decisions

- **P1-1:** the push now opens the thread, and the navigator already turns a bot's own thread into Bot Chat with the right tab. The wait for the
  bots after a cold start covers it too. A push without a thread opens the bot as before. A thread the phone cannot match to a bot opens as a thread.
- **P1-7:** the service asks the live client which computer is active, so neither `SettingsPageRegistry.swift` nor `GoatAppDestinations.swift`
  changed. Reset goes to the computer whose look the page shows. The phone can move to a standby computer by itself while the page is open, and
  the reset must not follow it there. A computer that is away is never replaced by another one.
- **P1-8:** one small modifier, `GoatUnsavedTextGuard.swift`, with texts that were already in the catalog. The line comment sheet had no button to
  close it, only the swipe. With the swipe locked nobody could leave it, so it got a Cancel button like the PR edit sheet.
- **P2-5:** all writes to the forge that share the request function get 35 s, issues included. Reads keep 15 s.
- **P2-6:** as on Android, unsent text goes in front of what was typed since. Several texts come back in the order they were sent.
- **P2-7:** spaces stay in passwords and keys. The line break of a copied line still goes, and codes and user names are still trimmed. A plain secret
  is sent as typed, as in the web app. The composer's "Add a private key" still trims, also as in the web app.
- Two older tests expected the old push route and one the old media limit. They now expect the new behavior.

## Active Branches/SHAs

| Branch | Owner | Scope | Base |
|---|---|---|---|
| `goat2_ios_b33_l8_audit5_push_media_appearance_forms` | iOS Build 33, lane 8 | this entry | 009d00126f |

## Verification Proofs

In progress.
