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
