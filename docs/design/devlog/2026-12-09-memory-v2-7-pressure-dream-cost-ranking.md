# Memory v2.7: Pressure Dream and cost-ranked Tier 1 model selection

## Goal

Two Memory v2.7 improvements on top of #4740 (`1449f5b7be`), class C3 (dream pipeline, shared
dream types, one host wiring point):

1. **Pressure Dream (zero-LLM Tier 0).** When shared L1 (`USER.md` / `MEMORY.md`) reaches 80% of
   its prompt slot budget on turn settlement or on an L1 write, admit a lightweight dream that skips
   the 24h / min-sessions / backlog gates, is spaced at least 1 hour apart (persisted in
   `.dream/cursor.json` and checked against an in-process monotonic clock), is single-flight, and
   runs Tier 0 dedup + budget demotion only (0 provider calls, works offline with 0 providers).
2. **Cost and context-window Tier 1 ranking.** In the `Auto` ladder, drop non-chat model IDs, drop
   models whose known context window is below 131,072 tokens, and rank the rest by lowest known
   input cost, falling back to a lightweight keyword preference when pricing is unknown. Every
   existing Tier 1 fail-closed invariant stays.

## Baseline

`origin/goat2` at `24ce2b1db0fabc27ed6b2e01fd559231a41f2b3b` (2026-12-09).

Observed before edits:

- `crates/goat2-host-memory/src/memory/dream/stores.rs` `DreamCursor::should_auto_dream` admits a run
  only on backlog drain or the 24h + min-sessions cadence; nothing reacts to L1 size.
- `crates/goat2-host-memory/src/memory/service/background.rs` `on_session_run_completed` is the
  turn-settlement hook (counts sessions, enqueues extraction); it never looks at L1.
- `crates/goat2-host-memory/src/memory/dream/model_tier.rs` `is_lightweight_model_id` matches
  substrings, so `gemini-2.5-pro` counts as lightweight ("mini" inside "gemini"); `pick_lightest_model`
  never filters embedding / speech / image / moderation / rerank IDs and has no cost or context input.
- `goat2_contracts::ServerProviderModel` carries no pricing or context window, so
  `dream_candidates_from_provider_entries` can only pass `cost_rank: None`.

## Plan

### Unit 1: pure pressure logic (`crates/goat2-memory/src/l1_pressure.rs`, new)

- `L1_PRESSURE_THRESHOLD_PERMILLE = 800`, `PRESSURE_DREAM_SPACING = 3600 s`,
  pressure-mode demotion target `L1_PRESSURE_TARGET_PERMILLE = 700`.
- `measure_shared_l1_pressure(root) -> Vec<L1Pressure>` reuses the prompt builder's own filtering: a new
  `context::shared_l1_slot_occupancy(root)` runs the same frontmatter / unverified-file / unverified-line
  filter as `load_v2_slot` (one shared helper) and returns the filtered character count before
  truncation (no suffix) against `chars_budget` (audit round 2 P2); the raw file byte size against
  `MEMORY_L1_FILE_MAX_BYTES` is a second, separate trigger. `permille = max(slot, bytes)`. Excluded slots
  (missing / unverified / empty) contribute only their byte pressure.
- `pressure_spacing_ok(now, persisted_last, monotonic_since_last, spacing) -> bool`: true only when
  (a) the persisted stamp is absent, or `now >= stamp + spacing` (a stamp in the future fails closed:
  a clock rolled back after admission plus a restart cannot re-admit; the normal 24h dream still runs),
  and (b) the in-process monotonic time since the last admission is absent or `>= spacing`.

### Unit 2: Pressure Dream run mode (`crates/goat2-host-memory`)

- **Serialized cursor updates (audit P1-1).** `DreamCursorStore::update(|c| ..)` takes a process-wide
  cursor lock around load-modify-save. `record_completed_session`, the pressure stamp and both dream
  commit saves go through it. The normal commit merges into the latest cursor under the lock: the final
  session count is the run's own result (reset to 0 on progress or a drained backlog, preserved on a
  stalled run) plus the sessions counted while it was in flight (`fresh.sessions - sessions_at_load`),
  and the newer `last_pressure_dream_at` is kept (audit round 2 P1).
