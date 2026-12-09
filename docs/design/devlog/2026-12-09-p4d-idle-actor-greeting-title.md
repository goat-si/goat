# P4-D follow-up · Engine-less idle actors and the greeting title

Branch `goat2_p4d-idle-reclaim-title-diet`, base `origin/goat2` `989a6c43d7`. Follows
[2026-12-09-p4d-idle-reclaim-title-guard.md](./2026-12-09-p4d-idle-reclaim-title-guard.md) (#4698).
Rows: PERF-P1-03. Class C3 (actor lifecycle in host-core). Budget: `crates/goat2-host-core/src`
production lines net <= 0, surgical fixes only.

## Audit of #4698 on `989a6c43d7`

- Engine reclaim: `reclaim_idle_engine` (`crates/goat2-host-core/src/core/actor/session.rs`) stops an
  idle engine only when it is resumable, the card holds the live session's engine reference, nothing
  only this session can finish is open, and the driver reports no background work. Background work
  returns `CheckAgainIn` forever, so Claude background commands, async subagents and a held wake turn
  (`ClaudeSession::has_pending_background_work`) keep the process past the 4-hour pin, as #49438 asks.
  Codex reports its busy state; Pi and the SDK helper resume; ACP resumes only with session/load or
  session/resume. Unchanged here.
- Gap 1 (fixed): an actor arms its eviction timer only after an idle reclaim. An actor spawned for a
  thread that never starts an engine in its life (any `Host::send` to a cold thread, a restart, a
  rename, a title command) stayed in host memory until the thread was deleted.
- Gap 2 (fixed): a thread opened with a trivial message ("hi") took "hi" as its title and never got a
  real one: the automatic title fired only on a never-used card, so the first message with a task
  ("fix the login bug") was never titled.
- Unchanged by decision: a non-resumable engine is kept (its context lives only in the process).

## Changes

- `core/actor.rs` `spawn`: arm the idle timer for `actor_idle_retention` before the mailbox loop. The
  existing `evict` path decides (quiescent, alone, empty mailbox); a later `arm_idle` supersedes it.
- `thread_actions/title.rs`: the trivial guard writes its title with `titleSource: auto`;
  `trivial_seed` (auto source, no `lastTitleRegeneration`) lets the first later person message with
  task content request the model title once (`core/actor/accept.rs` title candidate). Trivial
  follow-ups, person or agent renames, bot threads and pending requests ask nothing.
- `title_set_before_first_message` moved unchanged to `crates/goat2-host-kit/src/title_prompt.rs` and is
  re-exported at its old path, which pays for the above: host-core production lines go down.

## Proofs

Commit `d05d272077`, on cc-05 (Linux x86_64), `RUST_TEST_THREADS=4`.

- Failing first, on unchanged production code: `idle_reclaim_tests::an_actor_that_never_starts_an_engine_still_leaves_after_its_retention`
  timed out waiting for the eviction; `thread_title::a_greeting_s_title_gives_way_once_to_the_first_message_with_a_task`
  failed (greeting title not marked automatic, no request for the task message).
- `cargo test --locked -p goat2-host-kit`: 180 passed, 0 failed.
- `cargo test --locked -p goat2-host --test thread_title --test core_behaviour --test admission --test thread_actions`:
  22, 310, 24 and 53 passed, 0 failed.
- `cargo test --locked -p goat2-host-core --lib`: 1407 passed, 2 failed, 3 ignored. Both failures
  (`control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift`,
  `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist`) are the
  `HostSettings.notifications` field from #4885 (`d1055c9a85`, already on the base) missing from the settings
  schema; this branch touches no settings code.
- `cargo clippy --locked --no-deps -p goat2-host-core -p goat2-host-kit -p goat2-host --all-targets -- -D warnings`: exit 0.
- `cargo check --locked --workspace --all-targets`: exit 0. `cargo fmt --all --check`: clean.
- `pnpm check:ratchets`: pass; `host-core-src-lines` 158985 under the 159252 ceiling (this diff: +34/-52
  production lines in host-core). `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
  `python3 scripts/v1-lift.py --check`: 0 problems.
- Review: Codex `xai/grok-4.7` xhigh refused (402, usage balance exhausted); Codex `gpt-6.1-terra` xhigh
  (repository default reviewer) round 1: PASS, no P0/P1.

NOT RUN: `cargo test --workspace`; macOS and Windows runs; 50-run load proof (the new test starts no
fake child under a deadline).

## Open

- No live-app RSS measurement for idle actors.
- GOAT 1 also requests the initial title on the first message after native maintenance commands
  (v1 `apps/server/src/orchestration-v2/Orchestrator.ts:5271`); an existing parity gap, not in this slice.
- The settings schema drift from #4885 is left to its owner.
