# Bot runtime mode (issue #4407)

## Goal
A person can pick the runtime mode (Supervised / Auto-accept edits / Auto / Full access) in GOAT Bot
chats on web and mobile, `Cmd+Shift+A` opens that picker there as in thread chats, each bot keeps a
default runtime mode (Settings > Bots & Channels, `bot.update`), and a full-access thread or child
task no longer asks a person to approve GOAT MCP tool calls. Runtime mode stays approval UX only: it
never widens bot capabilities, tools or memory isolation.

## Baseline & Audit Evidence
Baseline `origin/goat2` d5e5c350e2 (2026-12-08). Findings (inferred from reading code at that commit):

- Web hid the picker in bot chats: `apps/web/src/v1/seam/goat2/composer/V1ThreadComposer.tsx:182`
  (`showRuntimeMode = variant !== "bot" && ...`). With no trigger, the `composer.mode` shortcut found
  nothing to open.
- The host already accepted `change_thread {runtimeMode}` on a bot thread
  (`crates/goat2-host-core/src/core/commands/execute_4_5.rs`, bot branch); `BotProfile`,
  `update_bot`, `create_bot` and MCP `bot.update` carried no runtime mode.
- A bot thread below full access cannot start full-access children: `task.create` refuses a broader
  child (`runtime_mode_escalation_denied`, `crates/goat2-host-core/src/mcp/remote_dispatch/task_create.rs:86`).
- Approval paths in full access, per engine: Claude allows every `mcp__goat__*` call in
  `bypassPermissions` (`crates/goat2-engine-claude/src/engine/inner_control.rs`); ACP allows by
  `operation_disposition` (`crates/goat2-engine-acp/src/policy.rs`); host write gates only hold writes
  (`crates/goat2-host-core/src/control/gate.rs`). Codex auto-accepted only the
  `mcpServer/elicitation/request` form (`crates/goat2-engine-codex/src/engine/actor_turns.rs`).
  Codex asks an MCP tool approval as `item/tool/requestUserInput` (question id
  `mcp_tool_call_approval_<id>`, options `Allow` / `Allow for this session` / `Cancel`) when its
  `tool_call_mcp_elicitation` feature is off (read in upstream codex-rs `core/src/mcp_tool_call.rs`,
  `features/src/lib.rs`; default on). GOAT showed that question to the person in every mode.

## Decisions
- `BotProfile.runtimeMode` is optional; absent means the host default (full-access,
  `docs/DECISIONS.md`), so existing `bots/<botId>.json` files load unchanged.
- `update_bot` / `create_bot` apply the mode to the bot's own thread through its actor
  (`change_maybe_serialized`) and the profile follows; the bot chat picker (`change_thread` on the bot
  thread) updates the profile too, as the model picker does. Unknown modes are refused.
- MCP `bot.update {runtimeMode}` keeps its always-on person approval and is refused before any card
  when the mode is broader than the calling thread's (`runtime_mode_escalation_denied`), checked again
  after approval. Slack channel threads keep their own ceilings (untouched).
- Codex engine: in full access only, a single `mcp_tool_call_approval_*` question offering `Allow` is
  answered `Allow` (accept once, never a session or persistent grant). Every other question, and every
  other mode, still reaches the person.
- Web: `Cmd+Shift+A` opens the bot chat picker exactly as in thread chats (no bot-only cycling).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_feat_4407_bot_runtime_mode` | #4407 lane | contracts, host, Codex engine, web, mobile, v1 client runtime | see PR (2026-12-08) |

## Verification Proofs
Observed on the working tree before the first commit (2026-12-08):

- Red first: `cargo test -p goat2-engine-codex --test engine full_access_answers_codex_mcp` failed with
  the `actor_turns.rs` change removed (the MCP question was shown), passed with it.
- Red first: `cargo test -p goat2-host-core --lib bot::runtime_mode_tests::the_bot_chat` failed with the
  profile-follow change in `execute_4_5.rs` removed, passed with it.
- Red first: `bot_update_runtime_mode_never_exceeds_the_callers_mode` returned `needs_human` while the
  check ran only after the approval gate; passes with the precheck.
- `cargo test -p goat2-host-core --lib bot::runtime_mode_tests` -> 4 passed.
- `cargo test -p goat2-engine-codex --test engine full_access` -> 2 passed; `--test approvals` -> 5 passed.
- `cargo test -p goat2-host --test mcp_control_extended` -> 10 passed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> 6 passed (TS and schemas regenerated).
- Web: `pnpm --filter @goat2/web test src/bot-home/BotChat.test.tsx src/settings/bot/BotSettings.test.tsx src/ui-state/v1ShortcutsDispatch.test.ts` -> 52 passed; `pnpm --filter @goat2/web typecheck` passed.
- Mobile and v1 (reported by the mobile subagent, Terra xhigh): mobile goat-bot tests 32 passed,
  `@goat/client-runtime` botMethods 11 passed, `@goat/contracts` channelGateway 17 passed, typechecks passed.
- `cargo fmt --all --check`, `git diff --check`, `node scripts/check-discipline.ts` (0 findings),
  `pnpm run check:ratchets` passed.

NOT RUN: GOAT Dev iPhone simulator check of the mobile picker (Linux machine); visual browser check of the
web picker; full workspace test suites (CI owns them).

## Open Gaps
- Exact-head Linux clippy, `cargo xwin clippy` (Windows), Terra xhigh review and PR fast CI are recorded
  below once they run.
