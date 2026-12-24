# iOS Build 28, lane 2: host wire and bot chat

## Goal

- A browser tab that is open stays in the list when the host's list may be short.
- An answer to a notification keeps its question or option when the phone is paired to both a hub and the computer that asks.
- Find opens a folded message of another bot.
- Two machines with one thread id keep their own titles.
- The work dot stops when the app goes away.

## Baseline & Audit Evidence

- Base: `497faf8cca` (`pr/ios-native-tf28-build28`), 2026-12-24.
- Input: the Build 28 audit (P1-1, P1-2, P1-3), its probes P4 and P6, and the thread title index of Android Beta .26.
- Observed on the base: `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` failed 3 of 3 runs at the same line.

## Decisions

- **Tab list.** Only `tabsComplete: true` removes tabs. Every end marker starts the names over. An older host never sends the
  field, so a tab whose close was lost stays listed there, as on the web. An old record of a tab still names it in its list.
- **Requests.** `inboxMetaByID` keeps one record per computer. For one request the record of the computer that asks goes first. For
  an equal request id on another thread the newest list counts, as before. While the owner is away, the answer keeps the owner's
  question and options and goes through a connected computer that lists the same request.
- **Bot chat.** The open state of another bot's messages moved from the row to the view model, beside that of work results.
- **New line.** The list can draw it inside a folded run. The app does not ask for that today: messages of other bots do not count
  as unread, on iOS or Android. The coordinator chose to keep that, because counting them changes the numbers people see.
- **Titles.** The index knows the machine of every title. The bare thread id decides only when the feed or the caller does not know
  the machine. A missing title is better than another machine's title, so an id-only and a name-only mention do not match.
- **Work dot.** The test was right and the app was wrong. Setting the value with `disablesAnimations` did not cancel the repeating
  animation: sampled frames showed the dot still pulsing every two seconds for the 12 seconds watched. A zero-length animation
  replaces it, and then no frame changed. The test is unchanged.
- The coordinator allowed two edits outside the lane's list: one line in `ThreadFeedRowView.swift` and `setPulse` in
  `GoatBotLiveStatusViews.swift`.
- Two Build 27 tests now send `tabsComplete: true` for a complete list: `testAListRefreshDropsUnnamedTabs` (by ruling, through a
  helper it shares with `testALagOrResetStartsTheListOver`) and `testATabClosedHereStaysClosedUntilTheHostAgrees`, for the same
  reason.

## Active Branches/SHAs

| Branch | Scope | Commits |
|---|---|---|
| `goat2_ios_b28_l2_host_wire_bot_chat` | this lane | `b836519ba3`, `78bb7c7163`, then this entry |

## Verification Proofs

Observed on 2026-12-24 at `78bb7c7163`, macOS, Xcode 27.3, without the Rust core:

| Check | Result |
|---|---|
| `swift build -j 4 --build-tests -Xswiftc -warnings-as-errors` | exit 0, no warnings |
| `swift test` without the three tests named below | 6325 XCTests, 88 skipped, 0 failures, and 871 Swift Testing tests passed |
| `testTheWorkDotStopsWhenTheAppGoesAway` alone | 20 of 20 runs passed |
| GOAT2Native, Debug, generic iOS Simulator, arm64, unsigned | build succeeded, no warnings |
| `check-native-mobile-ratchets`, `check-discipline` | pass, 0 findings |

Red first: with the old sources and thin stand-ins for the new helper names, the new tests of tabs, requests, titles, Find and the
New line failed for the reasons above. The tests for an old tab record and for an owner who is away failed with only their own
fixes taken out. Three guards also pass on the old code: names start over, equal request ids of two threads, and the owner-last order.

Independent review of `b836519ba3` (Claude Opus 5.6, high effort, by reading only): no P0 or P1, three P2, six P3. `78bb7c7163` fixes
P2-2, P3-1, P3-4 and the owner-away part of P3-6. No second round was run, because there was no P0 or P1.

NOT RUN: a review of `78bb7c7163`. The three link tests of `Build26NewTaskListInboxTests` (`testALinkInADecisionOpensItsThread`,
`testALinkInAQuestionOpensItsThread`, `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`): they wait forever for a
mouse event on that Mac, and earlier entries record the same on older bases. A simulator, an iPhone, two real paired computers, a
build with the Rust core, CI.

## Open Gaps

1. A card without a title first asks the phone's thread list by bare thread id (`TurnThreadCardsView.swift:444`). A thread of another
   machine with the same id can still name it. Next: compare the machine there too.
2. Find scrolls to the middle of an opened run. In a long run the match can stay off screen. Work results behave the same.
3. `ThreadWorkLogGlyphs.swift:222` stops its repeating animation the way the dot did, and `MediaStudioTileViews.swift:36` uses
   `withAnimation(nil)`. Neither was measured.
4. The dot was measured on macOS only. Check it once on an iPhone.
