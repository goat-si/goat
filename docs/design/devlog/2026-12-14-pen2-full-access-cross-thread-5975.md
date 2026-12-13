# Pen-2-Launched Full Access Cross-Thread `thread.read` / `thread.send` (#5975)

## Goal

Allow a `FullAccess` `ThreadKind::User` thread originally launched over Pen 2 from an owner-trusted
unrestricted origin (`personal_origin == true`) to perform cross-thread `thread.read`, `thread.send`
(local and remote), `thread.wait` (including `thread.send { waitForReply: true }`), and
`thread.turn_diff` when the human owner directly drives the current turn, while strictly preserving
every untrusted-data, capability-laundering, non-FullAccess, restricted-bot, worker, and external-channel
defense.

Work class: **C4** (cross-thread & cross-host permissions, capability ceiling, security boundary).

## Baseline & Audit Evidence

Baseline `origin/goat2` `39c89a0694695fc223d06b9a038abf55936528c0` (2026-12-14).

### Confirmed Live Reproduction (Issue #5975)

In a `FullAccess` thread originally launched remotely over Pen 2 from `mbp-hub`, after the human
owner directly typed a message in the chat mentioning a remote thread
(`<context kind="thread" ...>`):

1. `thread.read({ threadId: "thr_b7d6577e3993f2d703cc8065810ed9a4" })` failed with
   `permission_denied` / `capability_denied`:
   `"This thread cannot read other conversation history."`
2. `thread.send({ threadId: "thr_b7d6577e3993f2d703cc8065810ed9a4", host: "<hub-id>", ... })`
   failed with `permission_denied` / `cross_context_capability_denied`:
   `"A restricted context cannot verify a remote recipient's capability ceiling."`

### Code Audit (`39c89a0694695fc223d06b9a038abf55936528c0`)

1. **Why every Pen-2-launched thread has `NO_PERSONAL_CAPABILITIES`:**
   - `crates/goat2-host-core/src/bot/capabilities.rs:346-352` (`spawn_ceiling`): any thread with
     `launched_by.environment_id.is_some()` gets `capability_ceiling = Some(NO_PERSONAL_CAPABILITIES)`.
   - `crates/goat2-host-core/src/bot/capabilities.rs:416-420,475-479` (`walk_capabilities`):
     without `through_own_remote_launch`, the thread's `capability_ceiling` and
     `launched_by.environment_id` return `(NO_PERSONAL_CAPABILITIES, true)`.
   - Prior work (`docs/design/devlog/2026-12-11-owner-remote-thread-context-mentions.md`) introduced
     the `remote_dispatch.personal_origin/1` wire vouch:
     - Sender (`crates/goat2-host-core/src/mcp/remote_dispatch/remote_launch.rs:290-303`) vouches
       `personal_origin = true` under `send_fence_read()` only when `requires_remote_session_capabilities`
       is false (top-level `ThreadKind::User`, no parent/launched_by/side_chat_of/forked_from,
       `NotABot`, `effective_thread_capabilities == PERSONAL_CAPABILITIES`, no requested restriction).
     - Receiver (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_dispatch.rs:484-486`) accepts
       the vouch only from a full peer with `PeerCapability::ControlThreads`, dropping it for
       `Worker` or narrower roles, and persists `RemoteOriginBinding.personal_origin`
       (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_launch.rs:738`).
     - `crates/goat2-host-core/src/bot/capabilities.rs:164-194`
       (`remote_launch_is_the_only_context_boundary`) used this vouch to allow person-composed
       `@mention` context records (`ContextRecordGate` in `core/actor/turn_prep.rs:37-78`) without
       changing `effective_thread_capabilities()`.
