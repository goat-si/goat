# Mobile side chat: go back to the one that is open

Status: the fix is reviewed with no P0 or P1 open and lands as the first pull request. The second one makes side chats visible on the
main thread.

## Problem

On iOS and Android, leaving a side chat for the main thread and opening it again showed an empty side chat. Nothing was
deleted. "Open side chat" always sent `create_side_chat`, the host made the next "Side N", and no phone screen led back to the
old one. The React Native app looked for the open side chat first (`useSideChatCommand.ts:225`, tag
`archive-rn-mobile-legacy-20261223`). The native apps lost that step.

On iOS a side chat of a thread on another machine was also filed under the connected host, not under the machine that owns it.

## Decisions

- One rule in `crates/goat2-client-core/src/domains/side_chats.rs` picks the side chat to go back to: the one opened last on this
  phone, else the newest with a conversation, else the newest. The conversation comes first because the bug left empty side chats
  behind. They are not deleted.
- "Open side chat" and `/side` without text go back. `/side <question>` starts a new side chat, as on desktop.
- The one opened last is remembered while the app runs. After a restart the cards decide.
- A host with `zero_idle_bootstrap/1` leaves idle side chats out of its first answer (`crates/goat2-thread-store/src/rollups.rs`).
  The first version of this fix missed that, and its tests sent cards such a host never sends. A missing card on the phone now
  proves nothing: without an open card for the side chat opened last, the app reads the group `thread:<main id>` page by page
  before it decides. The cards it finds join the thread cards, so the side chat has its header.
- "there is no such group" means that the thread has no side chat. Any other refusal, a timeout or a lost connection shows the
  error and starts nothing. The host has no code for the missing group, so `zero_idle_tests.rs` holds the message.
- An older host sends every side chat with its first answer. Until that answer is complete the app starts nothing.
- (review) A linked machine without `group_rollups/1` cannot be asked: the hub answers `remote_outdated`. The app then goes by the
  side chat opened last and the cards it has, as before this change.
- (review) Until the first answer of a connection is complete, cards already on the phone do not count. A side chat that was archived
  while the phone was away does not open again. A card in the group page does not replace a newer one.
- Android's Inbox had its own lookup, which took the newest side chat even when it was empty. It uses the shared rule now, and the
  old lookup is deleted.

## Proof

On the branch with `goat2` at `9508affe2e` merged in (`e552640a05`), except where a line says otherwise. After the last merge
(`goat2` at `e690fe0976`) the focused suites ran again: 164 Android tests, 197 iOS XCTests, 1,119 `goat2-client-core` tests, the 10
host tests, parity, ratchets and discipline, all passing. Clippy passes without test targets and for `side_chats_golden`. With all
targets it stops at two findings in `feed_projection/tests_track_c.rs`, which #7719 added.


| Check | Result |
|---|---|
| `cargo test -p goat2-client-core` (1,104, with the 15 shared side chat vectors) | pass |
| `cargo test -p goat2-host-ws zero_idle` (10) | pass |
| `cargo clippy -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings`, `cargo fmt --check` | pass |
| `pnpm check:parity`, `pnpm check:ratchets`, `node scripts/check-discipline.ts` | pass |
| iOS `swift test --skip Build26NewTaskListInboxTests` (7,692 XCTest with 108 skipped, 930 Swift Testing) | 2 tests fail, see below |
| Android `testPreviewDebugUnitTest` without filters (7,115 with the Compose task) | pass |
| Android `compilePreviewDebugKotlin` against freshly generated Rust bindings | pass |
| `GOAT2DevCutover` with the real Rust library on `GOAT Dev iPhone`, paired to an isolated seeded host | see below |

- The 2 iOS failures are localization checks of the string `%1$@% left`, which #7715 added to `goat2`. This branch does not touch
  that file. The same command passed (7,670 XCTest) before that commit was merged in.
- On the simulator (`bbf39e9b72`): main thread, Open side chat, back, Open side chat showed the same conversation, and the host had one side chat.
  After the app was killed and a newer empty side chat was made on the host, a cold start went back to the conversation. No side chat
  was added. The question was sent from the host, because Phone Use could not type into the composer (`unknown_outcome`, twice).
- With `--tests` the Android Compose classes share one JVM and disturb each other. A wide filtered run failed 103 tests that pass
  without filters. `InboxCardInteractionTest` failed that way in 3 of 6 runs on the base `8d6554eaa5` too.
- `NOT RUN:` the Android emulator, a linked machine on real hosts, and a real older host.
- `NOT RUN:` an Android app with the Rust library in it. This machine has no NDK.
- `NOT RUN:` `Build26NewTaskListInboxTests`. `testALinkInADecisionOpensItsThread` hung in a window click.

## Next: side chats on the main thread

- (owner, 2026-12-29) A compact row above the composer of the main thread shows the side chat. It is there only when one exists, and
  it is the same on iOS and Android.
- (owner, 2026-12-29) `/side <question>` starts a new side chat, as on desktop. The earlier ones stay reachable from the main thread.

## Open gaps

- A side chat the person moved under another thread is not in the group of its main thread. If it is idle, the phone does not find
  it after a restart and starts a new one.
  A tap before the first answer of a connection is complete can start a new one too.
- On a linked machine without `group_rollups/1`, until it is updated: an idle side chat is not found after a restart. One that was
  archived or deleted elsewhere can open again until the app restarts or `/side <question>` starts another.
- The read has no filter for side chats, so it goes through every thread under the main thread, 100 at a time. With thousands of
  them the tap waits.