- `DreamCursor.last_pressure_dream_at: Option<String>` (`serde(default)`, skipped when `None`).
- `TransactionalDreamOptions.pressure_only: bool` (default `false`). In `dream/transaction.rs`, after
  the leader check and the single-flight `running` flag:
  - re-check spacing inside `cursor.update`, and in the same locked update persist
    `last_pressure_dream_at = now` **before** any work (crash or restart cannot re-admit within 1 h);
    on fail return note `pressure_spacing_not_met`;
  - skip the `should_auto_dream` gate and episodic collection (no entries); skip
    `run_optional_semantic_tier` entirely (neither pool nor consolidator is called); report
    `Tier0Deterministic` with `fallback_reason = "pressure_dream_tier0_only"`;
  - **pressure-mode demotion (audit P2-2):** `plan_l1_consolidation` takes an optional budget override;
    pressure runs demote dream-owned unpinned bullets once the file is above 80% of its slot, down to
    70% (`USER.md` 1,600 -> 1,400, `MEMORY.md` 2,000 -> 1,750). Same rules as today: hand-written,
    pinned and `## History` lines never move, every demotion needs the SHA-256 archive proof, claim gate
    and `require_l1_approval` unchanged;
  - at commit, a locked update only raises `dream_epoch`: `last_dream_at`, the session count, backlog,
    stall and traversal state stay; episodic retention pruning is skipped; note `pressure_dream`.
- `MemoryService::run_transactional_dream_at(opts, now)` (`run_transactional_dream_now` delegates).
- `MemoryService::run_pressure_dream_if_due(now) -> PressureDreamOutcome` (`Skipped(reason)` /
  `Ran(result)`): memory and dreaming enabled, measure, threshold, spacing, then run with
  `pressure_only`, `require_l1_approval` from settings. The monotonic admission instant is recorded only
  when a run was admitted.
- **No lost triggers (audit P1-2, round 2 P1).** Handoff: a trigger stores `pending = true`, then
  spawns a worker only if `worker.compare_exchange(false, true)` succeeds. The worker drains
  `while pending.swap(false)`, then stores `worker = false` and re-checks: if `pending` is set and it wins
  `compare_exchange(false, true)` again it keeps going, so either the trigger or the worker always sees
  the other. While a dream holds the slot the worker waits for idle without a time cap (2 s polls; it
  exits only when the service is dropped). `maybe_trigger_pressure_dream()` sets `pressure_pending = true`;
  if no worker is running (`pressure_worker` flag) it spawns one through a `Weak` self reference
  (`Arc::new_cyclic`). The worker loops while `pressure_pending.swap(false)`; when the outcome is
  `already_running` (manual, scheduled or another dream holds the slot) it re-arms pending and waits
  for idle as above, then re-checks.
  Writes that land while a check runs set pending again, so they are re-evaluated after it.
- No-op unless the transactional dream scheduler is started (production boot starts it; tests that do
  not start it see no background writes).
- Triggers: `on_session_run_completed` (non-incognito) and `write_file_v2` / `remember` on `USER.md` /
  `MEMORY.md`. Dream commits use `write_family_v2` (no trigger), so a dream cannot re-trigger itself;
  approving a pending proposal may re-trigger a check, which spacing bounds.
- **Approval interplay (audit P2-3):** a pressure run seeds from an existing pending `MEMORY.md`
  proposal exactly as a normal run does and replaces it only through the existing run-ID guard
  (`transaction.rs` pending lock); tests cover a pressure run with a pending proposal and both an approval and a
  dismissal between stage and commit (neither may overwrite a newer proposal or skip archive checks).

### Unit 3: Tier 1 ranking (`dream/model_tier.rs`)

- `DreamModelDescriptor` gains `context_window_tokens: Option<u64>` and
  `input_cost_micros_per_mtok: Option<u64>` (`serde(default)`), plus `Default`.
- `is_chat_model_id(id)` (audit P1-4): lowercased substring families, boundary-free so compounds match
  (`whisperlarge`, `text-to-speech`, `audioonly`): `embed`, `rerank`, `whisper`, `transcri`, `moderation`,
  `tts`, `speech`, `audio`, `image`, `dall-e`, `dalle`, `imagen`, `realtime`, `video`; `stt` only as a
  whole token. Positive and negative cases are tested, including chat models that must stay
  (`gpt-4o`, `gemini-2.5-flash`, `claude-haiku-4-5`, `llama-3.2-90b-vision-instruct`, `pixtral-large`,
  `mistral-small-latest`, `grok-4-fast`).
- `DREAM_TIER1_MIN_CONTEXT_TOKENS = 131_072`: a known smaller window is ineligible; unknown passes.
- `is_lightweight_model_id` becomes token-based (`mini`, `nano`, `flash`, `lite`, `haiku`, `fast`,
  `small`, `tiny`, `light`, `turbo`, `highspeed`) so `gemini` no longer matches `mini`.