2. **Every gate that still blocked the person-driven turn:**
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_read_wait.rs:12-22` (`mcp_thread_read`):
     rejects `!effective_thread_capabilities(..).history` with `capability_denied`.
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_read_wait.rs:172-185` (`mcp_thread_wait`)
     and `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/waits.rs:12` (`thread_wait_reply`, also
     called by `thread.send { waitForReply: true }` via `organize.rs:43`): reject
     `!effective_thread_capabilities(..).history`.
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs:43-51` (remote `thread.send`):
     rejects `effective_thread_capabilities(..) != PERSONAL_CAPABILITIES` with
     `cross_context_capability_denied`.
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs:170-273` (local `thread.send`):
     computes `sender_caps = effective_thread_capabilities(..)` -> `NO_PERSONAL_CAPABILITIES`,
     causing `evaluate_message_escalation` and `!sender_caps.chats` to reject.
   - `crates/goat2-host-core/src/core/actor/accept.rs:52-147` (`validate_message_policy`): recipient
     actor re-checks `sender_caps = effective_thread_capabilities(&self.host, sender_id)` under
     `send_fence_read()` for local `thread.send`; without matching the override, local `thread.send`
     from a Pen-2-launched thread would still fail at the recipient with
     `CrossContextCapabilityDenied` / `CapabilityDenied`.
   - `crates/goat2-host-core/src/mcp/remote_dispatch/remote_surface.rs:39-49` (remote
     `thread.turn_diff`) and `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/mailbox.rs:367` (local
     `thread.turn_diff`): reject `!effective_thread_capabilities(..).history`.

## Plan & Security Boundary Design (Revised After Dual A-Gate Round 1)

### Core Invariant

`effective_thread_capabilities(host, thread_id)` remains **unchanged** (`NO_PERSONAL_CAPABILITIES`
for remote-launched threads). Personal memory, personal skills, personal vaults, `secret.list`,
`skill.list`, `thread.list`, and `thread.search` remain strictly denied.

Instead, we introduce a narrow, fail-closed, per-run predicate:
`owner_interactive_remote_launch_cross_thread(host, thread_id, run_id) -> bool`.

It returns `true` **if and only if ALL 9 conditions hold**:

1. **Card exists and is a top-level `FullAccess` `User` thread, not in Plan mode:**
   - `card.kind == ThreadKind::User` (excludes `ThreadKind::Worker` from remote `task.create`, and
     `ThreadKind::Bot`).
   - `card.parent.is_none() && card.side_chat_of.is_none() && card.forked_from.is_none() && card.bot_id.is_none()`
     (strict top-level user thread; excludes any bot-owned, worker, side-chat, or forked thread).
   - `card.engine.runtime_mode == RuntimeMode::FullAccess` (excludes `ApprovalRequired`,
     `AutoAcceptEdits`, `Auto`, `Unknown`).
   - `!host.supplied_card_in_plan_mode(&card)` (excludes Plan mode).
2. **Thread itself was remotely launched (`card.launched_by.environment_id.is_some()`):**
   - Local restricted threads (bots, workers, channel threads) never qualify.
3. **Origin binding proves owner-trusted `Launch` provenance AND live peer trust still holds:**
   - `origin_bindings.get(thread_id)` exists with `binding.personal_origin == true` AND
     `binding.work_kind == RemoteWorkKind::Launch`.
   - **Live `PeerAccess` verification (A-Gate Sec P1-4):**
     `host.inner.secrets.memory().peer_access()` is `Some(access)` AND
     `access.peer_may(&binding.origin_peer_node_id, PeerCapability::ControlThreads)` is `true`.
     Fails closed when `peer_access()` is unavailable, or when the launching peer was later
     downgraded to `Worker` or revoked/unbound (closing completion-watcher and `authorize_peer_thread`
     exfiltration back to a downgraded peer). Because `PeerAccess` reflects the persisted mesh
     role table rather than transient TCP/QUIC reachability, a temporarily sleeping hub peer still
     passes while any role downgrade/revocation fails closed immediately.
   - Note: `remote_launch_is_the_only_context_boundary` (`ContextRecordGate`) keeps its existing
     behavior unchanged so existing `@mention` tests stay untouched.
