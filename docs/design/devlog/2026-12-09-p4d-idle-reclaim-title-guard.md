# P4-D · Idle engine reclaim, idle actor eviction, short first-message title guard

Part 4 Wave 1 lane P4-D, branch `goat2_part4_p4d_idle_reclaim_title_guard`, base `origin/goat2` `fb44541de7`.
Rows: PERF-P1-03 (remaining: idle thread actors). Class C3 (engine and actor lifecycle in host-core).

## Goal

An idle thread stops paying for a resident engine process (the owner's estimate: 700-850 MB for five
idle engines) without ever killing work: a resumable engine stops after a short idle time and its
next turn resumes the same conversation; a non-resumable engine, or one still running background
work, is never stopped for idleness. A thread actor with nothing in flight leaves host memory and a
fresh one is spawned from the card on the next message. A trivial first message ("hi", "ok",
"test") starts no background model call for its title.

## Baseline (inferred from reading code at `fb44541de7`)

- One idle timer per actor, `HostOptions::idle_stop` = `ENGINE_IDLE_STOP_SECS` (600 s), and an
  `IdleCheck` that stopped any session with no runless request and no live engine subagent
  (`crates/goat2-host-core/src/core/actor/handle_permits.rs`, IdleCheck arm). It stopped a
  non-resumable engine too (its context was lost) and ignored engine-internal background work
  (Claude background commands and async subagents; `ClaudeSession::should_defer_idle_cleanup`
  existed but the host never called it).
- Actors lived until the thread was deleted (`Host::actor` in `core/host_threads.rs`, loop in
  `core/actor.rs` `spawn`).
- Every first person message recorded a title request and ran a background `generate_text` call
  (`thread_actions/title.rs` `initial_title_request`).

## Decisions

- The policy is pure and lives in `crates/goat2-host-kit/src/idle_reclaim.rs`: non-resumable -> Keep;
  background work -> look again after the short time; otherwise reclaim after 120 s for the K = 1
  warm slot (the most recently watched thread with a live receiver, `Host::holds_warm_slot`) or after
  30 s for every other thread (`ENGINE_IDLE_RECLAIM_*_SECS` in the `goat2-contracts` limits).
- `EngineSession::is_resumable` and `has_pending_background_work` default to false, so an unknown
  driver is never reclaimed. Codex, Claude, Pi and the SDK helper resume from their engine reference
  (the path a host restart already uses); ACP does only when the agent advertised `loadSession` or
  `session/resume`. Claude reports its process-bound background work. A queued engine continuation
  counts as background work, and so does any work only this session can finish (an open sign-in,
  a runless request; review round 1). The Codex driver reports its own busy state (a native turn
  GOAT does not own, a working native subagent). The card's engine reference must match the live
  session's before a reclaim.
- Actor eviction: after an idle reclaim the actor arms a retention timer (`ACTOR_IDLE_RETENTION_SECS`,
  10 min). On that check it leaves only when every in-memory field is idle (`Actor::quiescent`) and,
  under the actors lock, the map entry and its own sender are the only strong senders and the mailbox
  is empty. Idle and provider-wait timers hold weak senders; a message a weak sender slips in before
  the mailbox closes is forwarded to the fresh actor. A re-spawned actor continues the process
  generation from the runtime row. Cards, the live ring map and watchers are untouched.
- Title guard: `trivial_first_message` (at most 20 characters, every word a greeting,
  acknowledgement or test ping in English or Korean, or symbols only). The first message then becomes
  the title in the message's own append; no request, no model call.
- `host-core-src-lines` had 21 lines of headroom: `thread_actions/title_prompt.rs` (pure, no host-core
  dependencies) moved to `goat2-host-kit` and is re-exported at its old path.

## Proofs (observed on this branch)

Commits `86e3a09e27` (slice) and `dcb5174a9c` (review round 1 fixes), on lidge (Linux x86_64).

- `cargo test --locked -p goat2-host-core --lib idle_reclaim_tests`: 7 passed (unfocused reclaim and resume
  of the same engine reference; warm slot outlives the short time; non-resumable kept; background work
  kept; open sign-in kept; quiescent actor evicted and a fresh one resumes with a higher process
  generation; an actor with a live engine stays).
- Failing first: with the old unconditional `stop_session("idle")` restored, 5 of those tests failed
  (the unfocused-reclaim test passes on both); with `holds_work` removed, the sign-in test failed; with
  the title guard disabled, `thread_title::a_trivial_first_message_takes_its_own_text_as_title_without_a_model_call`
  failed.
- `cargo test --locked -p goat2-host-core --lib`: 1449 passed, 0 failed, 3 ignored (on `86e3a09e27`).
- `cargo test --locked -p goat2-host --test core_behaviour --test admission --test thread_title --test bot_runtime`:
  all ok on `dcb5174a9c`; `--test thread_actions` 53 passed on `86e3a09e27`.
- `cargo test --locked -p goat2-host-kit -p goat2-engine-api -p goat2-contracts`: 0 failed.
- `cargo test --locked --no-fail-fast -p goat2-engine-codex`: 409 passed, 0 failed on `dcb5174a9c`. One earlier
  run had `direct_goal_control_pause_and_clear_call_goal_rpcs_without_synthetic_assistant_turns` fail in its
  shutdown helper; it passed 5 of 5 alone and in 3 full runs after.
- `cargo test --locked -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-sdk -p goat2-host-engines`: 0 failed
  (on `86e3a09e27` plus the fake-engine counter).
- `cargo clippy -p goat2-host-core -p goat2-host -p goat2-host-kit -p goat2-host-engines -p goat2-engine-api -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-sdk -p goat2-engine-codex --all-targets --locked -- -D warnings`: exit 0.
- `cargo fmt --all --check`: clean. `pnpm check:ratchets`: no ratchet raised (`host-core-src-lines` 170292 -> 170132).
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Review: Codex `xai/grok-4.7` round 1 found no P0 and one P1 (an idle reclaim could decline an open sign-in),
  fixed in `dcb5174a9c` together with three P2s (Codex driver busy state, stored engine reference check,
  weak-sender doc).

NOT RUN: `cargo test --workspace`; macOS and Windows runs; a live-app RSS measurement.

## Open

- The engine RAM saved was not measured on a live app in this slice (the figure above is the owner's).
- The Codex driver keeps its own 600 s idle timeout inside the driver; unchanged.

