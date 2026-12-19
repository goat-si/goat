# Bot Sprint W3-B14: unshipped unlocks (freshSession, inbox reports, cross-thread attachments, bot skill limits)

## Goal
Backlog B-14 (lane W3-B14): ship four options GOAT 2 accepted in its schemas but refused or did not
enforce, removing their `Unshipped::*` refusals and shrinking `unwired-stub-placeholders`:
`freshSession` on scheduled tasks, `reportDelivery: "inbox"` on `thread.launch`, `thread.send_attachments`
to another thread, and a bot's `tools.skills` limits (refused on every engine before). Out of scope and
untouched: `Unshipped::WebhookSchedule` (W1-A), `CheckpointFork`, `CheckpointMergeBack`, `Feed`,
`apps/mobile/`, `goat2-host-gateway`, `goat2-host-channels`, `goat2-pen*`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `a8a8b7db1a`.
- `freshSession`: refused on MCP `schedule.create`/`update` (`goat2-host-mcp` `call_pipeline/validate.rs`,
  `goat2-host-ports` `core/mcp_ops.rs`), the WS create/update commands (`scheduled_tasks/edit.rs`) and the
  remote precheck (`remote_symmetry.rs`). The store and the scheduler already kept `fresh_session` and made
  the task's thread on its first run; the WS and MCP create paths dropped the flag (`..Default::default()`).
  Contract (`packages/contracts/src/orchestratorMcpScheduledTask.ts:52-54`): "Runs share one thread but each
  starts a fresh session without earlier runs' context. Unbound: the first run makes the thread."
- `reportDelivery: "inbox"`: refused by the sender precheck (`goat2-host-ports` `mcp/remote_dispatch.rs`, also
  run for local launches) and the receiver (`peer_launch.rs`). GOAT 1 has no `inbox` mode; its `next_turn`
  defers every report to an inbox (`packages/contracts/src/remoteReports.ts:18`,
  `apps/server/src/mcp/toolkits/ssh/tools.ts:258` @ `6a13cb8b998`).
- Cross-thread attachments: refused in the MCP pipeline (`authorize.rs`) and `attachment_target`
  (`goat2-host-mcp-dispatch` `core/mcp_ops.rs`).
- Bot skills: `BotScopeEvaluator::needs_tool_refusal` (`goat2-host-connectors` `scope.rs`) refused any bot whose
  `tools.skills` was not `all`, on every engine ("tool limits can't be applied"), as GOAT 1 did
  (`channelSessionProfileFence.ts:37-48`). Engines discover skills themselves; the host only sets GOAT's
  built-in paths and extra roots.
- Codex 0.179 (scratch `CODEX_HOME`, synthetic skills): `[[skills.config]] path=…, enabled=false` and the same as
  `-c skills.config=[{path=…,enabled=false}]` on `codex app-server` turn exactly that skill off in `skills/list`.
  GOAT starts one `codex app-server` per thread (`engine/factory.rs`), so a launch flag is per session.

## Decisions
- **freshSession** (hub decision 1): the task keeps one thread; each later firing goes to it as the new actor
  message `Msg::FreshSessionInput`. On an idle thread with nothing queued or held, the actor stops the
  provider session and admits the input with a `session.cleared` (`clearedBy: system`, reason `user_clear` so
  older builds still read the line) in the same append, so the run never resumes the earlier session. A busy
  thread refuses it (`thread_running`): the firing is recorded and backs off, and a running turn is never
  cut short. Bot conversations take the same Hub relay as `Input`. Refusals removed on MCP, WS and remote.
- **inbox** (hub decision 2): the launcher's durable inbox is its board. An inbox launch enrols the launched
  thread on the launcher's board (made `board_only` when it has none) with a per-thread `board_only` policy,
  durable before the launch binding (a failure refuses the launch, retryable); no wake pin. Its completed
  run ends (`completion_delivered`) and `origin.report`s are posted there as the thread's membership,
  idempotent per correlation and sequence (or run), and never wake the launcher. Failed or interrupted run
  ends, failed preparations and open questions still wake it (Defect C of #4182,
  `2026-12-07-origin-wake-noise.md`). If the board refuses a post, the launcher is woken as with `wake`.
  Remote launches: the peer accepts inbox; the origin enrols the remote thread and posts its routine reports.
- **Cross-thread attachments** (Kimi K3.1 Pro subagent, audited): a send to another thread runs the
  `thread.send` effect with the caller's staged uploads as path attachments, so the target authorization,
  runtime-mode ceiling, approval refusal, bot tool narrowing, size, secret-file, symlink and containment
  guards are `thread.send`'s; delivery is `Delivery::InputWithCeiling`; the caller's fence is dropped before
  the target actor is awaited; the caller's upload records are marked sent only after the target accepted
  the input (two upload locks are never held together). Prepare, list and discard stay caller-only.
