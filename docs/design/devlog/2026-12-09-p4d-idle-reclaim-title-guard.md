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
  counts as background work.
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

PROOFS_PLACEHOLDER

## Open

- The engine RAM saved was not measured on a live app in this slice (the figure above is the owner's).
- The Codex driver keeps its own 600 s idle timeout inside the driver; unchanged.

