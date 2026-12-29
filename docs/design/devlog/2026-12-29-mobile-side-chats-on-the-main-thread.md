# Side chats on the main thread (iOS and Android)

Second part of the mobile side chat work. The first part (#7736, `2026-12-29-mobile-side-chat-resume.md`) made "Open side chat" go back
to the open side chat. A main thread still gave no sign that it had one.

## Decisions

- The side chats are on the one status line above the composer. Nothing else stacks there (owner, 2026-12-26).
- With nothing else to say they are the whole line, for example "Side chats: 2 · New answer". Beside a goal, agents or a stop they are a
  symbol with the count, and a dot when there is something to see. The symbol has its own tap.
- One side chat opens at once. With several, a list opens. It also starts a new one, and so does the thread menu.
- `/side <question>` starts a new side chat, as on the desktop. The older ones stay in the list.
- Shown are the side chats with a conversation or a state, and the one opened last. If all are empty, the newest is shown.
- The most urgent state wins, in the order needs you, working, failed, new answer.
- With the largest text, an Emergency stop or Force stop takes the place of the symbol. The thread menu still opens the side chat.

The rule is `shown_side_chats` in `crates/goat2-client-core/src/domains/side_chats.rs`. Rust, Swift and Kotlin replay the same vectors.

## Loading

Current hosts leave idle side chats out of their first answer. An open thread reads its group once for each list the host sends, at most
three pages of 100, and only when the host counts threads under it. A failed read waits 30 seconds.

## Review

One independent review (Opus, two rounds). Round 1 found three P1s, all fixed with tests that fail without the fix:

- On iOS the line never showed for a thread of a linked machine, or for one opened before the connection.
- Idle side chats left the line when the host started its list over on the same connection.
- A refused read was repeated with every change of the list.

Round 2 passed. Its note about two reads at once on Android is fixed too. The changes after it are the separator, answers without
Markdown, and the room for an urgent stop. They had no further review.

## Known gaps

- With more than 300 threads under one main thread, an older idle side chat can be missing from the line and the list. "Open side chat"
  still reads every page.
- After a failed read nothing asks again until the list changes.
- A restart of any linked machine's list makes the open thread read its group again.

## Checks

On `ac0fcb7040`, which has `goat2` at `2861c220c9` merged in.

| Check | Result |
|---|---|
| iOS `swift test --skip Build26NewTaskListInboxTests` (7,784 XCTest with 108 skipped, 931 Swift Testing) | pass |
| Android `testPreviewDebugUnitTest` without filters (6,413, and 790 in the Compose task) | 1 test fails, see below |
| Android side chat and status line tests against the Rust library | pass |
| `cargo test -p goat2-client-core` (1,120), `cargo test -p goat2-client-ffi` (677) | pass |
| `cargo clippy -p goat2-client-core -p goat2-client-ffi -- -D warnings`, `cargo fmt --check` | pass |
| `pnpm check:parity`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD` | pass |
| `GOAT2DevCutover` with the Rust library on `GOAT Dev iPhone`, paired to an isolated seeded host | see below |

- The Android failure is `PerfCReactivityQuiesceTest`. It names `AgentApprovalsScreen.kt` from #7723, which this branch does not touch.
- On the simulator a cold start showed both seeded side chats with "New answer". The list opened the older one, Back kept both, and only
  the opened one lost "New answer". "New side chat" started a third, and all three stayed in the list.
- `NOT RUN:` an Android emulator or an Android app with the Rust library in it. This machine has no NDK. The Android pictures are headless
  renders of the whole thread screen.
- `NOT RUN:` a linked machine on real hosts, VoiceOver, TalkBack, and typing `/side <question>` on a device.
- `NOT RUN:` `Build26NewTaskListInboxTests`, which hangs in a window click on this machine.
