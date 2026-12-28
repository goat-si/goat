# Track C-2: Codex and Claude engine parity fixes

## Goal

Codex can read every built-in skill GOAT hands it, acts only on words the author typed, and asks for a new sign-in
when the old one has ended. Claude tells an MCP server "no" when the person said no, moves on from a used-up account
even when Claude Code reports the limit as an answer, and stays inside the permission mode chosen for the thread.

Class C4 (permissions and sign-in). Only `crates/goat2-engine-codex`, `crates/goat2-engine-claude` and this file change.

## Baseline & Audit Evidence

Baseline `8d6554eaa5` (2026-12-29). Paths are pinned to it. Everything below was read in the code and, where a test is
named under Verification Proofs, reproduced.

| # | Finding | Where |
|---|---|---|
| 1 | The Code Mode and Artifacts skill folders were not among Codex's extra skill roots | `crates/goat2-engine-codex/src/engine/start.rs:624` |
| 2 | Skill mentions were rewritten in the whole message, including reports and host notes (`€100USD` became `$100USD`) | `crates/goat2-engine-codex/src/attachments.rs:56` |
| 3 | `/goal` was read from the whole text. A message nobody vouches for could set a goal, and blocks the host adds after a typed `/goal` became part of the objective | `crates/goat2-engine-codex/src/engine/actor_dispatch.rs:47` |
| 4 | `refresh_token_reused` and `invalid_grant` under the code `other` marked the account but never asked for a sign-in | `crates/goat2-engine-codex/src/engine/actor_notifications.rs:192` |
| 5 | A declined MCP elicitation was answered `cancel` | `crates/goat2-engine-claude/src/engine/session.rs:578` |
| 6 | A quota or credit notice in a result without `is_error` ended the turn as done, so no account switch followed | `crates/goat2-engine-claude/src/engine/results.rs:73` |
| 7 | `--dangerously-skip-permissions` or `--permission-mode` in an instance's launch arguments replaced a stricter thread mode, at launch and when a running session took new settings. Only Plan was protected | `crates/goat2-engine-claude/src/launch/build.rs:152`, `src/engine/session.rs:649`, `src/engine/inner_control.rs:757` |

Already done before this work: Codex's `native_skill_snapshot()` (#7670), with tests in
`crates/goat2-engine-codex/tests/engine/native_skills.rs`. Nothing was added.

## Decisions

- **Authored words only.** Both rewrites use `EngineInput::verified_authored_range()`. Without a valid range the message
  goes out unchanged. Host text after a typed `/goal` still reaches the model with the prompt.
- **`/goal` has to open the message.** With host text in front of it, it stays an ordinary message, as before.
- **A `/goal` without a vouched author no longer runs.** This covers messages from chat apps and outside MCP clients. It
  matches `starts_goal` in `crates/goat2-host-ports/src/thread_rules.rs`.
- **Sign-in codes count only where Codex names no other cause:** no code, an unknown code, `other`, or HTTP 400 and 403.
  A message that mentions MCP is left alone, because an MCP server has its own sign-in.
- **A quota notice counts only when the model did not write it.** Claude Code's own messages carry the model
  `<synthetic>`, or the result comes without any message. The turn keeps its latest message, all text blocks together,
  with its author; a tool call clears it. The notice has to be the whole text. The wording comes from GOAT 1's Claude
  tests at `916b5ccc1b2` and from the review below. A model that repeats a notice word for word still finishes normally.
- **The thread's mode is the ceiling for every mode, not one of them.** Launch arguments can still narrow it. This is a
  behaviour change from GOAT 1 for an instance whose arguments ask for more than its thread allows. Full access, the
  default, is unaffected. `--allow-dangerously-skip-permissions` is passed only to a full access session.

## Active Branches/SHAs

| Branch | Scope | SHA |
|---|---|---|
| `feat/track-c-codex-claude-engine-parity` | code and tests | `ae5b46eb93` (2026-12-29) |
| same | review fixes | `32d2a1768a` (2026-12-29) |

## Review

Round 1, Neon (`gemini-4-neon`, high) on `b51055c054`, run by the coordinator: changes requested, two P1, both in the Claude quota
notice. The Codex changes, the permission ceiling and the MCP answer had no findings. Both P1 were reproduced as failing
tests and fixed in `32d2a1768a`:

- Notices that name no limit ("You've hit your limit"), "You're out of extra usage" and "Claude AI usage limit reached"
  were not recognized.
- A notice Claude Code marked as an error was dropped, so an empty result after it ended the turn as done. A quote split
  into text blocks counted as Claude Code's own, and a quote before a tool call hid a real stop after it.

Two P2 were fixed too: Claude may not edit the Code Mode and Artifacts skill folders, and
`--allow-dangerously-skip-permissions` no longer takes the flag after it as its value.

## Verification Proofs

Regression tests, run first on the unfixed code (all failed) and then on `32d2a1768a` (all pass):

| # | Test |
|---|---|
| 1 | `every_built_in_skill_folder_is_an_extra_root` |
| 2 | `a_mention_is_rewritten_only_in_the_authors_own_words` |
| 3 | `a_goal_is_only_the_words_its_author_typed`, `a_goal_command_nobody_vouches_for_is_an_ordinary_message` |
| 4 | `an_ended_sign_in_asks_for_a_new_one_and_a_quoted_code_does_not` |
| 5 | `claude_mcp_elicitation_bridges_interactively_and_tells_decline_from_cancel` |
| 6 | `a_quota_notice_claude_code_wrote_as_the_answer_is_a_usage_limit`, `a_credit_notice_claude_code_wrote_as_the_answer_is_a_billing_stop` |
| review P2 | `every_built_in_skill_folder_is_read_only` |
| 7 | `launch_arguments_never_widen_the_threads_mode`, `a_pinned_mode_never_widens_a_running_session` |

`an_answer_that_quotes_a_quota_notice_stays_an_answer` guards against false positives. Its first cases pass on
both; the split quote from the review failed first.

On `32d2a1768a`:

- `cargo test --locked -p goat2-engine-codex -p goat2-engine-claude --no-fail-fast` -> 1263 passed, 0 failed, 13 ignored,
  with `CLAUDE_CONFIG_DIR` set to an empty scratch folder.
- `cargo clippy --locked --all-targets -p goat2-engine-codex -p goat2-engine-claude -- -D warnings` -> exit 0.
- `cargo fmt --all -- --check` -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `.dSYM` bundles in `target/debug/deps` -> 0.

Without the scratch folder ten existing Claude probe and usage tests fail on this machine, before and after the change.
Its Claude settings file names a proxy, so the probe puts `--settings` before `auth status`, which the fake CLI does not
read (`src/probe/closed_network.rs`, `src/bin/fake_claude.rs`).

The existing goal tests now send an authored message, as the host does for a typed one.

NOT RUN: live Codex or Claude accounts, the 13 ignored tests, `goat2-host` and other dependent suites, Linux and Windows,
`pnpm check:ratchets`.

## Open Gaps

- The review fixes were not reviewed again by Neon.
- Codex is recognized by the error codes only. Whether a live Codex ever sends the refusal as prose without a code was not
  checked.
- A clock time in a Claude notice ("resets 5:20pm") is not read. The reset comes from Claude's limit events or the last
  usage reading, else the host estimates it.
- The probe tests should not depend on the machine's own Claude settings.