4. **Live capability walk with `through_own_remote_launch = true` returns `(PERSONAL_CAPABILITIES, false)`:**
   - Skipping ONLY this thread's own remote launch edge and launch-forced ceiling, every other check
     still passes (no untrusted/restricted bot, no Discord/Telegram/unlinked Slack, no restricted
     parent/side_chat/fork, no external boundary).
5. **Current run (`run_id`) was started solely by person-authored UI input:**
   - **Exactly one** `LogEvent::RunStarted(start)` for `run_id` exists in the thread log (0 or >1
     fails closed) with non-empty `start.input_ids`.
   - Every `input_id` in `start.input_ids` resolves to a `LogEvent::InputAccepted(input)` satisfying
     fail-closed `is_person_authored_input`:
     - `input.from == InputSource::User`
     - `input.kind.is_none()`
     - `input.created_by.is_none_or(|a| a == Actor::User)`
     - `input.sender_thread_id.is_none()`
     - `input.creation_source.is_none_or(|s| s == CreationSource::Web || s == CreationSource::Mobile)`
   - Excludes unattended remote launch prompts (`InputSource::System`, `Actor::Agent`, `CreationSource::Mcp`),
     peer/agent `thread.send`, child/PR-watch/background-wait wakes, mixed batches, and channel inputs.
   - **Restart-question spoofing fix (A-Gate Sec P1-1):** In `crates/goat2-host-core/src/core/actor/resolve.rs:391-407`,
     when `message_mode && r.outcome == RequestOutcome::Answered` and `r.answered_by.is_some()`
     (an agent answered a post-restart question via `decision.answer` / remote peer), emit
     `from: InputSource::System, created_by: Some(Actor::Agent), creation_source: Some(CreationSource::Mcp)`
     instead of `InputSource::User, created_by: None`. Human UI answers (`r.answered_by.is_none()`)
     retain `InputSource::User, created_by: None`.
6. **Mid-run steer & delivery taint check (race-free, A-Gate Sec P2-1):**
   - Every `LogEvent::InputSteering(s)` with `s.run_id == run_id` AND every
     `LogEvent::InputDelivered(d)` with `d.run_id == run_id` (all `DeliveredAs` variants, not only
     `Steer`) must resolve to an `InputAccepted` satisfying `is_person_authored_input`.
   - Because `core/actor/steer.rs:75` writes `InputSteering` durably before `session.steer` is
     called, any untrusted mid-run steer taints the run before the model can observe it.
7. **Not a scheduled task origin:**
   - `!scheduled_tasks().is_scheduled_task_origin(host, thread_id, run_id).await.unwrap_or(true)`
     (fail-closed on error).
8. **Serialized with `send_fence_read()` (A-Gate Sec P1-2, P2-2):**
   - Local checks take `send_fence_read()` around the sync final re-verification (never holding it
     across `.await`).
   - Remote checks (`thread_send_remote`, `thread_read_remote`, `thread_wait_remote`, and
     `surface_with_host("thread.turn_diff")` via `caller_op_remote`) re-verify AFTER handshake
     (and AFTER `carry_agent_files` in `thread_send_remote`) via a shared helper
     `remote_cross_thread_write_fence`, holding `send_fence_read()` across the final sync check
     and releasing it as soon as the RPC frame is written via `send_peer_rpc_releasing` /
     `rpc_round_trip_with_id` (never held while awaiting peer response).
   - `mcp_thread_wait` and `thread_wait_reply` re-verify before returning the wait payload when
     authorized solely via the remote-launch override, preventing leakage if the run was tainted
     or downgraded while parked.
9. **Not an outside MCP client:**
   - Call sites already guard with `outside_client_for_caller(caller).is_none()`.

### Local `thread.send` Pre-Fence Recheck & Recipient Actor Verification (A-Gate Sec P1-3, Arch P1-2)

