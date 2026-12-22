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

## Checks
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

## Checks


Red first on the base, then `swift build --build-tests` with no warnings, full `swift test`, the `GOAT2Native` Debug
simulator build, `ios-swift-file-lines-over-800` 0, `check-discipline` 0, independent review.
