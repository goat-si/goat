# Android Beta .33: seven P1s from the fifth pre-launch audit

## Goal
A bot alert opens the chat that answered. Media Studio, live view behind a Hub, bot settings, pull request routing and Remote Vault do
what the screen says. A form with typed text asks before it closes.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `039284051d` (2026-12-25). The findings were reported by the audit `AUDIT-PreLaunch-5`. Each has a test that failed
on the baseline.

| Finding | Before | Now |
|---|---|---|
| P1-1 bot alert | opened the bot's main chat | opens the thread that the alert names, also for attention events |
| P1-2 Media Studio | gave up after 120 s, and closing the screen cancelled the job | waits up to 300 s, and the job outlives the screen |
| P1-3 live view behind a Hub | asked the computer without its Hub | asks through the Hub that is connected |
| P1-4 bot model and backups | saved on the computer of the Settings scope | saved on the computer the Bot page shows |
| P1-5 pull request routing | Settings and Connections kept two values, and no call read either | one value, read by every fallback |
| P1-6 Remote Vault | an unknown outcome said "nothing was sent" | says that the outcome is unknown |
| P1-8 forms | closed without asking | pull request edit, inline comment, commit and bot profile ask first |

## Decisions
- (lane) 300 s is the most the native transport accepts, so Media Studio asks for exactly that.
- (lane) Routing chosen in Settings before Beta .33 moves to the shared value when it is first read. Where both were set, the narrower one stays.
- (review) A pull request page moves to another computer only when both allow Read and write, because that computer then counts as the pull
  request's own. With Read only the page stays, and each read is routed by itself. Off is the default, so a fallback now needs a choice.
- (review) The bot profile sheet takes Back from its own window. The page hands down its own Back, which the sheet never receives.
- (review) The Bot page lists only the bots of the computer it changes.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_android_b33_l6_audit5_push_media_hub_settings_vault_forms` | AND-B33-L6 | the seven findings | `857b22925a` first version, `c960bcc83d` after review round one, then this entry's commit (2026-12-25) |

Files outside the lane's list that the fixes needed: `LiveGoatCoreClient.kt`, `LiveGoatCoreClientRuntime.kt`, `LiveGoatCoreClientSurfaces.kt`,
`CutoverGatedGoatCoreClientDelegates.kt`, `LiveGoatCoreClientPairing.kt`, `LiveSettingsLocalPrefs.kt`, `LiveSettingsSuiteConnectorsAndBots.kt`,
`ThreadRouteHeader.kt`, `PhoneAlertPoster.kt`, and the pull request resolver, page, list, calls and form files.

## Review
Independent review (claude-opus-5-6, high, reading only). Round one on `857b22925a`: FAIL, two P1. The pull request page moved without asking the
routing choice, and Back did nothing in the bot profile sheet. Round two on `c960bcc83d`: PASS, 0 P0 and 0 P1.
After round two only `PullRequestDetailViewModel.kt` changed: a helper was written in place to keep the file at its limit of 600 lines.

## Verification Proofs
Observed 2026-12-25 with a standalone Kotlin 2.2.21 and Robolectric run outside Gradle, on the preview debug sources and stub bindings.

- Baseline sources with the new and changed tests: every finding failed for its own reason. The tests for the review fixes failed without them.
- Test tree on `c960bcc83d`: 6,137 tests, 7 failures. One was the line limit named above. It is fixed, and the four pull request classes around it
  passed again on the final code (48 tests). The rest of the tree was not repeated after that edit.
- The other 6 failures, and `Beta21NotesParityTest`, which could not load, end the same way on the baseline sources. This run has no Android
  stub library and no merged `res/xml`, and its JDK writes another space before "AM".
- `check-discipline.ts`: 0 findings. `check-native-mobile-ratchets.ts`: pass. Resource link of all nine languages: pass.

NOT RUN: Gradle in any variant (no Android SDK on the build machine). `check-ratchets.ts` (no `node_modules`). The 101 contact sheet and gallery
classes. Emulator, device and Light and Dark screenshots. The new texts in the eight translations were not read by a native speaker.

## Open Gaps
- P2: a Hub stops a picture after 120 s by itself (`crates/goat2-host-ws/src/media_gen_http.rs:45`). Computers connected directly are fixed.
- P2: Android does not compare the forge accounts of two computers before a fallback, as iOS does. Both computers have to allow it first.
- P2: `ThreadComposerSheets.kt:187`, `ThreadBoardScreen.kt:110` and `QRApprovalAndShareSheet.kt:476` probably ignore Back for the same reason as the
  bot profile sheet did. Older than this branch.
- P2: the iOS pull request page has the same unchecked move (`PullRequestDetailViewModel.applyOnlineFallback`), found while reading.
- P3: text of a commit that fails after its sheet closed is lost. Media Studio sessions of a removed computer stay in memory until the app ends.
- P3: a page that has moved keeps its computer when routing is turned off while it is open.
- P3: a page with Read only can subscribe with the other computer's folder, so live updates can wait for a refresh.
- P3: the first read of an older routing choice writes to storage under the pairing lock.