- Rank key over eligible models: `(cost unknown, cost, not lightweight, cost_rank, id)`.
- `Auto`: the active provider stays preferred; its best eligible model wins, and the active model is
  reused only when it is itself eligible. Otherwise all authorized providers' eligible models are
  ranked together (ties broken by provider order). New reasons `active_provider_lowest_cost` /
  `authorized_pool_lowest_cost` when known cost decided; existing reasons otherwise. No eligible
  model -> Tier 0 `no_eligible_model_in_authorized_pool`. `Pinned` (explicit user choice) unchanged.
- Untouched: consent store and `authorized_providers`, `driver_supports_tool_disabled_text_generation`
  allowlist, empty temp `cwd`, schema / claim-diff / archive validation, silent Tier 0 fallback.

### Unit 4: host wiring (`crates/goat2-host-core/src/core/host_services.rs`, net <= 0 lines)

- `dream_candidates_from_provider_entries_with_metadata(entries, meta: impl Fn(&str) -> DreamModelMetadata)`
  in goat2-host-memory (the old function delegates with unknown metadata).
- `HostDreamProviderPool` passes a closure: input cost from the host's pinned offline pricing table
  (`providers::usage_ledger::pricing::lookup_pricing`, USD per million -> micro-USD), context window
  from `goat2_engine_acp::context_limits::model_limits`. Offset the added lines inside the same memory
  block so `host-core-src-lines` does not grow. The context table knows only a few families, so most
  models keep an unknown window (eligible); pricing lookup normalizes dated IDs and aliases. A
  host-memory test maps a real provider entry through the metadata function, and the existing
  host-core memory test asserts the live pool carries the metadata for a known ID.

## Verification plan (red first)

Red tests written before production code, observed failing on the baseline:

- `red_first_pressure_dream_admits_over_80_percent_without_idle_gates` (USER.md at ~85% with an
  ordered duplicate, cursor just dreamed, 0 sessions -> dedup committed, 0 pool / consolidator calls).
- `red_first_pressure_dream_spacing_persists_across_restart` (second run within 1 h refused after
  reopening the service; allowed at +1 h).
- `red_first_pressure_dream_leaves_backlog_cursor_untouched`.
- `red_first_tier1_skips_non_chat_and_small_context_models`, `red_first_tier1_ranks_by_input_cost`,
  `red_first_gemini_pro_is_not_lightweight`.
- `red_first_settlement_during_pressure_keeps_cursor_fields` (session increments and the pressure stamp
  survive interleaved saves), `red_first_pressure_trigger_retries_after_busy_dream`,
  `red_first_pressure_mode_demotes_dream_bullets_between_80_and_100_percent`, pending-approval tests.
- Pure unit tests for `l1_pressure` (filtered vs raw accounting, byte trigger, spacing incl. future
  stamp after restart).

Gates: `cargo fmt --check`; `cargo clippy --all-targets --locked -p goat2-memory -p goat2-host-memory
-p goat2-host-core -- -D warnings`; `cargo test --locked -p goat2-memory -p goat2-host-memory`;
`cargo test --locked -p goat2-host-core memory`; `pnpm check:ratchets`;
`node scripts/check-discipline.ts origin/goat2 HEAD`; independent C-gate review.

## Decisions

1. **Pressure is measured the way the prompt sees it.** `goat2_memory::context::shared_l1_slot_occupancy`
   shares `load_v2_slot`'s filter (frontmatter, unverified files and lines, metadata comments) and
   counts characters before truncation; raw bytes against the 8 KiB L1 cap are a second trigger
   (`crates/goat2-memory/src/l1_pressure.rs`).
2. **Spacing is persisted, monotonic and fails closed.** `DreamCursor.last_pressure_dream_at` is
   written in the same locked cursor update that checks it, before any work
   (`dream/pressure.rs` `admit_pressure_dream`); the engine also keeps an in-process `Instant`, and a
   stamp in the future refuses. An unparseable stamp (never written by this code) counts as absent.
3. **All cursor read-modify-writes are serialized** through `DreamCursorStore::update` (process-wide
   lock). The normal dream commit merges into the latest cursor (`commit_cursor_snapshot`): the run's
   own session count plus sessions settled during the run, and the newer pressure stamp.