- **Caller side (`thread_send.rs`):**
  - If authorization relied on the remote-launch override (raw `effective_thread_capabilities != PERSONAL_CAPABILITIES`):
    1. Never allow `EscalationVerdict::NeedsHumanApproval` (e.g., `RuntimeMode::Unknown` recipient):
       fail closed with `capability_denied` before opening any escalation approval, and keep `:229`
       on raw `effective_thread_capabilities`.
    2. Immediately AFTER `self.fence(caller)` (`:354`) and BEFORE `input_with_key` (`:366`),
       `upload_into` (`:472`), and child-round log mutations (`:501`), re-verify
       `owner_interactive_remote_launch_cross_thread` (returning `cross_context_capability_denied`
       if eligibility was lost between precheck and fence).
- **Recipient actor side (`accept.rs`):**
  - Before `send_fence_read().await`, when `is_mcp_agent_send && approved.is_none()`, capture
    `verified_non_scheduled_run: Option<RunId>` by resolving the sender's **real** active run
    (`input.caller_run` or `self.host.runtime_of(sender_id).and_then(|rt| rt.active_run)`, never
    the `"admission"` fallback), fast-checking `remote_launch_personal_capabilities`, and checking
    `!is_scheduled_task_origin`.
  - Under `send_fence_read()`, `validate_message_policy` applies the `PERSONAL_CAPABILITIES`
    sender override ONLY when `approved.is_none()`, `actual_run_id == verified_run_id` (exact
    `RunId` pinned across `send_fence_read().await`), and the synchronous re-verification
    (conditions 1-6 + live `PeerAccess::ControlThreads`) passes.

### Deliberate Scope Boundaries & Documented Trade-Offs (A-Gate Arch P1-1, P1-3, P2-2)

1. **`thread.status`, `thread.replies_read`, `thread.replies_watch` (deferred):**
   `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs` is 2241 lines, exceeding the hard `< 1,000`
   line limit on touched Rust files, and `McpHost::thread_replies_watch` is synchronous. Therefore
   `mcp_ops.rs` is intentionally left untouched in this PR; `thread.status`, `thread.replies_read`,
   and `thread.replies_watch` are recorded as an explicit follow-up once `mcp_ops.rs` is split
   below 1,000 lines (`thread.read { view: "summary" }` already provides the thread status digest).
2. **`thread.list` and `thread.search` (intentionally denied):**
   Kept gated strictly on raw `effective_thread_capabilities(..).history` so a remote-launched
   thread cannot enumerate or discover unrelated conversation IDs.
3. **Human steer into an already-running non-person remote-launch turn (intentionally fail-closed):**
   Unlike `ContextRecordGate` (which delivers steered `@thread` pills into an active turn),
   cross-thread `thread.read`/`thread.send` deliberately requires a **person-started** run
   (Condition 5): a person steer into an already-running unattended remote-launch turn does NOT
   unlock cross-thread access in that run because tool calls already emitted/in-flight for that
   `run_id` share no per-call causality proof with the steer. A fresh person follow-up or interrupt
   turn starts a person-driven run and succeeds.
4. **`personal_origin == false` exclusions (matches `ContextRecordGate`):**
   Threads launched by a Main/Member bot, worker, forked user thread, side chat, multi-hop remote
   launch, Worker-role peer, older peer without `remote_dispatch.personal_origin/1`, or legacy
   binding before 2026-12-11 have `personal_origin == false` and remain fail-closed.
5. **Uniform `remote_host: bool` gating in `waits.rs` (Arch P1-3):**
   `history_denial_for_caller(host, caller, target, remote_host)` checks
   `remote_host || &caller.thread_id != target` and preserves the exact remote vs local error
   wording (`"This thread cannot read remote conversation history."` vs
   `"This thread cannot read other conversation history."`), covering `thread_read_wait.rs`,
   `waits.rs` (`thread.send { waitForReply: true }`), and `mailbox.rs` (`thread.turn_diff`).

### File Layout & Hard Constraints

