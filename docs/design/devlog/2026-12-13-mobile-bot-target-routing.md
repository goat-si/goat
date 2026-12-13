# Mobile GOAT Bot: real host-side `@bot` routing and a composer target

Stacked on PR #5878 (head `56bfa9055d0`, branch `goat/8ef80f49`). Owner decision 2026-12-13: `@<bot> message` typed in
a bot chat must actually reach that bot; the composer shows who the message goes to ("To 셔플", removable, default = the
chat's own bot); the sent message needs no inline bot logo or `@` chip.

## Investigation (what exists on goat2)

- No thread composer on goat2 routes a message to another bot or agent. The thread-side `@` foundation is the composer
  context record (`ComposerContextRecord`, `crates/goat2-contracts/src/context.rs:22`): a thread composer's `@` pills
  travel as `send_input.contextRecords`, are validated (`validate_composer_context_records`, `context.rs:190`) and gated
  by the actor's `ContextRecordGate` (`crates/goat2-host-core/src/core/actor.rs`, #5228). Reusable: the record channel,
  its validation, dedupe (`core/commands/dedupe_cache.rs`) and peer forwarding (`mcp/remote_dispatch/ui_control.rs`).
  Missing: a record kind that names a bot, and anything that routes on it.
- The `@name message` → bot resolver already exists for Slack: `parse_slack_bot_address` / `resolve_channel_bot_route` /
  `format_reachable_bots_notice` (`crates/goat2-host-channels/src/slack_oauth.rs:304-445`): active-only matching and a
  visible "Bot X is not available. Reachable bots: …" notice. It is defined and unit-tested but not called anywhere.
  Reusable: candidate model, active rule, reachable-bots notice.
- Bot chat delivery: mobile `queue.submit` → `channel.ingest` → `ingestGoat2BotMessage`
  (`packages/client-runtime/src/goat2/botChannelMethods.ts:320`) → `send_input` on the chat's thread →
  `execute_3` (`crates/goat2-host-core/src/core/commands/execute_2_3.rs:689`). A client `send_input` is always the
  person's input (`InputSource::User`, `core/commands/send.rs:371`); `send_input` already answers with the thread the
  input landed in (`CommandValue.thread_id`). Phone policy gates `send_input` by scope only (`orchestration:operate`,
  `crates/goat2-host-ws/src/ws/phone_policy.rs:264`), not per thread.

## Plan

| Layer | Change | Proof |
|---|---|---|
| Contract | `ComposerContextRecord::Bot { mentionId, botId, name? }`: "this person's message goes to that bot". Consumed by the host, never delivered to an agent. An older host rejects the unknown kind (strict tag) instead of delivering to the current bot. Regenerated TS/schema. | contracts tests, generated check |
| Pure logic | Lift `BotRouteCandidate` + `format_reachable_bots_notice` from `slack_oauth.rs` into `goat2-host-channels/src/bot_address.rs` (re-exported, Slack unchanged); add `resolve_bot_target` (active-only, current bot = stay, else route, else visible refusal). | unit tests |
| Host | `send_input`: a `bot` record on a person's bot-chat message routes the input to the target bot's session thread before every other check (model guard, override, archive, attachments, context gate all apply to the target). Unknown/archived target, two targets, a non-bot source thread → refusal `bot_target_unavailable`/`invalid_request`, nothing written. `start_thread` and other senders refuse a `bot` record. | host tests: routed, default, self-target, unknown, archived, two targets, start_thread |
| Client runtime | `ChannelIngestInput.targetBotId` → `contextRecords:[{kind:"bot"}]`; the result's conversation is the thread the host named; `bot_target_unavailable` → `ChannelGatewayError.deliverableProblem`. Send queue entries carry an optional target so the pending bubble sits in the target's chat. | client-runtime tests |
| Mobile | `@` pick of another bot sets the composer target (removes the typed `@query`); "To <bot>" row with remove; a typed leading `@handle` resolves at send (unknown → inline error, nothing sent); after a routed send the target's chat opens. Inline bot chip path from #5878 removed (`composerBotMentions.ts`, `botMentions` editor prop, Swift/Kotlin bot chip drawing). | composer/pane/screen tests, iOS simulator before/after |

## Decisions
- 2026-12-13 (P): explicit record over host text parsing. Parsing a leading `@word` on the host would change web/desktop bot chats
  (bare `@path` mentions) and leave their pending bubbles stuck; the record is opt-in per client and fails closed on old hosts.
- 2026-12-13 (P): a routed message is the person's own input in the target bot's chat; nothing from the source bot's chat
  (history, memory, notes) travels with it. Its context records go through the target thread's `ContextRecordGate`.

- 2026-12-13 (B): the routing decision lives in `goat2-host-channels/src/bot_address.rs` (`route_bot_target`, pure over
  `&[BotProfile]`), next to the Slack candidate model it reuses; host-core only calls it (`core/commands/execute_2_3.rs`
  `send_input`, before `validate_composer_context_records`) and keeps resends matching after a restart
  (`core/commands/dedupe_cache.rs`, `addresses_a_bot` / `same_logged_records`). Reason: the `host-core-src-lines`
  ratchet (PART_HOT_W4) leaves host-core no room for domain logic. `validate_composer_context_records` refuses any
  `bot` record that is still present, so `start_thread`, agent sends and anything but a person's bot-chat
  `send_input` refuse one without new host-core code.
- 2026-12-13 (B): mobile. A `@` pick of a bot sets the composer recipient (`GoatBotComposerPane`, "To <bot>" chip in
  `GoatBotAnsweringChip.tsx` beside the answering chip it mirrors); the typed `@query` leaves the text. A hand-typed
  leading `@handle` is read at Send (`goatBotComposerTarget.ts`): another bot routes, the chat's own bot or a machine
  label stays text, anything else shows "No active bot is named @x" and sends nothing. Only bots on the chat's machine
  are offered (`useGoatBotRecipients.ts`). The pending row sits in the target's chat (send queue `routeTo`) and that
  chat opens after Send. A host refusal shows on the row in the host's words (`deliverableProblem`), not retried.
- 2026-12-13 (B): #5878's inline bot chip path is removed (`apps/mobile/src/lib/composerBotMentions.ts`, the
  `botMentions` editor prop, the Swift/Kotlin `botAvatar` drawing); its Android `setSelection` guard is kept. The
  `@` tray with bot avatars stays. `GoatBotScreen.tsx` (shared with #5864/#5866) changes by a few lines only.

## Verification (head after this entry; branch goat/43bfae59, PR #5890, issue #5889)

- Red first: `bot_target_tests` 3/4 failed with the `route_bot_target` call removed; client-runtime routing tests 2/2
  failed without the implementation; the new mobile screen tests 3/3 failed on #5878's head (and the target module
  test could not load there). All green on this head.
