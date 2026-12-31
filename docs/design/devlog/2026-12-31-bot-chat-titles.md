# Bot chat titles (#8041)

## Goal and audit

FEAT-8041 started at `ebfcb0ba2d80caa34db1fedb7242155d744b4a15` and fast-forwarded
to `origin/goat2` at `fdf5020d277546f37dc11bd88f3a2c9fbf56e843` before committing.
The goal is one automatic title per new bot conversation, preserving a person's name.

- On the base, `crates/goat2-host-core/src/bot/registry.rs:469` and
  `crates/goat2-host-bot/src/bot/chat_tabs.rs:347-376` seed the bot name.
  Explicit tab names and `rename_thread` set `TitleSource::Person`
  (`crates/goat2-host-core/src/core/commands/execute_4_5.rs:411-422`).
- `crates/goat2-host-ports/src/core/first_title.rs:50` excluded bots.
  GOAT 1 at `916b5ccc1b2` protected renames in
  `apps/server/src/orchestration-v2/threadTitleGenerationEffect.ts:24-35`
  and requested the initial title in `apps/server/src/orchestration-v2/Orchestrator.ts:5277-5310`.
  `apps/server/src/channels/ChannelBotSession.ts:310-311` disabled generation for channels.
- The TypeScript client folds card changes in `packages/goat2-client/src/hostClient/frames.ts:50-52,102-112`.
  Web reads the scoped title in `apps/web/src/bot-home/botChatTabs.ts:25-35`
  and desktop loads that UI in `apps/desktop/src/main.ts:188-193`.
  Neither needs a new title source.

## Decisions

- `4bc857d0af` admits a person's direct messages to registered bot sessions and tabs.
  The input append checks the source on the locked card. The existing job in
  `crates/goat2-host-core/src/thread_actions/title.rs:299-380` checks the pending
  request, title writes since admission, epoch and cursor before completion.
  Blanks start no job. A greeting seeds a title until the first task arrives.
- Android and iOS follow the owning machine's cards, including updates to idle
  tabs. `2034e1df3d` also shows a single chat's title if it differs from the bot
  name, as the web tab bar does. The bot's identity stays in the header.
- At the base, `crates/goat2-host-bot/src/bot/auto_hub/archive/history.rs:155-167,349,404,561-573`
  retains title text but discards its source. An explicit name can be identical
  to the default. Preserve titles on transferred chats using the existing
  Hub import marker. This keeps even an unused imported chat's default name.
  New chats created on the destination use the regular first-message rule.

## Verification

- The first-message decision probe failed on the base for a bot with a default
  name. It passed on `4bc857d0af` for that request, whitespace, a greeting and
  an explicit name. `cargo test --locked -p goat2-host --test thread_title`
  passed all 21 tests, including a rename to the same text during generation.
- Native test lanes reported the old behavior against `ebfcb0ba2d` with
  test-only changes. Android's `bo16_aChatIsRenamedFromItsTab` retained
  `Chat 2` after a title-only card update. iOS's
  `testAChatTabIsRenamedThroughTheAppsClient` retained the bot name.
- On `2034e1df3d`, the focused `@goat2/web` tab suites passed all 12 tests.
  Discipline, parity, ratchets, web localization and layer checks passed.
  The initial Kotlin size failure was resolved by keeping the card lookup
  with the roster models.

## Review follow-up

- At `4122209c59`, the moved-tab regression passed with 12 other selected
  `goat2-host-bot` tests. Without the import guard a greeting replaced a
  deliberately chosen name identical to the bot's name. The Android lane
  reported the idle tab regression green and rendered both color schemes.
- Independent review at `4122209c59` identified a routine arriving before a
  person, a delayed iOS title after rename, and an Android label matching
  the bot name. The routine-first regression failed with no pending or
  completed request after the direct message. `511486ba69` leaves the bot
  name eligible for a later task without sending the routine to a model,
  and Android checks title attribution before using a numbered fallback.
- The iOS lane reported all three selected Swift cases passing at
  `4122209c59`, including relayed Hub titles. The follow-up keeps one
  sequence and title per chat of the selected bot. Acknowledged local
  renames survive delayed generation and profile refresh until a matching
  echo or a newer manual title arrives. The regression covers both a
  delayed generated card and the later rename from another client.

NOT RUN: Full workspace builds and paired device E2E. The lane uses focused
crate checks and native headless previews. Local heavy-build preflight found
no kache or OpenSSL development headers. The scoped Rust build uses the
installed GCC library directory for the C++ runtime.

## Card ordering across reloads

At `b3c52744e6` review traced two further orderings on iOS. A profile reload
could reintroduce a stale title and an earlier rename response could hide a
later manual card. Use the latest accepted card throughout a bot's open and
closed chats. A gated service test delivers two manual cards before the RPC
returns. The live client test refreshes the profile after an out-of-order card.
Android reported all three focused tab and edit cases green at this commit.
