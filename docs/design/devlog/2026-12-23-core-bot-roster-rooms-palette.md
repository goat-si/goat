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
  layout was in the first frame's JavaScript, which has no room left. Rust answers both from `bot-roster-native.json`. Commit
  `64be643e4f` has `botRooms.ts` for the day the web gets the screen.
- The phone and desktop layouts stay different, because both shipped. They are two styles of one function.
- A three digit hex now resolves to six digits. The color is the same.
- Where the phones disagreed: a bot is working or waiting when any open chat is (iOS). A failed chat does not count as
  waiting (Android, web). Unread adds up open chats (iOS) and leaves out only the chat on screen; Android clears the whole
  bot. Without a main bot, nothing is fixed in the pinned row (Android). A pin is refused when the row is full (Android).
- Members are sorted by name (iOS). Android lists them in arrival order today, so its default pins can change.
- A thread that moved with its bot can be on two machines. The member's machine is the one the client names, else the one
  whose label is `hostName`, else the machine that keeps the board. The host sends `hostName` for its own members too.

## Known limits

- When a machine was renamed on the device, its members on another machine's board are matched by thread id alone.
- `VALID_BOT_COLORS` in `crates/goat2-host-ports` is still a separate list of the same 11 names.
