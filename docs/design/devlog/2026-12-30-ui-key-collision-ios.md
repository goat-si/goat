# iOS list identity and stall notice bounds

## Goal
Every row of an iOS list has its own identity, repeated host values show once, and notices of finished bot work go away. This is the iOS part of the UI key collision audit made at `204e1710d3`. The web and Android parts are separate pull requests.

## Baseline & Audit Evidence
Baseline `e4cdcaf8e0` (2026-12-30). The audit listed nine P1 and twelve P2 iOS findings, read from source. Reading the code again confirmed all of them and found two more places with the same defect, `GenUiNodeView.swift` (tabs keyed by `id`) and `ThreadPendingQuestionCard.swift` (options keyed by `submitValue`).

Observed on the baseline with the new tests: the four memory status cases showed a label twice, the Swift GenUI validator accepted all eight repeated identifiers, an entity kind named `all` gave a second All chip, and stall notices of unlisted threads stayed.

## Decisions
- Content that may repeat for a reason (guide files, two computers with one name, option rows) gets its position as identity. Values that say nothing twice (badges, chips, apps, branches, approval options) lose the repeat, first position kept.
- `BotWorkController.rows` empties on every disconnect. Notices and handled marks follow the last list the host sent, so a handled card stays hidden after a reconnect.
- Each listed thread keeps its last notice, the only one `BotWorkStallFilter` reads.
- Lanes 1 and 2 agreed on the codes `duplicate_node_id`, `duplicate_tab_id`, `duplicate_column_key` and `duplicate_option_value`. Option values compare as UTF-8 bytes, because Swift String equality merges two encodings of one accent.
- At most 16 alerts wait in the two project screens, and the oldest goes first. Equal alerts are not merged, because two failures can share their words.
- The new tests replace GenUI validator tests that repeated the contract round trip, the shared text vectors or a stricter case beside them.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA |
|---|---|---|---|
| `fix/ui-key-collision-ios-swiftui` | iOS lane | this entry | see the pull request |

## Verification Proofs
Observed on this branch. The red run, the whole suite and the repeats ran on base `e4cdcaf8e0`, the rest on `43961994af`. No iOS file differs between the two.

- `swift build --build-tests -Xswiftc -warnings-as-errors` passed.
- The four new tests failed on the unfixed sources and pass here.
- Focused `swift test` over the touched areas ran 450 XCTest cases with one skipped and one failure, `testPushDeepLinkRoutesPullRequestPayloadsWithoutURL`, which also fails on the baseline. All 124 Swift Testing tests passed.
- The whole suite without `LiveTF3GoatBotParityTests`, run before the review fixes, had 30 failing cases. 27 also fail on the baseline. The other three depend on timing and pass when repeated. The offline deep link case failed in 2 of 30 repeats here and in none of 15 on the baseline. It reads the machine as offline only until the fake bridge has dialed, and this change touches neither the dial nor the read.
- `node scripts/check-discipline.ts`, `pnpm check:ratchets` and `pnpm check:parity` passed.

NOT RUN: `LiveTF3GoatBotParityTests` (known to hang on the baseline), a paired simulator session and a device. No seeded host sends the repeated values.

## Open Gaps
- The shipped app validates GenUI cards in Rust, so it refuses repeated identifiers only after the Rust change lands. Until then the rows render correctly, but two tabs with one id both look selected.
- `InboxRowBodies.swift` and `ThreadPendingRequestsView.swift` key approval options by `decision`. They collide only if a host sends one decision twice.
- The OK button of the two project alerts may dismiss twice and skip a waiting alert. Read in code, not reproduced.
- `CrossThreadCoreStandIn.swift` still copies the older rule for thread cards that the Rust and TypeScript cores are changing.
