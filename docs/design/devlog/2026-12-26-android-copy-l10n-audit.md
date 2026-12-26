# Android copy and language audit: thread, agent, approval and RPC texts

## Goal
Android screens for threads, agents, worktree setup, subagent requests, bot approvals and the biometric prompt speak
the phone's language in all 9 shipped locales. A failed request to the computer never shows an RPC method name, an
error code or the name of a Rust handle. Korean steer copy says 추가 지시.

## Baseline & Audit Evidence
Baseline `origin/goat2` 9ec4b97e2f (2026-12-26). Findings were checked by reading code at that commit:

| Finding | Observed at baseline | Outcome |
|---|---|---|
| P0-14 capsule | `features/threads/agents/CapsuleStopPolicy.kt` and `SubagentFloatingCapsule.kt` render English only | fixed |
| P0-14 agent alerts | `AgentAwarenessViewModel.kt` stop alerts English only | fixed at render time |
| P0-14 worktree | `features/threads/detail/ThreadWorktreeSetupCard.kt` all labels English | fixed |
| P0-14 sheets | `ThreadSheetDestinations.kt` settings, queue and background pages English | fixed |
| P0-14 child requests | `ThreadChildApprovals.kt` "Approval from", "Waiting on you", "Open worker" | fixed |
| P0-14 biometric | `app/MainActivity.kt` prompt title and subtitle English; same in `bots/chat/GoatBotDestinations.kt` | fixed |
| P0-14 roster | `bots/tab/BotsRosterContent.kt` "Unread" | fixed (reuses `bot_home_task_unread`) |
| P0-14 bot approvals | `bots/chat/GoatBotFullApprovals.kt` copy rendered raw by `GoatBotChatCards.kt` | fixed at render time |
| P0-14 connector card | `settings/bot/SettingsConnectorApprovalCard.kt` labels already pass `localizedSettingsText` (ConnectorTextCatalog); lines 250-252 are host data | no change |
| P0-13 rejection | `core/rpc/LiveGoatCoreClientRpc.kt` "Host rejected '<method>' (code <code>)." shown in UI (asserted by three UI tests) | fixed |
| P0-13 timeout / send / unconfirmed | same file: "Request '<method>' timed out.", English send fallback with the method | fixed |
| P0-13 drafts | `core/rpc/LiveGoatCoreClientSurfaces.kt` "Rust ComposerOutboxHandle is unavailable." and raw FFI messages | fixed |
| P0-13 thread open | `core/rpc/LiveThreadOpenLoader.kt:244` detail reaches only "Copy details"; the visible reason is localized (`ThreadOpenViews.kt`) | no change |
| P2 Korean steer | quoted "방향 전환 · 읽기 전" no longer exists; baseline said "끼어들기 · 아직 읽지 않음", plus "방향 전환" in the thread table and composer copy | changed to 추가 지시 |
| P2 raw OK | `Text("OK")` in 7 dialogs | now `action_ok` |

## Decisions
- Logic files keep canonical English (house pattern of `designsystem/l10n/CopyTranslator.kt`), so the English tests
  of `CapsuleStopPolicy` and the agent view model stay as they are. `CopyTranslator.table` gives the capsule status,
  the capsule stop alert and the bot cards tables of their own, so their short patterns never reach other pages. The stop
  table only splits a list on "; " and ": " with the same punctuation in every language, so a host's reason stays whole.
  Bot cards use exact phrases only (`phrase`), so an app name is never translated.
- RPC copy lives in `core/rpc/RpcUserCopy.kt` as language maps, like the existing backpressure copy, because the core
  has no Android resources. Method, error code and FFI detail go to `GoatCoreLog` (no host message bodies); `errorCode`
  values are unchanged.
- "Host is not connected." is left as is: it is plain words and several catalogs translate it downstream.
- Routed-gate refusals from `MobileWireFfi` (`local_ui_only`, `invalid_request`) are out of this slice.