- **Bot skills** (hub decision 3): new `BotToolAllowlist::Except({"except": [...]})` (skills only; MCP servers
  stay all or a list), `BotTools::narrowed` over all three shapes, `host_status.botSkillsDenylist`. Engine API:
  `SkillScope` on `SessionSkills` and `EngineFactory::enforces_skill_scope` (default false). Codex enforces it:
  a short-lived app-server of the same launch sets GOAT's extra roots and lists the skills it would load; the
  session starts with every disallowed path off (Codex's bundled `.system` skills included) and never on a
  warm process; before its thread opens (start and resume) `skills/list` is read again and any disallowed
  skill still on refuses the start. The host passes the owning bot's scope, filters GOAT's built-ins and
  `$skill` turn injection, keeps the refusal for every driver that does not enforce, and retires idle sessions
  of the bot's work when its skills change. Web: "Only these / All but these" in Settings > Bots > Tools.
- Subagents: Grok 4.7 high answered HTTP 402 (balance exhausted); gpt-6.1-terra high stopped twice after one red
  test, so the inbox lane was finished here; Kimi K3.1 Pro high delivered cross-thread attachments.

## Ratchets
- `unwired-stub-placeholders`: 27 -> 16 (ceiling lowered to 16): 4 `FreshSession*`, `InboxReportDelivery` and
  `CrossThreadAttachment` variants and every use removed.
- `host-core-src-lines`: 91442 against `origin/goat2` `cb515fa617` at 91460 (-18; ceiling 91495 unchanged). The
  new host-core code (fresh-session admission, inbox routing, skill scope at permit and turn) is paid for by
  moving state-free code down: the completion gate's rules to `goat2-host-ports` `mcp/completion_rules.rs`,
  `reserve_report` and `preparation_failure_summary` to `mcp/remote_dispatch_framing.rs`,
  `SkillScope::from_bot_skills` and `SessionSkills::keep_to_scope` to `goat2-engine-api`, inbox posting to the board
  runtime, and turn skill filtering through the existing disabled-skill lists.
- `rust-production-unwrap-expect` 1943 / 1943; `host-core-inner-fields` 50 / 50. `rust-file-lines-over-1000`: this
  branch adds no file over 1000 lines.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3_b14_unshipped_unlocks` | W3-B14 | all four unlocks | see PR (2026-12-18) |

## Review rounds
- Astra 6.3 (high, default tier) round 1 on `03a7644a86`: FAIL, 6 P1 + 2 P2. Fixed in `511be50d45`: freshSession
  counts as an execution change; skill limits follow the whole lineage (`resolve_owning_bot`); a bot with
  narrowed skills cannot launch work on another machine; an inbox post checks the member's current board
  partition; only a woken report settles a run (an inbox terminal report never hides a later failure); an
  inbox report with files wakes with them; a remote inbox report is checked against the wake log first.
  Left as fix forward (P2): the staged-send key namespace.
- Round 2 on `511be50d45`: FAIL, 2 P1. The owning-bot walk stopped after 8 ancestors, so the ninth launch down
  a narrowed bot's chain got every skill and passed the remote refusal. Turn skill injection checked the
  mention's spelling, so a folder whose `SKILL.md` names a denied skill loaded it under another name. Fixed in
  `52668a39ea`: the walk follows parents, local launches and side chats with a visited set, and the scope is
  checked against each skill's own resolved name. P2s left as fix forward: a remote settle should use the
  actual acknowledgement, local retry order after a fallback wake, and the staged-send key namespace.
- Round 3 on `52668a39ea`: FAIL, 1 P1 + 1 P2. A GOAT global skill is listed as `goat:<folder>` but was checked
  as `<folder>` for `$goat:<folder>` and as `goat:<folder>` for `$<folder>`, so a denied skill loaded by
  changing spelling. Fixed in `9e1f272c06`: both spellings are one skill (`SkillScope::allows_any`) in turn
  injection, and Codex checks a skill it lists from GOAT's skills folder by that GOAT name too
  (`SessionSkills.goat_skills_dir`, `allows_listed`), whatever its frontmatter name says. The P2 (the walk
  still stopped at 1024 hops and then allowed every skill) is fixed in the same commit: the visited set alone
  bounds the walk.
- Round 4 on `aa5d020276` (after merging `origin/goat2` `9eb862cf8a` as `412da286af`): FAIL, 2 P1. `BotTools::narrowed`
  still compared skill names literally, so `Only([goat:report])` -> `Except([report])` (and a sender denied a
  global its recipient may load) was not narrowing: no tools approval on a cross-thread send and no stop of
  running work. A live capability update rebuilt the mask from settings alone and announced a built-in the bot's
  skills deny (`screen-code` on the first turn, and with browser or computer use). Fixed in `60c07e0305`: skills
  narrow by identity (each listed name stands for the workspace skill of that name and the GOAT global of it; MCP
  servers keep exact names; the Web Tools card mirrors it), and the live mask and each delta section keep to the
  session's scope.
- Round 5 on `60c07e0305`: FAIL, 1 P1. A folder in another skills root that links to a GOAT global skill (one
  physical file) was checked under its own frontmatter name, on the host's `$` injection and in Codex. Fixed by
  `goat2_engine_api::goat_skill_folder`: a `SKILL.md` that is, as written or once links resolve,
  `<data>/skills/<folder>/SKILL.md` is the GOAT skill `goat:<folder>` on both paths.
- Round 6 (a fresh Astra 6.3 conversation: the provider flagged the continued one twice before it started) on
  `584dfa308f`: FAIL, 1 P1. A link inside the GOAT root itself (`skills/alias -> report`) was checked as `alias`,
  because the written path decided before the resolved one, and `$goat:<folder>` checked the typed folder. Fixed:
  the resolved file decides first (the written path is the fallback), and the `$goat:` branch uses the same helper.
- Round 7 on `bc1815e469` (same fresh conversation): PASS, 0 P0/P1. Later commits only fix Clippy on the new
  helpers, shorten the `reportDelivery` description so `thread.launch` stays under the 7,500 B describe budget,
  format, and merge `origin/goat2` `05915dcbb3` cleanly as `cb53894c85`.

## Scope note
All four unlocks are general-thread features: `freshSession` on any scheduled task, `reportDelivery: "inbox"` on
any `thread.launch` (local or remote), `thread.send_attachments` from any thread to any thread `thread.send` may
reach. Skill limits are a property of a bot's profile (`BotProfile.tools.skills`); any thread a bot started (its
workers, launches and side chats, at any depth) inherits them. Wire additions are optional: `host_status`
`botSkillsDenylist` (omitted when false) and the `{"except": [...]}` shape of `BotToolAllowlist`.

## Verification Proofs
Red on the baseline, green on the branch (`RUST_TEST_THREADS=4`):
- freshSession: `cargo test -p goat2-host --test mcp_schedule fresh_session` red 0/2 (`not_available`), green 14/14
  for the file; `cargo test -p goat2-host-ports --lib remote_symmetry` red then green.
- inbox: `goat2-host-ports` `remote_inbox_launch_passes_precheck` red; `goat2-host-mcp-dispatch` `inbox_tests`
  red 0/2 (local launch refused `not_available`; remote run end `suppressed`), green with `unwatch_tests` 16/16.
- cross-thread: `cargo test -p goat2-host --test mcp_attachments` red 4/7, green 7/7; `goat2-host-mcp`
  `attachment_calls_check_keys_and_targets_before_the_host` red then green.
- skills: `goat2-engine-codex` `skill_scope` 4/4 including the ignored live run against codex-cli 0.179
  (`-- --include-ignored`); `goat2-host --test bot_runtime` `a_bots_skill_limits_run_on_a_driver…` (base:
  refused, `narrowing_a_bots_tools…` pins that for non-enforcing drivers) and
  `a_bots_idle_worker_session_is_replaced…` red without `retire_idle_sessions` (`[Only(alpha)]`), green with it;
  `goat2-contracts` `bot_tools` 3/3.
- Web: `apps/web` `vitest run src/settings/bot/ToolsCard.test.tsx` red 4 failed on the baseline card, green 58/58
  for `src/settings/bot/`; `pnpm run typecheck` (web) and `tsc --noEmit` (`@goat2/client`) clean; Playwright
  `e2e/bot-skills-except.spec.ts` light and dark pass, screenshots in the PR.
- `cargo clippy --all-targets -- -D warnings` on the 18 touched crates: clean. `cargo fmt --all --check`: clean.
- `python3 scripts/check-layers.py --manifests`: 74 crates, 0 violations.
- Round-1 fixes: `inbox_tests::an_inbox_terminal_report_does_not_hide_a_later_failure_of_the_same_run` red with
  the old settle rule, green with the fix; `mcp_schedule` escalation loop now includes `freshSession: true`.
- Round-2 fix: `goat2-host-skills` `a_skill_scope_is_checked_against_the_resolved_skill_name_not_the_mention` red
  without the resolved-name check.
- Round-3 fixes: `goat2-host-skills` `a_skill_scope_treats_both_spellings_of_a_goat_skill_as_one_skill` red with
  the split rule, green (crate 92/92); `goat2-engine-codex`
  `a_goat_global_skill_is_limited_by_its_goat_name_not_the_name_codex_lists` red with the name-only rule
  (`Except([report])` left the GOAT skill on), green; `goat2-host-core`
  `a_thread_more_than_1024_hops_below_a_bot_still_belongs_to_it` red with the 1024-hop bound (owner `None`),
  green (23 s: it creates 1030 threads).
- Round-4 fixes: `goat2-contracts` `bot_skills_narrow_across_both_spellings_of_a_goat_skill` and `apps/web`
  `ToolsCard.test.tsx` "narrows: GOAT skill spellings" red with the literal rule, green (`src/settings/bot/` 59/59);
  `goat2-host-skills` `a_capability_update_keeps_to_the_sessions_skill_limits` red without the scope, green. The
  host-core call site (`begin_run_helpers.rs` `live_capability_update`) has no host-level test of its own.
- Round-5 fix: `goat2-host-skills` `a_link_to_a_goat_skill_is_limited_as_that_goat_skill` (a `~/.codex/skills` link to a
  GOAT skill, with a separate skill as control) and the linked case in `goat2-engine-codex`
  `a_goat_global_skill_is_limited_by_its_goat_name_not_the_name_codex_lists`, both red without link resolution;
  green (host-skills 94/94).
- Round-6 fix: the same two tests gain a link inside the GOAT root (`$alias`, `$goat:alias`, and the target's
  spellings as control; Codex lists the alias path), red with the written path first, green.
- Ratchets on the merged head: every ceiling passes; `host-core-src-lines` is below `origin/goat2` `9eb862cf8a`, which
  itself measures 91506 against its 91495 ceiling. `pnpm check:ratchets` stops at `check-perf-guards` on three
  sites this branch does not touch (`goat2-client-cache` `sibling_store.rs`, `apps/mobile` `projectChipIconStore.ts`,
  a stale `client-runtime` `shellProjection.ts` entry); catalog codegen, feature index and unwired seams pass.
- Final code head `9d69c6f49f` (merged with `origin/goat2` `05915dcbb3`): `cargo clippy --locked --all-targets -- -D
  warnings` on the 18 touched crates clean; `RUST_TEST_THREADS=4 cargo test --locked --no-fail-fast` on the same 18
  crates 7120 passed, 6 failed, 23 ignored. None of the six is in B-14 code: `bot_runtime`
  `a_silent_session_gets_the_55s_fixed_line` and `wait_lines_follow_the_language_the_person_wrote_in` fail the same
  way on plain `origin/goat2` `89c3720fac`; `get_turn_item` (2) and `bot_runtime` `child_report_*` pass when run alone
  (fixed waits under load); `part2_mcp_events_policy_sandbox` `h28_…` cannot run `python3` through the `xcrun`
  shim inside the OS sandbox on this Mac; `goat2-host-scheduler` `ticker_loop_backs_off…` is the known flake below.
  `pnpm check:ratchets` exit 0 (`host-core-src-lines` 91129, 23 below the merge base's 91152; placeholders 16/16;
  `rust-file-lines-over-1000` 133/134), `pnpm -r typecheck` exit 0, `apps/web` `src/settings/bot/` 59/59, discipline 0
  findings, `check-layers --manifests` 74 crates / 0 violations, `cargo fmt --all --check` clean.
- After #6383 (W1-A webhook schedules) landed: `origin/goat2` `96ba69dc85` merged as `7332cf2af1`. Five conflicts, each side
  removing its own refusals: `unshipped.rs` keeps only `CheckpointFork`, `CheckpointMergeBack` and `Feed`;
  `validate.rs` and `mcp_ops.rs` drop both the `freshSession` and webhook refusals; the `schedule.json` guides take
  #6383's webhook text with B-14's `freshSession` sentences; `mcp_schedule.rs` keeps #6383's webhook create and
  update checks and drops the old `freshSession` refusals. Proofs: `pnpm check:ratchets` exit 0 (placeholders 11/16,
  `host-core-src-lines` 91179/91495), clippy `-D warnings` on the 18 crates clean, `goat2-host-mcp` 325/325,
  `goat2-host-ports` 399/399, `goat2-host-mcp-catalog` 36/36, `goat2-host --test mcp_schedule` 14/14, `apps/web`
  `src/settings/bot/` 59/59, discipline 0, layers 74/0, fmt clean.
- NOT RUN: `cargo test --workspace` (release-cut gate), Windows, opt-in CI (labels attached by Fleet Hub).

## Open Gaps
- freshSession: a durable `session_reset_before_run` queue barrier (R5 spec) would let a fresh-session firing
  queue behind a busy turn instead of backing off. Follow-up.
- inbox: a dedicated `SubscribeInboxReports` projection (`inbox-reports.sqlite`, overflow ceilings, separate
  dedup keys; R5 spec) instead of the board. Follow-up.
- Skills: only Codex enforces a scope; Claude, ACP, OpenCode, Pi and Muse still refuse narrowed skills.
- A pre-existing scheduler flake on this Mac: `cadence_tests::ticker_loop_backs_off…` fails on the baseline too
  (shutdown 2.9 s > 500 ms under load).
