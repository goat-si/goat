# Bot chat `@<bot>` thread-tag mentions and peer-bot conversation

Owner feedback 2026-12-13 on PR #5890: typing or picking `@<bot>` in a GOAT Bot chat should not
divert the person's message directly into the mentioned bot's own conversation (nor strip `@handle`
or switch screens). Instead, `@<bot>` works as a thread-tag mention inside the current chat, and
the current bot coordinates with the tagged bot's thread via GOAT's inter-thread messaging
(`thread.read` / `thread.send { waitForReply: true }`).

## Plan (4-layer vertical wiring)

| Layer | Change | Files | Proof |
|---|---|---|---|
| **Core** | Remove `send_input` bot-redirect (`route_bot_target`); resolve `ComposerContextRecord::Bot` and bot-owned local `Thread` records authoritatively from live `BotProfile`s into `<goat_context version="1">`; stamp peer-bot sender identity addendum on inter-bot `thread.send` turns | `crates/goat2-host-screen/src/screen/{bot_context.rs,binding_hints.rs,mod.rs}`, `crates/goat2-host-channels/src/bot_address.rs`, `crates/goat2-host-ports/src/core/dedupe_cache.rs`, `crates/goat2-host-core/src/core/{commands.rs,commands/execute_2_3.rs,actor/started.rs}` | `cargo test` (`bot_context`, `binding_hints`, `bot_target_tests`, `dedupe`, `goat2-host-channels`) |
| **Contract** | Validate `ComposerContextRecord::Bot` as a first-class context mention (not rejected as unconsumed); replace `ChannelInboundMessage.targetBotId` with `mentionedBots` array; regenerate TS/schemas | `crates/goat2-contracts/src/context.rs`, `packages/contracts/src/channelGateway.ts`, `packages/contracts-rs/**` | `cargo test -p goat2-contracts`, `pnpm -r typecheck` |
| **MCP / UI** | Client-runtime attaches `Bot` context records on the current chat's `send_input` and keeps pending rows in the current chat; Mobile `@` pick inserts `@<handle> ` inline (removes `"To <bot>"` chip, screen redirect, and unknown-handle send block) and extracts inline active-bot tags (single, multiple, Korean particles); Web `composerContextRecords` preserves `Bot` records and `BotChat` `@` menu offers active peer bots as inline thread-tag chips | `packages/client-runtime/src/{goat2/botChannelMethods.ts,goatBot/sendQueue.ts,state/channels.ts}`, `apps/mobile/src/features/goat-bot/*`, `apps/web/src/{composer/*,app/BotChat.tsx,surfaces.composer.types.ts}` | Vitest (`client-runtime`, `mobile`, `web`), iOS Simulator Release Hermes + Web UI proof |
| **Defaults / Prompts** | Add concise standing rule in `CORE_SESSION_RULES` for coordinating with tagged bots via `thread.send { waitForReply: true }` / `thread.read` and answering peer-bot messages concisely without empty acknowledgements | `crates/goat2-host-ports/src/bot/prompts.rs` | `cargo test -p goat2-host-ports --lib -- prompts`, `pnpm check:ratchets` |

## Decisions

- **Authoritative host resolution (fail-closed):** `ComposerContextRecord::Bot` carries `botId` and
  an untrusted display snapshot `name`. At prompt delivery time (`started.rs`), the host resolves
  each record against live `BotProfile`s behind `ContextRecordGate` and emits the bot's real
  `sessionThreadId`, `name`, `purpose`, and `thread.read` / `thread.send { waitForReply: true }`
  guidance. Archived or unknown bots emit `status="unavailable"` with the reachable bots notice and
  never expose archived thread ids.
- **Shared thread-tag enrichment across Mobile and Web:** local `ComposerContextRecord::Thread`
  records whose `threadId` matches an active bot's chat thread receive the same bot-coordination
  attributes (`botId`, `purpose`, `waitForReply: true`), so Web's `composer-thread` chip in `BotChat`
  and Mobile's `ComposerContextRecord::Bot` converge on one host behavior.
- **Peer-bot sender identity without growing `prompt-budget`:** when one bot messages another via
  `thread.send`, `started.rs` appends a host-framed `[GOAT: this sender is bot ... (botId ...). ...]`
  addendum from `goat2-host-screen::peer_bot_sender_addendum`, keeping `instructions_framing.rs`
  within the resident `prompt-budget` ratchet and `goat2-host-core` below its line budget.
- **Outbox backward compatibility:** `GoatBotOutboxRecordSchema` keeps legacy `routeTo` optional and
  `createGoatBotSendQueue.restore()` migrates any persisted `routeTo` entry into `mentionedBots` on
  the current chat so existing phone outbox files never get set aside.