## Branch and commits
Branch `fix/android-korean-copy-and-rpc-errors` on 9ec4b97e2f: 7e70329500 (fail-first tests), 6835a20fe2 (fix).

## Verification
- `node scripts/check-native-mobile-ratchets.ts --android`: 3/3 PASS, exit 0 (observed on 6835a20fe2).
- Locale parity and Korean word rules on all resources, checked with a Python copy of the Beta29/KoreanOneWord rules: 0 problems.

## Review
- Round 1 (Codex gpt-6.1-terra, high, local, read-only): FAIL with one P1. The new send-failure and draft log lines passed
  raw throwables to `GoatCoreLog`, whose message and stack trace can quote request or draft text. Fixed: only the
  exception class name is logged (`LiveGoatCoreClientRpc.kt`, `LiveGoatCoreClientSurfaces.kt`), proven by
  `L10nAuditCopySourcesTest.aFailedSendLogsNoWordOfTheRequest`. The P2 was that the stop alert table could reword a
  single failure, which is the host's own reason. Fixed: `localizedStopMessage` translates only the summaries
  `CapsuleStopPolicy` writes, proven by `L10nAuditKoreanScreensTest.aFailedStopKeepsTheWordsOfTheComputer`.
- Round 2 (same reviewer, continued): PASS, 0 P0/P1. Open P2 (fix forward): `localizedStopMessage` decides by prefix, so a
  host reason that itself starts with "Stopped " or "Could not stop " is treated as app copy, and the details inside a
  multi-failure summary still pass through the stop table (punctuation-only joins, so wording is kept unless a part
  equals an app phrase). A structured alert (labels and details as fields) would remove this.

## Verification (observed)
All Gradle runs were on a mesh Mac with the Android SDK (platform 36) and JDK 17, from a git bundle of this branch.
This lane's VM has no Android SDK.
- Fail-first at 7e70329500: `:app:testPreviewDebugUnitTest --tests L10nAuditKoreanScreensTest --tests L10nAuditCopySourcesTest`
  BUILD FAILED, 11 tests, 10 failures (for example "Host rejected 'git_push' (code not_found).", "Request 'git_push' timed
  out.", Korean screens showing English). The one test that passed is the refusal-detection guard.
- At 6835a20fe2, targeted selection: 551 tests, 13 failures. Fixed in e541c29b95: a KDoc literal matched by the source
  scan, and `Beta21BotsWiringTest` a6, which asserted the method name `bot_api` in visible text; `Beta25NewTaskTest`
  rp09 asserted `publish_repository` the same way and was updated too. The 12 `Wave12G*` "lateinit root" failures did
  not reproduce when those classes ran alone at e541c29b95.
- At e541c29b95: targeted selection (L10nAudit*, Beta29LocalizationTest, KoreanOneWordTest, capsule, worktree, sheets,
  approvals, biometric, RPC and connector classes) BUILD SUCCESSFUL. Isolated Wave12G classes BUILD SUCCESSFUL. Whole
  `./gradlew --continue :app:testPreviewDebugUnitTest` BUILD SUCCESSFUL: Compose unit tests 727 run, 0 failed, 1 skipped;
  unit tests 6018 run, 0 failed, 30 skipped.
- `node scripts/check-native-mobile-ratchets.ts --android`: 3/3 PASS.
- NOT RUN: `:app:lintPreviewDebug` (NDK 27.1.12297006 missing on the test Mac).
- NOT RUN: dev, devCutover and production flavor unit tests; only previewDebug ran.
- NOT RUN: live check on the `goat-dev` emulator and native screenshot evidence. No PR was opened, so pr-evidence does not
  apply yet; a PR from this branch will need Light/Dark captures of the changed screens.

## Delivery
`git push` to origin is refused (HTTP 403 for the lane's bot identity), so the branch is delivered as a git bundle
`origin/goat2..HEAD` with the final report. No PR was opened or merged.
