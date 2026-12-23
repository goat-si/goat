# iOS Build 25, lane I6: bots and voice

Branch `goat2_ios_b25_i6_bots_voice`, base `03779827608`. Source: the 25/24 audit, section I6.
IS-01 (cancel a queued bot message) was fixed in Build 24. This lane only keeps its test green.

## Plan

| Id | Today (file:line at base) | Change |
|---|---|---|
| BO-06 | `Features/Voice/LiveVoiceV2SessionController.swift:91` offers `local_stt` when the computer lists only `codex_webrtc` / `openai_webrtc`; the host refuses it and the call screen asks for a provider the person already has | New cause `unsupportedConnection`, decided from the discovered capabilities before the microphone is asked for. The call screen says why, in the app's language, and offers Configure Providers. No WebRTC (lane X1) |
| GP-07 | `Features/Bots/Chat/GoatBotGenUi.swift:79` overwrites `composerText` | Fill only a composer with no text and no attachments. Otherwise keep the draft and show an alert (Android `tryApplyDraft`) |
| BO-02 | `Features/Bots/Tab/NewBotSheetModel.swift:181` sends a shape only | Model, colour, photo and AI avatar in the New bot sheet; AI avatar in the member editor. A picked model, photo or avatar belongs to one computer, so changing the computer drops it, and a late upload for the old computer is ignored. `createBotProfile` sends the model and the image in `create_bot` |
| BO-04 | `Features/Bots/LiveGoatCoreClient+BotSettingsModelsAndProactive.swift:52` always reports no routing | Read `fastRouting`, only when `host_status.botTurnEconomy` is true. The host replaces the whole object, so a save keeps `fastModel` and `allowEffortDowngrade`. Toggle in Settings for the main bot and in the member editor for members |
| BO-14 | `Features/Bots/Tab/BotsTabView.swift` has no search | Filter the loaded roster by name and last line (web `BotSidebar.tsx:111`), pinned, folded and hidden bots included |
| BO-15 | `Features/Bots/Tab/BotsComponents.swift` never reads `unreadCount` | "Unread" before a row's line and under a pinned face, also for VoiceOver (Android `BotsRosterContent.kt:165-193`). "Needs you" and a running reply keep their own marker alone |
| BT-12 | `Features/Bots/Chat/GoatBotHomeOverviewViews.swift:139` has no board action | A Board button per work row opens a sheet over `board_action` summary, plan_read, members: goal, outcomes, members, Open thread, and Join board after a confirmation (`join_thread`). Join shows only when the board exists, is writable, the thread is on the board's computer and is not a member (RN `MobileBoardHandoff.tsx`) |

Two files outside the lane, approved by the coordinator: `Features/Settings/Bot/SettingsBotModelsSection.swift` (row
label) and `Features/Bots/LiveGoatCoreClient+BotSettingsProfiles.swift` (`createBotProfile` only).

## Decisions

- A colour the person never touched is still not sent (`NewBotRequestTests`).
- Existing test expectations do not change.
- New words live in `BotL10n` in all nine languages. The string catalog takes symbolic keys only
  (`Build18SettingsDiagI18nTests`), so it did not change.
- A call that cannot start says "Can't call from here yet" above the card. "Call interrupted" was wrong for it.

## Plan audit (independent, read-only)

Verdict FAIL with one P1, folded in before any production change:

- P1 BT-12: the board belongs to the bot's session thread (`brd_` + raw session thread id), on that thread's computer.
  `summary` is read first; without a board nothing else is read and Join is hidden. Without a session thread there is no
  Board button. `list_for_thread` is not used, because it can return a board the bot only joined.
- P2 BO-02: Create waits for a picture that is still uploading. A model or picture picked for one computer never goes to
  another: `createBotProfile` refuses when the Hub moved the bot, and the sheet drops the picks.
- P2 BO-06: the message names only what works in the app (a Gemini or Grok key, or local speech), the cached capabilities
  are dropped, and the card offers Try Again beside Configure Providers.
- P2 BO-04: the row's explanation changes with its label. A separate `fastReplies` field was declined: it needs two more
  files outside the lane, and the row's two-value routing field already carries on and off. No test expectation changes.

## Independent review, round 1 on `f64d2f99e4`

Verdict FAIL with one P1. Fixed in `ce2fbd395f`:

- P1 BO-02: the preview of a generated picture never loaded, because the host serves it as a media token without a file
  extension and the avatar loader refuses that. It now uses the media download. A test runs the live client with a
  64-character token.
- P2 BT-12: the Board button needs `host_status.boardWs`, and `remoteBoard` too for a bot on a relayed computer.
- P2 BO-06: both new call messages exist in all nine languages.
- P2 BO-02: when the Hub moved, the New bot sheet follows it, loads its models and uploads new photos there.
- P3: a failed model load offers Try again, a stand-in model is not offered, fast replies read and save the same main
  bot, Hidden bots keeps its saved state during a search, and the call orb's VoiceOver label matches the headline.

Left open, all P3:

- A failed capability request reads as "no image generator" (`fetchAvailableImageModels` is outside the approved edits).
- Board errors that come from the host or the client are in English.
- Board members outside the bot's work list show their alias or a short id.
- The older avatar preview in Settings uses the same refused loader. It is outside this lane.

## For the integration (PL-02, lane I8)

`BotRosterDiskCache.removeMachine(_ environmentID:)` in `Features/Bots/Tab/BotsViewModel.swift` forgets one computer's
saved bots and cleans up after a save that was already queued. **Nothing calls it yet**, so a revoked computer's bots stay
on disk until the integration adds `BotRosterDiskCache.shared.removeMachine(id)` to the remove and revoke paths. When
wiring it, also check the copies in memory (`preloadedOfflineBots`, `BotKnownFaces.shared`) and bots relayed through a
removed Hub, which may be saved under the other computer's id.

## Independent review, round 2 on `ce2fbd395f`

Verdict PASS, no P0 or P1. Left open, both P3: a preview that fails to load shows only a placeholder icon while "Use this
image" stays enabled, and the call orb's VoiceOver label for a call that cannot start is English outside English and Korean.

## Checks on `ce2fbd395f`

- Red first on `03779827608` for BO-02, BO-04, BO-06, BO-14, BO-15, BT-12 and GP-07, and later for the model retry. No failing
  run was kept for the tests of the other review fixes.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: pass.
- `swift test -Xswiftc -warnings-as-errors`: 5181 XCTest, 85 skipped, 0 failures. 867 Swift Testing tests pass.
- `GOAT2Native` Debug simulator build: pass, no warnings.
- `ios-swift-file-lines-over-800` 0 / 0, `check-discipline` 0 findings.

NOT RUN: a live call, picture generation, or Board join against a real host. Hosts are faked in the tests.
NOT RUN: simulator tests and screen renders on `ce2fbd395f`. They last ran before the round 1 fixes.
NOT RUN: VoiceOver on a device, and a native speaker's check of the translations.