- **New pure-logic module:** `crates/goat2-host-ports/src/core/cross_thread.rs` (< 250 lines)
  containing:
  - Pure escalation/bot-capability functions moved cleanly from `goat2-host-core/src/bot/capabilities.rs`
    (`EscalationRequest`, `EscalationVerdict`, `evaluate_message_escalation`,
    `effective_bot_capabilities`, re-exported via `pub use` in `capabilities.rs` with zero API
    change — Arch P2-1), guaranteeing `crates/goat2-host-core/src/` net prod lines `<= 0`.
  - Pure remote-launch cross-thread predicates (`is_person_authored_input`,
    `is_person_driven_run_in_log`, `is_full_access_remote_launch_user_card`) + unit tests.
- **Host core (`crates/goat2-host-core/src/`, net prod lines `<= 0`, every file `< 1,000` lines):**
  - `bot/capabilities.rs`: `pub use` re-exports of moved pure items; refactored
    `remote_launch_personal_capabilities`, `owner_interactive_remote_launch_cross_thread`,
    `owner_interactive_remote_launch_cross_thread_sync`, and `remote_cross_thread_write_fence`.
  - `core/actor/accept.rs` (< 1,000 lines): pin `verified_non_scheduled_run: Option<RunId>` before
    `send_fence_read().await` and re-verify under `send_fence_read()` in `validate_message_policy`.
  - `core/actor/resolve.rs` (< 1,000 lines): tag agent-answered `message_mode` restart questions
    (`r.answered_by.is_some()`) as `InputSource::System, Actor::Agent, CreationSource::Mcp`.
  - `mcp/remote_dispatch/remote_surface.rs` (< 1,000 lines): wire remote `thread.turn_diff`
    precheck + post-handshake `recheck_history` flag into `caller_op_remote`.
  - `mcp/remote_dispatch/remote_queue.rs` (< 1,000 lines): support post-handshake
    `remote_cross_thread_write_fence` + `send_peer_rpc_releasing` when `recheck_history` is set.
  - `mcp/remote_dispatch/remote_control.rs` (< 1,000 lines): post-handshake/post-attachments
    `remote_cross_thread_write_fence` + `send_peer_rpc_releasing` in `thread_send_remote` and
    `rpc_round_trip_with_id` in `thread_wait_remote`.
  - `mcp/remote_dispatch/remote_read.rs` (< 1,000 lines): post-handshake
    `remote_cross_thread_write_fence` + `send_peer_rpc_releasing` in `thread_read_remote`.
- **MCP dispatch (`crates/goat2-host-mcp-dispatch/src/`, every touched file `< 1,000` lines,
  `mcp_ops.rs` untouched):**
  - New helper `crates/goat2-host-mcp-dispatch/src/core/cross_thread_access.rs` (declared in
    `core.rs`) for `history_denial_for_caller(host, caller, target, remote_host)` and wait
    post-return recheck.
  - `core/mcp_ops/thread_read_wait.rs`: wire `mcp_thread_read` and `mcp_thread_wait` (including
    post-wait recheck).
  - `core/mcp_ops/waits.rs`: wire `thread_wait_reply` (including `args.host.is_some()` + post-wait
    recheck).
  - `core/mcp_ops/mailbox.rs`: wire `mcp_thread_turn_diff`.
  - `core/mcp_ops/thread_send.rs`: wire remote & local `thread.send` (including post-fence
    recheck before dedupe/upload/child mutations and disallowing `NeedsHumanApproval` via override).
- **New RED->GREEN tests:**
  - Pure unit tests in `crates/goat2-host-ports/src/core/cross_thread.rs`.
  - Integration/contract tests in `crates/goat2-host-mcp-dispatch/src/core/pen2_cross_thread_tests.rs`
    (declared in `core.rs`, `< 1,000` lines) covering all positive cases and every negative case:
    unattended remote launch, agent/peer `thread.send`, mixed batch, mid-run untrusted steer taint,
    person steer into running remote-launch turn (fail-closed), agent-answered `message_mode`
    restart question (P1-1), origin peer downgraded `Full -> Worker` / revoked (P1-4),
    `personal_origin: false`, `RemoteWorkKind::Task` / `ThreadKind::Worker`, `ApprovalRequired`,
    Plan mode, restricted local bot, child worker under remote-launched thread, `RuntimeMode::Unknown`
    recipient (no escalation approval), and personal memory/skills/vaults/list/search still denied.

