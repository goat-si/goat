# External Channel Message Provenance

## Goal
Ensure every external message or external trigger delivered to a GOAT 2 engine turn, mid-run steer, replay, or active session rule carries clear, uniform, untrusted-data-escaped provenance (platform, connection, workspace/server, room name+id+kind, thread id, sender name+id, message id, genuinely available read tools, and reply delivery) through one shared platform-neutral model, with compile-time and conformance-test guards that make omitting provenance for any new messenger fail immediately.

## Baseline & Audit Evidence
- Baseline commit: `9c315f11d927b223ae4fc35f5f9b5aac4787c683` (`goat2`, 2026-12-28).
- Observed in code at baseline:
  - `crates/goat2-contracts/src/log/input_events.rs`: `InputSource::{Slack, Discord, Telegram, Sidecar}` stored raw IDs only and lacked human-readable name or DM fields.
  - `crates/goat2-host-ports/src/core/instructions_framing.rs`: `MessageSender::from_queued` dropped `connection_id`, `thread_ts`, `message_ts`, `reply_address` (Slack), `connection_id`/`thread_id`/`message_id` (Discord), `connection_id`/`message_thread_id`/`message_id` (Telegram), and `conversation_id` (Sidecar), and rendered separate per-platform raw-ID lines without names, room kinds, or available GOAT tools.
  - `crates/goat2-host-channels/src/agent_rule.rs`: `session_rule` only generated an active-workspace rule for Slack; Discord, Telegram, and Sidecar conversations received only generic owner-conversation text.
  - `crates/goat2-host-channels/src/channel_tools.rs`: Discord and Telegram prepended a parallel `GOAT_UNTRUSTED_CHANNEL_IDENTITY` XML-like block (`channel_tools::with_identity`) directly into message text.
  - `crates/goat2-host-ports/src/core/handoff.rs`, `crates/goat2-host-ports/src/core/fork/history.rs`, `crates/goat2-host-ports/src/core/git_text_context.rs`: replay/digest paths formatted user messages without full external channel provenance.
  - `crates/goat2-host-ports/src/scheduled_tasks/app_events.rs` and `crates/goat2-host-scheduler/src/email_trigger.rs`: app-event and email webhook triggers lacked structured, escaped platform/connection provenance headers.

## Decisions
1. **One model** (`crates/goat2-host-channels/src/provenance.rs`). Channel messages (`InputSource`) and routine triggers (`TriggerSource`: email, app event, webhook, MCP event) map into `ExternalMessageProvenance`. `render_external_message_note` writes the note and `render_active_channel_session_rule` the session rule. Nothing else writes such text.
2. **Contract**: optional name and DM fields on `InputSource::{Slack, Discord, Telegram, Sidecar}`. Old logs decode. Bindings regenerated.
3. **Names never wait.** They are recorded with the message when it arrives, from the event or from data that step had already loaded. Later, only the in-memory Slack name cache can add one. No store or network read happens for a name.
4. **Read tools come from the executors' own checks** (`own_read_tools` for Slack, `read_tools` on the Discord and Telegram runtimes), run off the actor for at most 250 ms (`bounded_tool_check`). Past that the note says `not checked` and the message goes out.
5. **Reply status**: `automatic` for a live channel message, `not automatic (parent thread's room)` for a child, fork or side chat, `none (earlier message)` for replays, `none` for triggers.
6. **Slash commands from a channel are always attributed.** `/new`, `/link` and `/goat` are handled by the channel before any engine. `/compact` still compacts on Codex, Pi and OMO, which classify the raw text. Other engines now read a bare command from a linked Slack sender as ordinary text; from Discord and Telegram that was already so, because their identity block followed the text.
7. **Literals**: `frame_literal` also writes currency signs, a leading `@` or `/` and the colon of `-context:` as JSON escapes, because routine prompts are scanned for skills, mentions and context links.
8. **Omission guards**: no wildcard arm in any match over the two enums. `external_platforms!` generates the platform enum together with `ALL`, and the conformance fixture match lists every platform.
9. **Replaced and deleted**: the per-platform fields of `MessageSender`, `channel_tools::with_identity` (`GOAT_UNTRUSTED_CHANNEL_IDENTITY`), `agent_rule::slack_rule`, and the second lineage walk in `slack_origin.rs` (`resolve` now reads `resolve_channel_origin`).

## Independent review
Round 1 (Codex `gpt-6.1-terra`, xhigh, commit `1dc9ca420f`): changes requested.