## Verification

- **Base SHA:** `e941cd7f05106735756e26cb1df85f21022e6c4a`
- **Rust contracts & host:**
  - `cargo test -p goat2-contracts --test generated` (6/6 passed) & `cargo test -p goat2-contracts --lib -- context` (8/8 passed)
  - `cargo test -p goat2-host-screen --lib -- binding_hints bot_context` (7/7 passed)
  - `cargo test -p goat2-host-channels --lib` (254/254 passed)
  - `cargo test -p goat2-host-ports --lib -- prompts dedupe` (passed)
  - `cargo test -p goat2-host-core --lib -- bot_target_tests dedupe` (48/48 passed)
  - `cargo test -p goat2-host-bot --lib -- brief` (24/24 passed)
  - `cargo clippy -p goat2-contracts -p goat2-host-screen -p goat2-host-channels -p goat2-host-ports -p goat2-host-core --lib --tests -- -D warnings` (0 warnings)
  - `cargo build --bin goat2-host --bin goat2 --bin goat2-acp-mcp-bridge` (0 `.dSYM` bundles)
- **TypeScript packages, Web & Mobile:**
  - `pnpm --dir packages/client-runtime exec vp test run src/goat2/botChannelMethods.test.ts src/goatBot/sendQueue.test.ts` (46/46 passed)
  - `pnpm --dir apps/mobile exec vp test run src/features/goat-bot/useMobileGoatBotSession.test.tsx src/features/goat-bot/goatBotComposerTarget.test.ts src/features/goat-bot/GoatBotScreen.atTag.test.tsx src/features/goat-bot/goatBotOutboxStore.test.ts` (38/38 passed, incl. red->green P1 regression test for normal chat `taskId === null` forwarding `mentionedBots`)
  - `pnpm --dir apps/mobile exec vp test run src/features/goat-bot/` (157/157 test files passed)
  - `pnpm --dir apps/web exec vitest run src/composer/ src/bot-home/BotChatCleanView.test.tsx src/bot-home/BotChatPolish.test.tsx src/bot-home/BotChatUxChips.test.tsx` (83/83 test files, 580/580 tests passed, incl. `unit-compiled` and Chromium browser suites)
  - `pnpm --dir apps/web exec playwright test e2e/bot-mention-thread-tag.spec.ts` (1/1 passed; captured Web `BotChat` `@` menu and inline thread-tag chip screenshots)
  - `pnpm -r typecheck` / `pnpm --filter @goat2/web typecheck` / `pnpm --dir apps/mobile typecheck` (0 errors)
  - `pnpm check:i18n` (0 missing keys, 0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `node scripts/react-compiler-bailouts.ts apps/web/src/composer/useComposerTriggerSources.ts` (0 bailouts)
  - `pnpm check:ratchets`: 0 new regressions (`file-lines-over-1000` 0/0, `manual-memo-hooks` 25/25, `react-compiler-bailouts` 0/0, `prompt-budget` pass, `host-core-src-lines` pass; only pre-existing `rust-file-lines-over-1000` 135/134 on untouched `goat2-engine-codex/src/realtime.rs` from `d7819081f08`)
- **iOS Simulator Release Hermes E2E (Tier 4):**
  - Built `GOAT2Dev` Release (`iphonesimulator`, arm64, Hermes) after P1 fix, installed on shared `GOAT Dev iPhone`, paired via `scripts/mobile-paired-e2e.ts --platform ios --open-bot` to an isolated scratch host seeded with Replay (dev) + peer bots (`셔플`, `Researcher`), drove UI with GOAT Phone Use (`screen.phone()`): verified `@` tray lists active peer bots, picking `@셔플` inserts inline chip with no `"To 셔플"` redirect bar, sending stays in `GOAT`'s chat with Replay reply, and scratch host thread log recorded `input.accepted` with `contextRecords: [{ kind: "bot", mentionId: "bot_1", botId, name: "셔플" }]` while `셔플`'s thread stayed untouched.
- **Pre-PR C-Gate review:**
  - Round 1 caught P1 (`useMobileGoatBotSession.ts:1039` checked `taskId === undefined` instead of `taskId === null` on normal bot chats) + P2 (fenced code blocks in `goatBotComposerTarget.ts`, empty array stability in `botChatCards.ts`). All fixed with red->green test + rebuilt iOS Release Hermes app.
  - Round 2 returned `CLEAR` (0 P0/P1 remaining).
- `NOT RUN: Android emulator/Gradle build and live paid LLM multi-bot round-trip (tested on isolated Replay (dev) host + unit/integration suites).`
- `NOT RUN: full workspace cargo test --workspace (delegated to opt-in CI labels ci:rust-test and ci:rust-full on the PR head).`
