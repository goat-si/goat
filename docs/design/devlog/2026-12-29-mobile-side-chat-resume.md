# Mobile side chat: go back to the one that is open

Status: the fix is on the lane branch, reviewed with no P0 or P1 open, and not pushed. It has `goat2` at `0cfe3c90dc` merged in.
The row and the list of side chats wait for the owner.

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

| Check | Result |
|---|---|
| `cargo test -p goat2-client-core` (1,090, with the 15 shared side chat vectors) | pass |
| `cargo test -p goat2-host-ws zero_idle` (10) | pass |
| `cargo clippy -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings`, `cargo fmt --check` | pass |
| `pnpm check:parity` | 0 findings |
| iOS `swift test --skip Build26NewTaskListInboxTests` (7,670 XCTest with 106 skipped, 926 Swift Testing) | pass |
| Android `testPreviewDebugUnitTest` without filters (7,063 with the Compose task) | pass |
| Android `compilePreviewDebugKotlin` against freshly generated Rust bindings | pass |
| `GOAT2DevCutover` with the real Rust library on `GOAT Dev iPhone`, paired to an isolated seeded host | see below |

- On the simulator: main thread, Open side chat, back, Open side chat showed the same conversation, and the host had one side chat.
  After the app was killed and a newer empty side chat was made on the host, a cold start went back to the conversation. No side chat
  was added. The question was sent from the host, because Phone Use could not type into the composer (`unknown_outcome`, twice).
- With `--tests` the Android Compose classes share one JVM and disturb each other. A wide filtered run failed 103 tests that pass
  without filters. `InboxCardInteractionTest` failed that way in 3 of 6 runs on the base `8d6554eaa5` too.
- `NOT RUN:` the Android emulator, a linked machine on real hosts, and a real older host.
- `NOT RUN:` an Android app with the Rust library in it. This machine has no NDK.
- `NOT RUN:` `Build26NewTaskListInboxTests`. `testALinkInADecisionOpensItsThread` hung in a window click.

## Open gap

- A side chat the person moved under another thread is not in the group of its main thread. If it is idle, the phone does not find
  it after a restart and starts a new one.
  A tap before the first answer of a connection is complete can start a new one too.
- On a linked machine without `group_rollups/1`, until it is updated: an idle side chat is not found after a restart. One that was
  archived or deleted elsewhere can open again until the app restarts or `/side <question>` starts another.
- The read has no filter for side chats, so it goes through every thread under the main thread, 100 at a time. With thousands of
  them the tap waits.
