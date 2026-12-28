# Mobile side chat: go back to the one that is open

Status: the fix is on the lane branch and in review. Base `8d6554eaa5`. The row and the list of side chats wait for the owner.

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
- The one opened last is remembered while the app runs. After a restart the cards decide. The host never folds side chat cards out
  of the paged feed (`crates/goat2-host-ws/src/ws/project_pages_fold.rs`, `at_rest`), so no host change was needed.
- Android's Inbox had its own lookup, which took the newest side chat even when it was empty. It uses the shared rule now, and the
  old lookup is deleted.

## Proof

The new tests failed before the fix: three starts instead of one on iOS, and a new side chat after a restart on both apps.

| Check | Result |
|---|---|
| `cargo test -p goat2-client-core --test side_chats_golden` (15 shared vectors) | pass |
| `cargo clippy -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings`, `cargo fmt --check` | pass |
| iOS `swift test`, side chat and neighbouring suites (190 XCTest, 13 Swift Testing) | pass |
| Android `testPreviewDebugUnitTest`, side chat and neighbouring classes (72) | pass |

- `NOT RUN:` iOS Simulator and Android emulator. The shared simulator is in use by a battery measurement.
- `NOT RUN:` an Android build against the Rust library. This machine has no NDK. The generated Kotlin binding has the function.