## Dual A-Gate Reviews

- **Round 1 — Security Reviewer (`antigravity / gemini-4-neon`):** `REQUEST_CHANGES` (4 P1:
  P1-1 `resolve.rs` agent-answered `message_mode` spoofing, P1-2 remote handshake/attachment TOCTOU
  + `send_fence_read`/`send_peer_rpc_releasing`, P1-3 local `thread_send` post-fence recheck &
  `NeedsHumanApproval` on `Unknown`, P1-4 live `PeerAccess::ControlThreads` check on origin peer;
  3 P2). All addressed in Revised Plan above.
- **Round 1 — Architecture Reviewer (`antigravity / gemini-4-neon`):** `REQUEST_CHANGES` (3 P1:
  P1-1 `thread.status`/`replies_read`/`replies_watch` scope boundary, P1-2 pinning exact
  `verified_non_scheduled_run: Option<RunId>` across `send_fence_read().await` in `accept.rs`,
  P1-3 steer-into-running-turn trade-off & `waits.rs` `remote_host` guard; 3 P2 including moving
  pure escalation helpers to `goat2-host-ports` for `host-core` net prod lines `<= 0`). All
  addressed in Revised Plan above.
- **Round 2 — Security Reviewer (`antigravity / gemini-4-neon`):** `APPROVE` (0 P0 / 0 P1).
- **Round 2 — Architecture Reviewer (`antigravity / gemini-4-neon`):** `APPROVE` (0 P0 / 0 P1).

## Additional Handoff Included (`Win-Stability-1`)

- `crates/goat2-host-ports/src/mcp/remote_dispatch.rs` (`precheck_thread_send`) now also rejects
  `Some(InputMode::Unknown(_))` with `ErrorCode::InvalidRequest` / `invalid_params`
  (`"mode must be one of steer, followup, collect or interrupt"`).
- `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs` now runs
  `precheck_thread_send(&args)` on typed local `thread.send` BEFORE attachment admission, fence,
  keyed dedup replay (`input_with_key`), and idle-child registration (`ChildRegistration` /
  `ChildStarted`), covered by RED->GREEN test
  `core::thread_send_validation_tests::typed_local_thread_send_validates_mode_and_key_before_dedup_or_child_registration`.

## Implementation Notes

- During Phase B testing, the negative Plan-mode test caught that `host.supplied_card_in_plan_mode(&card)`
  returns `false` when `HostOptions.plan_mode_enabled` is `false` even if `card.engine.interaction_mode`
  is `Some(ProviderInteractionMode::Plan)`. `is_full_access_remote_launch_user_card` now rejects
  `in_plan_mode || goat2_host_ports::core::is_plan_mode_card(card)` unconditionally.

## Verification Proofs

### RED Baseline (on unpatched `39c89a0694695fc223d06b9a038abf55936528c0`)
- `pen2_full_access_person_turn_allows_local_and_remote_read_send_wait_diff_while_keeping_personal_caps_off`:
  FAILED with `PermissionDenied / capability_denied: "This thread cannot read other conversation history."`
- `agent_answered_restart_message_mode_question_does_not_spoof_person_input`:
  FAILED (`left: User, right: System`)
- `typed_local_thread_send_validates_mode_and_key_before_dedup_or_child_registration`:
  FAILED (`invalid mode must not register idle child on parent`)

### GREEN & Regression Suites (Final Head)
- `cargo test --locked -p goat2-host-ports --lib cross_thread` -> `2 passed; 0 failed`
- `cargo test --locked -p goat2-host-ports --lib remote_dispatch` -> `2 passed; 0 failed`
- `cargo test --locked -p goat2-host-core --lib bot::capabilities` -> `3 passed; 0 failed`
- `cargo test --locked -p goat2-host-core --lib owner_context_mentions_tests` -> `4 passed; 0 failed`
- `cargo test --locked -p goat2-host-core --lib remote_dispatch` -> `37 passed; 0 failed`
- `cargo test --locked -p goat2-host-mcp-dispatch --lib pen2_cross_thread` -> `7 passed; 0 failed`
  (2 in `pen2_cross_thread_tests` + 5 in `pen2_cross_thread_wait_tests`)