4. **A Pressure Dream is Tier 0 L1 maintenance only.** No episodic collection, no
   `run_optional_semantic_tier` (pool and consolidator untouched), only `dream_epoch` rises at
   commit, no retention pruning. Pressure-mode demotion (80% -> 70% of the slot) applies only to a
   file whose own slot is pressured (C-gate P2), and only to dream-owned unpinned non-History bullets
   with the existing archive proof, claim gate and `require_l1_approval`.
5. **Triggers coalesce.** `maybe_trigger_pressure_dream` (turn settlement, `write_file_v2` / `remember`
   on `USER.md` / `MEMORY.md`) is active only once the transactional dream scheduler runs; a CAS
   handoff with re-check after release keeps every request, and a request that meets a busy dream
   waits for idle (2 s polls) and runs then. Dream commits use `write_family_v2`, so dreams never
   trigger themselves.
6. **Tier 1 `Auto` ranking** (`dream/model_rank.rs`): non-chat families filtered by substring
   (`stt` as a token), known context window >= 131,072, then known input cost, lightweight keyword
   (whole tokens), `cost_rank`, id. Active provider first; its active model is reused only when
   eligible. `Pinned`, consent, the driver allowlist, empty cwd and proposal validation are unchanged.
7. **Host metadata** comes from `goat2_host_engines::providers::model_price_and_context` (pinned offline
   pricing table, documented context limits) through `dream_candidates_with_metadata`;
   `HostDreamProviderPool` was restructured so host-core production lines fell by one.

### Audit trail

- Plan Audit round 1 (codex `gpt-6.1-terra` xhigh): FAIL, 4 P1 (cursor races, lost triggers,
  future-clock exception, compound non-chat names) + 3 P2; all folded into the plan.
- Plan Audit round 2: FAIL, 2 P1 (pending/worker handoff window, session merge after a stalled run)
  + 2 P2; folded into the plan and covered by tests.
- C-gate review (codex `gpt-6.1-terra` xhigh, read-only): PASS, 0 P0/P1. P2 fixed: pressure demotion
  only for pressured files (`pressure_demotion_spares_an_l1_file_whose_own_slot_is_not_pressured`,
  red without the fix, green with it). P2 fix-forward: `recover_incomplete_dreams` still runs at
  Stage 1 before the spacing check; it is idempotent and also runs at every boot.

## Verification proofs

Observed on code head `ccef97b3a6f3ec2f50dece9718953ff72af218cf` (branch merged with `origin/goat2` `26f5ca3f7b`; later commits are
docs only), 2026-12-09:

- Red first on the baseline: `cargo test --locked -p goat2-host-memory --lib tier_rank_tests` -> 4 failed,
  2 passed (`text-embedding-3-small` and `audioonly-mini` chosen, `gemini-2.5-pro` lightweight, active
  embedding model reused). Pressure Dream and cursor tests used the new API (compile-red). C-gate P2
  test `pressure_demotion_spares_an_l1_file_whose_own_slot_is_not_pressured`: FAILED without the
  `l1_plan.rs` fix, ok with it.
- `scripts/disk-preflight.sh` -> ok (101 GB free, kache 2.4.0 healthy)
- `cargo fmt --check` -> ok
- `cargo clippy --all-targets --locked -p goat2-memory -p goat2-host-memory -p goat2-host-engines -p goat2-host-core -- -D warnings` -> ok
- `cargo test --locked -p goat2-memory -p goat2-host-memory` -> goat2-host-memory 252 passed; goat2-memory
  71 lib + 44 integration passed; 0 failed
- `cargo test --locked -p goat2-host-engines --lib price_context` -> 1 passed
- `cargo test --locked -p goat2-host-core memory` -> 41 passed, 0 failed
- `cargo test --locked -p goat2-host --test memory_tools --test memory_injection --test memory_budget --test remote_memory --test memory_sync_pen2` -> 13 passed, 0 failed
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000` 230 / 230, `host-core-src-lines` 170020 / 170313;
  this change: `host_services.rs` +8 / -9)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings

`NOT RUN:`
- Full `cargo test --workspace` and the cross-platform full CI (batched by the landing desk).
- Live Tier 1 call against a real provider (Pressure Dream never calls one; Tier 1 wiring is covered by
  the host-core fake-factory tests).
- 50-run load proof: the new tests start no child process, so the fake-child rule does not apply.
- UI / mobile (no `apps/` change).

## Open gaps

1. The documented context-limit table knows few model families, so most models keep an unknown
   window (eligible). Richer probe metadata would need a provider contract change (C4).
2. Bot-scoped `bots/<id>/MEMORY.md` pressure is not covered (shared slots only), same as #4740's gap.

