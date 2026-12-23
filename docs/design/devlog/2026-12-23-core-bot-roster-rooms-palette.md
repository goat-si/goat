# Shared bot roster, rooms and colors (Shared-Core A2)

## Goal

iOS, Android and the web show the same bots in the same sections, with the same badges and the same colors, from one set
of rules. This branch (`feat/core-bot-roster-rooms-palette`) adds the rules, their FFI and the web switch. The native
apps adopt them in a second pull request.

## Baseline and audit

Baseline `8b5d929483`, 2026-12-23. Read from code at that commit.

- `project_roster` had no unread count, pin sections, machine count, single activity state or resolved color, so both apps
  kept their own: iOS in `LiveGoatCoreClientProjections.swift`, `BotsState.swift` and `BotsViewModel.swift`, Android in
  `LiveBotRoster.kt` and `BotRosterModels.kt`. Only an iOS test reads the shared projection.
- The web stores a palette name (`zinc`) as `face.color`. Android `BotAvatarChoice.kt` accepts `#RRGGBB` only, so a bot
  colored on the web has no color there. The palette existed five times: `shapes.ts`, `mobile_ui_contracts.rs`,
  `BotFacePresets.swift`, `SettingsBotColorOption.swift` and `LiveBotRosterFrames.kt`.
- No host, contract or client had a shared room. No palette has separate light and dark values: the one theme rule is that
  the GOAT head uses the theme's ink when no color was chosen.

## Decisions

- A room is a thread board with two or more different bots among its active members (confirmed by the coordinator). The
  client passes the boards it reads. No frame or contract changed.
- The repository has no WASM client. The TypeScript twins follow the existing pairs: `colors.ts` in `packages/bot-face` with
  `bot-colors.json`, and `botRoster.ts` in `packages/goat2-client` with `bot-roster.json`.
- TypeScript holds only what the web draws: colors and the desktop roster. The web has no rooms screen and no phone layout.
  A first version had TypeScript twins of both. The unwired seams ratchet refused the unused rooms, and the unused phone
  layout was in the first frame's JavaScript, which has no room left. Rust answers both from `bot-roster-native.json`. When
  the web gets a rooms screen, write its twin from the current `rooms.rs` and that fixture.
- The phone and desktop layouts stay different, because both shipped. They are two styles of one function.
- A three digit hex now resolves to six digits. The color is the same.
- Where the phones disagreed: a bot is working or waiting when any open chat is (iOS). A failed chat does not count as
  waiting (Android, web). Unread adds up open chats (iOS) and leaves out only the chat on screen; Android clears the whole
  bot. Without a main bot, nothing is fixed in the pinned row (Android). A pin is refused when the row is full (Android).
- A queued chat is working unless its workspace could not be made, as on the web. iOS counts every queued chat today.
- A hidden bot keeps its pin only while there is space: a new pin may take its place.
- Members are sorted by name (iOS). Android lists them in arrival order today, so its default pins can change.
- A thread that moved with its bot can be on two machines. The member's machine is the one the client names, else the one
  whose label is `hostName`, else the machine that keeps the board, else the only one that has the thread. The host sends
  `hostName` for its own members too.

## Known limits

- When a machine was renamed on the device, its members on another machine's board are matched by thread id alone.
- While a member's machine has not sent its bots, an old copy of the thread on a third machine can stand in for it.
- `VALID_BOT_COLORS` in `crates/goat2-host-ports` is still a separate list of the same 11 names.

## Checks

Observed on Linux, debug builds, at `0b5f35d846` (this branch with `goat2` at `519c601d89` merged in; the conflicts were import
lines of `BotFaceV1.tsx` and `face.test.ts`). Later commits change this file only.

- `cargo test -p goat2-client-core -p goat2-client-ffi`: 1,471 passed, 1 failed. The failure,
  `background_time_expiring_ignores_concurrent_phase_and_preceding_resign_under_exclusive_lock`, passed 20 of 20 times alone.
  Before the merge, at `9743ed4b4e`, all 1,434 passed. An earlier run with other builds going timed out once in
  `room_events_carry_their_room_id_survive_a_failing_sink_and_end_at_stop`, which passed five times alone. Both race threads
  against a clock, and this branch touches neither area.
- Clippy with warnings denied and `cargo fmt --check` are clean.
- `@goat2/client` 3,729 and `@goat2/bot-face` 105 tests pass. `apps/web` face, bot home, bot settings, inspector and UI state,
  browser tests in Chromium included: 882 passed, 10 failed, all in `ToolsCard.test.tsx` after its first test ran over five
  seconds. Alone, that file passes 11 of 11 here and on `goat2`.
- `pnpm -r typecheck`, `check:parity`, `check:frontend` and `check-discipline.ts` pass.
- `check:ratchets` passed before the merge. It now fails one ratchet, `host-core-src-lines` (88,367 of 88,000), which `goat2`
  brings: `crates/goat2-host-core` is identical there.
- First frame JavaScript of the bots page: 2,587,714 of 2,590,000 bytes gzip. Before the merge this branch added 465.
- Independent review of `9743ed4b4e`, two rounds. Round 1: 1 P1, 2 P2, 7 P3, all settled. Round 2: approved, 3 P3. Two were
  about this file. The third is the old copy under Known limits. The merge was not reviewed again.

NOT RUN: CI, macOS and Windows, workspace and release builds, the Swift and Kotlin apps against the new bindings, and
the size of the native library.