- `cargo test -p goat2-host-core --lib -- bot_target_tests dedupe` 49 pass; `cargo test -p goat2-host-channels --lib`
  242 pass; `cargo test -p goat2-contracts --lib context` 8 pass and `--test generated` 6 pass after
  `GOAT2_CONTRACTS_BLESS=1`; `cargo test -p goat2-host-screen --lib binding_hints` 4 pass; clippy on the four touched
  crates clean of warnings in the touched code.
- client-runtime `vp test run` (botChannelMethods, sendQueue) 32 pass; `pnpm --dir apps/mobile run test` 9955 pass,
  1 fail in `reactCompilerCoverage` on the untouched `src/features/settings/MobileBotChannelsByobParts.tsx` (recorded as
  failing in #5878's devlog).
- typecheck 0 errors: contracts, contracts-rs, client-runtime, mobile, web, desktop. `pnpm check:ratchets` pass
  (`host-core-src-lines` 110328/110330); `pnpm check:i18n` 0 missing; frontend layers ok; discipline 0 findings.
- iOS simulator (2026-12-13, head 9e85bf92aa1, code unchanged after it): Release Hermes build on GOAT Dev iPhone paired
  to an isolated scratch host (scripts/mobile-paired-e2e.ts --open-bot, member bot 셔플 added there), run by the origin
  on the Mac with Xcode; this task's machine has none. Seen in the captures (pr-assets pr/5890/9e85bf92aa18-after-*):
  the @ tray with bot avatars; picking 셔플 shows "To 셔플" with an empty box and no @ text; after Send 셔플's chat opens
  with the person's message and the Replay reply; GOAT's chat does not hold it; "@ghost hi" shows "No active bot is
  named @ghost. Pick one from the @ list." and sends nothing. Before: #5878's captures of its head 56bfa905.
- Follow-ups (P3, not in #5890): the placeholder still reads "Message GOAT" while the chip says To 셔플; a hand-typed
  @word shows the editor's generic mention style until Send, as on goat2 before #5878.
- NOT RUN: Android emulator / Gradle (the Kotlin files return to their `goat2` versions plus #5878's `setSelection` guard).
- NOT RUN: live LLM turn in the target bot's chat (routing proven against the real `send_input` path in host tests).
