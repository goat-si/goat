# iOS: messages between bots and threads

## Goal

On the native iPhone and iPad app, a message to or from another thread says which bot or thread it was and what was sent,
a bot can be addressed with @ in the composer, and a card never says only "Another thread" when the phone already knows more.
iOS half of #7146 (host records) and #7148 (Web).

## Baseline & Audit Evidence

- Base: a6f83724d8 (#7146). Web reference: 091125673a (#7148).
- Reported by the owner on 2026-12-23 with a screenshot: two cards that said only "다른 스레드" and a machine name, right above
  the reports of the threads they stood for.
- Observed: iOS reads thread pages in Swift. Nothing on iOS calls FfiTurnThreadTarget or FfiComposerContextRecordInput, so the
  host fields behind them are read and written in Swift. The FFI calls iOS does make for message headers take the sender now.
- Observed: iOS has one card stack under a reply, so the second stack the Android lane found is not here. Two other causes were:
  - A local launch names no machine and a later send to the same thread names this one. The labels were compared as text, so
    one thread got a titled card and a bare one.
  - A send recorded by an older host has no title, bot or preview. Its card stood right above the thread's own report.

## Decisions

- Titles come from the feed that is already loaded: threads it started and reports that came back. The index is built once per
  feed change, and nothing is requested. A header a person pasted names no thread.
- The later message to a thread in a turn is the preview shown. The host's preview goes before the call's own text, because the
  host takes known secrets out of it.
- A bot's workers carry its id too, so a recorded kind other than "bot" wins over the id.
- Cards for one thread are merged once the machine around the reply is known. Threads on different machines stay apart.
- A card with no title, bot or preview goes when another card shows its thread, or when the thread's report stands between that
  reply and the next. It stays when it is the only sign of the send.
- Web has no parser for Korean particles; its copy only uses them. iOS takes 에게, 한테 and 께 (also with 만, 도 or 는) off a typed
  name. A bot whose name ends that way wins, and 에게서 and 한테서 address nobody, since they say who something came from.
- A particle typed after a name stays behind the link a pick puts there.
- A card opens a bot's chat only when the phone lists that bot with its computer. Otherwise it opens the thread.
- A chat asked for by computer never falls back to another computer's bot. While that computer is offline the screen says the
  bot isn't available. This also changes the same fallback when the Bots tab opens a main bot.
- Faces are drawn by BotFaceAvatarView only.

## Changes

- Cards and headers: CrossThreadIdentity.swift, CrossThreadBotRowView.swift, TurnThreadCardView.swift, CrossThreadCopy.swift.
- Bot chats: GoatBotPeerUpdates.swift, GoatBotPeerUpdateRowView.swift.
- Composer: GoatBotTypedAddress.swift (moved out of GoatBotComposerTriggers.swift), ComposerBotMentions.swift.
- Eight new strings in nine languages.

## Verification

Observed on 2026-12-23 at 0ac9210e86, the last code commit:

- swift test on macOS: 6033 XCTest tests, 87 skipped, 0 failures, and 871 Swift Testing tests passed. 34 tests are new
  (BotCrossThreadUXTests). Those for cards, the reviews' findings and the fallback failed on assertions before their fix.
- iPhone simulator: the GOAT2Native Debug build has no warnings, without the Rust core. BotCrossThreadUXTests and three
  neighbouring suites pass there (60 tests).
- Rust core: with the macOS slice linked in a scratch copy of the package, the changed calls compile and 174 of 175 selected tests
  do not fail (2 skipped). The failure, GoatBotGenUiTests.testOnlyBotMessagesSpendOneBudgetAcrossProseAndFences, is the same at the base.
- Cards and the message header were rendered in Korean, Light and Dark, and looked at.
- check-native-mobile-ratchets passes and check-discipline has 0 findings.
- Independent review, two rounds. Round 1 found that a card for an unlisted bot could open the first computer's GOAT. Round 2 found
  the same for a listed bot on an offline computer. Both are fixed with tests. The fix for round 2 had no third review.

NOT RUN: the app against a paired host, a device, VoiceOver, larger text sizes, an iOS build that links the Rust core (its iOS
targets are not installed on the build machine), CI.

## Remaining Work

- Find scrolls to a folded row of another bot's messages but does not open it.
- The Capabilities, Skills, Apps, Threads and Files headers of the @ menu are still English in every language, as before.
- The GoatBotGenUiTests failure with the Rust core linked needs its own fix.
