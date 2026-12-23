# Android Beta .27: Connect apps on Beta .26, the Google release gate, dialog audit and named bot colors

- Lane: `AND-B27-AppsHubAndGoogleGate`, branch `goat2_android_b27_apps_hub_gate`, base `530909ce44`
- Class: C4 (Google consent and sign-in)
- Earlier record of the screen itself: [2026-12-23-and-apps-hub-connect-apps.md](./2026-12-23-and-apps-hub-connect-apps.md)

## Plan and result

| Part | What changed | Proof |
|---|---|---|
| Connect apps on Beta .26 | The four commits of `3cdad0dd74` were picked onto the base. The Beta .26 search button keeps its rules (two or more bots, spoken label) and shares the row with the machine pill, the plug and New bot | `BotsHeaderLayoutTest` at 360 and 412 dp, `Beta25BotsConnectorsInboxTest` |
| Google release gate | `ConnectAppsInput.googleConnectionsOpen` | `GoogleReleaseGateTest` |
| Confirmation dialogs | No hit, nothing changed | Audit below |
| Named bot colors | `BotFaceContractBridge.isExplicitHexColor`, `readableBotAccent` | `BotNamedColorTest` |

## Google release gate

A Google app can be connected only when the connectors snapshot has both of these.

1. `googleAiTransfer.fingerprint`, not blank. The ruling that applies to the bot in use needs a fingerprint too.
2. `googleDisconnectPurgeSupported`, a real `true`. Missing, false or any other type means no.

Hosts of today send neither, so Gmail, Calendar, Drive, Docs, Sheets and Slides say "Not available yet". They have no button, are not recommended or featured, and
raise no sign-in dot. This also holds for an installed app, an older catalog, a snapshot without a catalog, and a connector that is known
to be Google only by its `googleapis.com` address.

- The controller asks the gate again before every step that connects, because an app on screen can be older than the last answer. A question that is
  open when the gate shuts is closed, and a gate that shuts during a call stops the step after it.
- A yes is only good when the computer keeps it. Answers 404, 405 and 501 of the consent route no longer count as an older computer.
- The Connectors page follows the same rule: no sign-in, no client setup, no Enable, no renewed permission, and an install request can only be
  refused. The service refuses the same calls, and a pasted return address of a Google sign-in is not sent.
- A Google app that is already connected stays connected. The person can sign out, disconnect, and set what each bot may do with it. It gets no new
  sign-in and no renewed consent until the gate opens. Giving another bot access can therefore send its data to another AI without a new question on the phone.
- When both values arrive the next refresh opens the gate, and the consent flow of the earlier record runs unchanged.
- The empty Connectors page no longer suggests Google Workspace connectors, in all nine languages.

The field name comes from the coordinator's brief. No host or iOS branch on `origin` had it on 2026-12-24, so the contract is untested against a real host.

## Confirmation dialogs

Every `AlertDialog`, `confirmButton` and `onConfirm` handler under `apps/mobile-android` was read, and a script looked at 837 places that clear state for a
later read of the same name in the same block. Seven matches were ordinary error updates. No handler clears its prompt before the value is read.

| Flow | Why it is safe |
|---|---|
| Remove machine | `ConnectionsRouteScreen` uses the captured `removal`. `SettingsEnvironmentDetailViewModel.confirmRemove` uses its own fixed computer |
| Rename and delete thread | `ThreadsRowActionsController` reads `target` before it clears the dialog |
| Pull request actions | `confirmPendingAction`, `confirmBase`, `submitDeploymentReview`, the forge action runner and the list all read first |
| Provider sign-out | `ProviderAuthViewModel.confirmSignOut` reads `target` first |
| Unbind, revoke device, delete archived thread | `SettingsSuiteViewModel.confirm` gets the confirmation as an argument |
| Purge a deleted thread | `DeletedThreadRecoverySection` copies the id first |
| Reset bot memory | `confirmResetBotMemory` checks the flag, then clears it |

## Named bot colors

Web and the host save the name of a color, the phone saves a hex. The phone read only the hex. It now takes the 11 names of
`packages/bot-face/src/shapes.ts` in any case, and hexes with 3 or 6 digits. An unknown value falls back as before, and the main bot stays neutral.

`zinc #18181B`, `slate #5F6672`, `stone #8C8279`, `clay #B4644A`, `ember #E9782F`, `wheat #D6A23F`, `moss #5C9A57`, `glacier #3E9DA0`, `goat #1B4ED8`,
`dusk #7259D6`, `heather #BE5A97`

On a dark theme a color below 3:1 against the screen or a card gets lighter until it reaches 3:1. Light themes are unchanged. The color picker marks a
color that was saved by name.

## Notes for the integrator

- `goat2` at `3c7479401e`, which has the 3D bot faces (#7162), is merged in. The two conflicts, in `MemberBotEditorSheet.kt` and `BotsNewBotSheet.kt`, took the
  lines of the 3D faces with their color put through `readableBotAccent`.
- Limits left as they are: while the gate is shut, a connected Google app with a failing health check says "Not available yet". Settings looks only at the general
  ruling, so with a bot ruling that has no fingerprint it can still offer Enable, renewed permission and an install approval. Connect apps refuses the sign-in then.
- A pasted return address is recognized by Google's scopes or issuer. One without both cannot be told from another app's.

## Verification

- Red first: 12 of 14 new tests failed before the change (`GoogleReleaseGateTest`, `BotNamedColorTest`). The two that passed cover an open gate and the other apps.
  The two tests for the review findings failed before their fix as well.
- Full `:app:testPreviewDebugUnitTest` with JDK 17 at `c8445f5773`: 4904 tests, 0 failed, 13 skipped. The Compose task it runs with: 678 tests, 0 failed, 1 skipped.
- The same run after `goat2` `3c7479401e` was merged in, at `f0902c61b4`: 4942 tests, 0 failed, 14 skipped. Compose task: 699 tests, 0 failed, 1 skipped. No reviewer has read
  that merge.
- Android ratchets 0/0/0. `check-discipline` against the base: 0 findings.
- Independent review (`anthropic/claude-opus-5-6`, high, code reading only). Round 1 at `d7fba38102`: 1 P1, 4 P2, 4 P3. The P1 asked to block higher bot access for a
  connected Google app. It rested on wording in the brief that went further than the mandate, and the reviewer withdrew it. The P2 were fixed. Round 2 at `c8445f5773`:
  PASS, 0 P0, P1 and P2.

NOT RUN: an emulator or a phone, which are paused by the owner.
NOT RUN: a real host that sends `googleDisconnectPurgeSupported`, and a real Google sign-in.
NOT RUN: a check of the changed empty-page text by native speakers.