- `cargo test --locked -p goat2-host-mcp-dispatch --lib thread_send_validation` -> `1 passed; 0 failed`
- `cargo test --locked -p goat2-host-mcp-dispatch --lib mcp3b_contract_tests` -> `65 passed; 0 failed`
- `cargo test --locked -p goat2-host-mcp-dispatch --lib symmetry_tests` -> `6 passed; 0 failed`
- `cargo test --locked -p goat2-host-mcp-dispatch --lib surface_tests` -> `6 passed; 0 failed`
- **Total fresh tests:** `133 passed; 0 failed`
- `cargo clippy --locked -p goat2-host-ports -p goat2-host-core -p goat2-host-mcp-dispatch --all-targets -- -D warnings` -> exit 0
- `rustfmt --edition 2024 --check` on all 20 touched Rust files -> exit 0
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`, exit 0
- `crates/goat2-host-core/src/` net prod lines vs base `39c89a0694695fc223d06b9a038abf55936528c0`: `-4` (`+326 / -330`, strictly `<= 0`)
- All 20 touched Rust files strictly `< 1,000` lines (max prod file `resolve.rs` at 945 lines, max test file `pen2_cross_thread_tests.rs` at 867 lines)
- Zero CUA files touched; `mcp_ops.rs` and `routing.rs` untouched.
- `NOT RUN:` Full workspace `cargo test --workspace`, `pnpm check:ratchets` (no `node_modules` in Rust-only Windows worktree), macOS/Linux host runs, `goat2-host` integration test binaries.

## Dual C-Gate Reviews

- **Round 1 — Security Reviewer (`antigravity / gemini-4-neon`):** `REQUEST_CHANGES` (1 P1:
  live in-turn engine `RequestKind::Question` answered by an agent (`r.answered_by.is_some()` in
  `resolve.rs`) bypassed log-based tainting because `session.answer_request` writes no
  `InputAccepted`/`InputSteering`/`InputDelivered`). Fixed by recording `agent_answered_run: Option<RunId>`
  on `Runtime` (`core/mod.rs`) before `session.answer_request` (`resolve.rs`), checking it in
  `owner_interactive_remote_launch_cross_thread_sync` (`capabilities.rs`), and adding
  `live_agent_answered_engine_question_taints_active_run_and_revokes_cross_thread_access`
  (including human-answered control).
- **Round 1 — Correctness Reviewer (`antigravity / gemini-4-neon`):** `REQUEST_CHANGES` (0 P0/P1 in
  prod code; 1 P1 test gap: positive local/remote `thread.wait` & `waitForReply`, negative
  `gate_wait_result_if_override` post-wait recheck, negative `RuntimeMode::Unknown(_)` recipient;
  2 P2s: tighten `assert_both_denied` exact denial reason set, use `precheck_thread_send(&args)`
  in `NeedsHumanApproval`; 1 P3: oversized text test in `thread_send_validation_tests.rs`). All
  addressed in `pen2_cross_thread_wait_tests.rs`, `pen2_cross_thread_tests.rs`, `thread_send.rs`,
  and `thread_send_validation_tests.rs`.
- **Round 2 — Security Reviewer (`antigravity / gemini-4-neon`, on `62d217021d7469ec22223fd9686346bef9a106a4`):** `APPROVE` (0 P0 / 0 P1).
- **Round 2 — Correctness Reviewer (`antigravity / gemini-4-neon`, on `62d217021d7469ec22223fd9686346bef9a106a4`):** `APPROVE` (0 P0 / 0 P1 / 0 P2 / 0 P3).