| Finding | Result |
|---|---|
| P1 bare slash command loses attribution | Fixed (decision 6). Covered for turn, steer and replay. |
| P1 name lookup reads stores on the turn path | Fixed (decisions 3 and 4). |
| P2 `slack.thread_read` missing in a DM | Fixed. Tool list and executor share their predicates; a test compares them over every combination. |
| P2 history ignores the disclosure check | No change needed: the note names history of the conversation's own room, and `check_disclosure` accepts that room before any member lookup. The same test runs the executor and confirms it. |
| P2 replays and children claim automatic replies | Fixed (decision 5). |
| P2 email and app events bypass the model | Fixed. Plain webhooks and MCP events had no note at all and now use it too. |
| P2 wildcard arms in `slack_origin.rs` | Fixed, also in `capabilities.rs` and the Hub connector. |

Checking the replay paths also found the bot's recent-conversation brief, the proactive summary and remote thread reads showing channel messages without their origin. They now carry the note.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/channel-message-provenance` | channel-provenance lane | Shared external channel provenance, guards, replays, triggers, ruleset | uncommitted working tree on base `9c315f11d927` (2026-12-28) |

## Verification Proofs
All results below observed on the working tree on base `9c315f11d927` (re-verified on final commit SHA before PR):
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> PASS (7/7)
- `cargo test -p goat2-contracts` -> PASS (1,102 passed across 164 test targets, 0 failed)
- `cargo test -p goat2-host-bot` -> PASS (594 passed, 0 failed)
- `cargo test -p goat2-host-channels` -> PASS (537 passed: 533 unit + 1 `native_default_slack` + 3 `outbound_upload_guard`, 0 failed)
- `cargo test -p goat2-host-ports` -> PASS (763 passed: 758 unit + 4 `channel_provenance_conformance` + 1 `untrusted_json`, 0 failed)
- `cargo test -p goat2-host-scheduler` -> PASS (169 passed, 0 failed)
- `cargo test -p goat2-host-slack` -> PASS (46 passed, 0 failed)
- `cargo test -p goat2-host-mcp-dispatch` -> 870 passed, 1 ignored, 1 timing flake (`mcp::thread_groups::tests::force_stop_answers_when_the_engine_never_stops`) in full parallel run; re-run `cargo test -p goat2-host-mcp-dispatch --lib force_stop_answers_when_the_engine_never_stops` -> PASS (1/1)
- `cargo test -p goat2-host-core --lib -- sender_note_attributes external_channel_turn_steer_and_session_rule_carry_shared_provenance prompt_budget` -> PASS (7/7)
- `cargo test -p goat2-host-core --lib` -> 821 passed, 3 ignored, 1 unrelated pre-existing environment failure (`terminal::tui_tests::claude_tui_hands_off_a_private_instance_and_releases_it_on_exit` returned `not_available` because `claude` CLI is not installed on the test host)
- `cargo clippy --no-deps --tests -p goat2-contracts -p goat2-host-channels -p goat2-host-ports -p goat2-host-scheduler -p goat2-host-slack -p goat2-host-mcp-dispatch -p goat2-host-bot -p goat2-host-core -- -D warnings` -> PASS (0 warnings, 0 errors)
- `cargo fmt --all -- --check` -> PASS
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`
- `pnpm -r typecheck && pnpm --filter @goat2/client test` -> PASS (370 test files, 5,027 passed, 0 failed)
- `pnpm check:ratchets && python3 scripts/check-layers.py --manifests` -> PASS (0 regressions, 80 crates, 0 layer violations)
- **Guard-failure proof 1 (compile-time exhaustiveness)**: temporarily removed the `InputSource::Telegram` arm from `provenance_from_input_source` in `crates/goat2-host-channels/src/provenance.rs`; `cargo check -p goat2-host-channels` failed with `error[E0004]: non-exhaustive patterns: &goat2_contracts::InputSource::Telegram { .. } not covered`. Restored immediately.
- **Guard-failure proof 2 (conformance test required-field check)**: temporarily omitted `room:` from `render_external_message_note` in `crates/goat2-host-channels/src/provenance.rs`; `cargo test -p goat2-host-ports --test channel_provenance_conformance` failed (`external_channel_provenance_conformance_all_platforms` panicked on missing `room: channel "eng-ops" ("C01XYZ")`; `replay_paths_preserve_external_channel_provenance` also failed). Restored immediately and re-verified 4/4 PASS.
- `NOT RUN:` live Slack / Discord / Telegram round-trip message sends (left to owner per delivery rules); full workspace `cargo test --workspace` (scoped to the 8 affected crates); Windows/Linux cross-OS host test run (left to CI / post-merge).

## Open Gaps
1. Commit changes, run `node scripts/check-discipline.ts origin/goat2 HEAD`, and run independent review with Codex `gpt-6.1-terra` (`xhigh`).
2. Resolve any P0/P1 findings from independent review, update tip SHA in this devlog, push branch, and open PR against `goat2`.
