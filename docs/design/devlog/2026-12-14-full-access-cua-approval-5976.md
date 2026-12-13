# Full Access CUA `app_needs_approval` and `foreground_not_approved` on Pen-2-Launched Threads (#5976)

## Goal
In a `RuntimeMode::FullAccess` top-level `ThreadKind::User` thread that was originally launched remotely over Pen 2 (`launched_by.environment_id.is_some()`), direct human-driven turns (including turns with `[Capability: Computer]` attached, turns with PR-watch or host wakes batched/steered in, and turns where a person steers directly into an active run) must honor Full Access CUA auto-admission and foreground authority without redundant `app_needs_approval` or `foreground_not_approved` refusals — while strictly preserving every fail-closed security boundary:

- Unattended remote launch turns (Turn 1 with no accepted person input), remote `thread.send` turns, unattended PR-watch / background-wait / remote-report wakes, scheduled tasks, Slack/Discord/Telegram external-channel threads (including remote launches whose `launched_by.thread_id` is an external channel thread ID), remote `task.create` workers (`ThreadKind::Worker` / `LaunchLineageVia::DelegateTask`), non-FullAccess threads (`ApprovalRequired` / `AutoAcceptEdits`), Plan mode, untrusted/orphaned bots, excluded apps (password managers, GOAT itself, system dialogs), explicit same-run `AppAnswer::Deny` / `foreground_denied`, revocations, and emergency stop MUST remain fail-closed.
- Retroactive steer laundering MUST remain impossible: a child launched before a person steered into a remote-launch Turn 1 still fails closed at its dispatch point, and an in-flight / unknown / declined person steer never authorizes a run.
- Untrusted agent steers (remote `thread.send`, outside MCP client, non-ancestor local agent, or any remote-launch-shaped input arriving as a steer instead of `started_set`) into an active person run MUST immediately revoke Full Access CUA (`Unauthorized`).

## Work Class & Guardrails
- **Class:** C4 (Computer Use authorization / Full Access provenance / security boundary).
- **Base:** `origin/goat2` at `39c89a0694695fc223d06b9a038abf55936528c0`.
- **Constraints:**
  - `crates/goat2-host-core/src/` net production lines `<= 0` (planned: `0` lines touched in `crates/goat2-host-core/src/`).
  - Every touched Rust file `< 1,000` lines (split `log_reads.rs` inline tests into `log_reads_person_run_tests.rs` so `log_reads.rs` drops from 953 to ~740 lines; `input.rs` shrinks from 999 to `<= 998` lines).
  - Zero edits to sibling-lane files (`remote_surface.rs`, `thread_send.rs`, `capabilities.rs`, `approvals.rs`, `desktop/host.rs`, `pid_ownership.rs`).

## Baseline Audit (`39c89a0694695fc223d06b9a038abf55936528c0`)

### Root Cause
1. **Thread ancestry rejected all remote-launched threads unconditionally (`crates/goat2-host-cua/src/cua/desk_log/provenance.rs:288-299`):**
   - `full_access_cua_ancestry_inner` matches `(None, Some(lineage))` and returns `None` whenever `lineage.environment_id.is_some()`.
   - When `#4917` (`73fb03a564`) replaced `HostDesk::full_access` (`card.engine.runtime_mode == FullAccess && person_facing_thread(&card)`) with `is_full_access_cua_thread` (`full_access_cua_ancestry(...).is_some()`), every Pen-2-launched `ThreadKind::User` thread became permanently disqualified from both `desk.full_access` and `desk.full_access_run` (`is_full_access_cua_run_inner:442`), even on later direct human turns.
2. **Engine and MCP call sites gated `full_access_run` behind `desk.full_access` (`is_full_access_cua_thread`):**
   - `crates/goat2-host-cua/src/cua/engine/approve_list.rs:55-63,171-174` (`screen.app` / `LaunchApp` / input approval -> fell through to `app_needs_approval` at line 220).
   - `crates/goat2-host-cua/src/cua/engine/input.rs:286-288` (`bringToFront` / foreground input -> `full_access_foreground == false` -> refused with `foreground_not_approved` at line 295 even after explicit app approval).
   - `crates/goat2-host-cua/src/cua/engine/secret_fill.rs:459-461` (foreground secret fill -> `foreground_not_approved`).
   - `crates/goat2-host-cua/src/cua/engine/live_providers.rs:13,256,499` (live preview frames and live view control).
   - `crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch/computer_use.rs:86-87,337-358,517-518` (`computer_use.request` and `computer_use.update`, plus `handle_computer_use_foreground_request` only allowing FullAccess grant on `CuaRequestState::None` instead of also on `Open(_)`/`ClosedAt(_)` after a mid-run person steer).
   - `ApprovalDesk::full_access_run` default impl in `crates/goat2-host-cua/src/cua/engine/mod.rs:244` delegated to `self.person_started(thread, run)` without checking `self.full_access(thread)`, which is why engine sites previously ANDed `self.desk.full_access` before `self.desk.full_access_run`.
3. **Mid-run person steer into a Pen-2-launched Turn 1 (`crates/goat2-host-cua/src/cua/desk_log/log_reads.rs:321-445`):**
   - `peer_launch.rs:797-815` records a remote launch's initial input with `from: InputSource::User`, `created_by: Some(Actor::Agent)`, `sender_thread_id: None`, `creation_source: Some(CreationSource::Mcp)`, and `client_request_id` equal to `remote:{card.id}:launch` or `remote:{peer_node_id}:{origin_thread_id}:launch:{key}`.
   - Because `sender_thread_id` is `None` (a remote peer thread ID is never a local ancestor), `inspect_run_inputs_before` classified that initial launch input as `None => RunInputProvenance::Unauthorized`, blocking even an accepted direct human mid-run steer into Turn 1 (unlike local launches in `#5240`).
   - Additionally, `DeskEvents::keep` -> `slim_desk_input` (`crates/goat2-host-cua/src/cua/desk_log.rs:59-72`) stripped `client_request_id` on `InputSource::User` inputs.

### GOAT 1 Parity Check
GOAT 1 used `ComputerUseLeases.ts` (`computer_use.request` / `computer_use.grant`) and did not have GOAT 2's Pen-2 `full_access_cua_ancestry` gate (`#4917`, `#5064`, `#5240`). GOAT 2's owner policy (`docs/DECISIONS.md`) keeps `full-access` as the default mode with zero-prompt CUA on person-driven Full Access turns and strict fail-closed provenance on unattended/remote runs.

## Planned Design (incorporating Dual A-Gate Round 1 findings)
1. **Preserve thread-level local ancestry invariant (`crates/goat2-host-cua/src/cua/desk_log/provenance.rs`):**
   - Keep `full_access_cua_ancestry` and `is_full_access_cua_thread` strictly local (`allow_remote_user_launch = false`), so `is_full_access_cua_thread` continues returning `false` for Pen-2-launched threads (preserving `dispatched_full_access_tests.rs:1015` unchanged, and keeping `is_top_level_full_access_person_facing_thread` local-only for `#4443` scheduled mention admission).
   - Add `RemoteLaunchOrigin { thread_id, origin_thread_id }` and `full_access_cua_run_ancestry` (`allow_remote_user_launch = true`) used by `is_full_access_cua_run_inner`:
     - On `(None, Some(lineage))` when `card.kind == ThreadKind::User`, `lineage.kind == LaunchLineageKind::Launch`, `lineage.via != Some(LaunchLineageVia::DelegateTask)`, `!lineage.thread_id.as_str().is_empty()`, and `lineage.environment_id.is_some()`:
       - **A-Gate R1 P1-1 (Security):** Explicitly return `None` when `goat2_contracts::is_external_channel_thread_id(lineage.thread_id.as_str()) || goat2_contracts::is_unlinked_external_channel_thread_id(lineage.thread_id.as_str())` so remote launches from Slack/Discord/Telegram channel threads always fail closed even on direct human turns.
       - **A-Gate R1 P2-3:** Propagate `allow_remote_user_launch` into `card.side_chat_of` recursion (sharing `visited` for cycle protection) in both `(None, None)` and remote `(None, Some(lineage))`, while keeping `remote_launch = None` whenever `current != *thread_id` (a side chat or local child never inherits `RemoteLaunchOrigin`).
       - Never add `lineage.thread_id` to `local_ancestors` (remote peer threads are never local ancestors).
       - Return `Some(RunAncestry { local_ancestors, remote_launch })`.
     - Remote `task.create` (`ThreadKind::Worker` or `LaunchLineageVia::DelegateTask`), Plan mode, non-FullAccess, external channel threads, `forked_from` external channel, and non-local-owner bots still return `None`.
2. **Exact remote-launch initial input recognition for accepted mid-run person steers (`crates/goat2-host-cua/src/cua/desk_log/log_reads.rs` and `desk_log.rs`):**
   - **A-Gate R1 P1-2 / R2 P1-1 (File cap `< 1,000` lines):** Move the inline `#[cfg(test)] mod tests` body (`log_reads.rs:699-953`) into `log_reads_person_run_tests.rs` (keeping `#[cfg(test)] #[path = "log_reads_person_run_tests.rs"] mod tests;`) so `log_reads.rs` stays well below 800 lines.
   - Preserve `client_request_id` in `slim_desk_input` for `is_remote_launch_input_candidate` (`from == User && kind.is_none() && created_by == Some(Agent) && sender_thread_id.is_none() && creation_source == Some(Mcp) && client_request_id.starts_with("remote:")`), while still dropping `text`, `attachments`, and `context_records`.
   - **A-Gate R1 P2-2 / R2 P2-1 (Colon-safe matching):** `is_remote_launch_input_for(i, origin)` requires `!origin.thread_id.as_str().is_empty() && !origin.origin_thread_id.is_empty()` and matches ONLY:
     - Unkeyed: `i.client_request_id == format!("remote:{}:launch", origin.thread_id)`, OR
     - Keyed: `let rest = i.client_request_id.strip_prefix("remote:")?; let (peer_node_id, after_peer) = rest.split_once(':')?;` with `!peer_node_id.is_empty()`, then `let key = after_peer.strip_prefix(origin.origin_thread_id.as_str())?.strip_prefix(":launch:")?;` with `!key.trim().is_empty()`.
   - **A-Gate R1 P2-1 (Defense-in-depth):** In `inspect_run_inputs_with_origin`, only waive a matched `RemoteLaunch` input when `started_set.contains(id)`; if a `RemoteLaunch`-shaped input ever appears solely as a mid-run steer (`!started_set.contains(id)`), return `RunInputProvenance::Unauthorized`. When `has_person == false`, `RemoteLaunch` fails closed (`RunInputProvenance::Unauthorized`); when `has_person == true` (on-time person start input or accepted on-time person steer), it is waived as launcher data. Remote `thread.send` (`from: System`), outside MCP `thread.send`, non-ancestor local agent `thread.send`, and scheduled/channel inputs ALWAYS return `RunInputProvenance::Unauthorized`.
3. **Make `ApprovalDesk::full_access_run` self-contained and remove redundant `desk.full_access` pre-checks:**
   - `crates/goat2-host-cua/src/cua/engine/mod.rs`: default `full_access_run` returns `self.full_access(thread).await && self.person_started(thread, run).await` so mock test desks stay fail-closed when `full_access == false`.
   - `crates/goat2-host-cua/src/cua/engine/approve_list.rs`: update BOTH gates (lines 55-63 and 171-174) to `full_access_run || (self.desk.full_access(&ctx.thread).await && self.desk.thread_mentioned_app(&ctx.thread, app).await)`.
   - `crates/goat2-host-cua/src/cua/engine/input.rs` (999 -> **998 lines**, strictly `< 1,000`) and `secret_fill.rs` (840 -> **839 lines**): `full_access_foreground = self.desk.full_access_run(&ctx.thread, &ctx.run_id).await && !self.desk.foreground_denied(&ctx.thread, &ctx.run_id).await`.
   - `crates/goat2-host-cua/src/cua/engine/live_providers.rs` (all 3 sites: lines 13-25, 256-278, 499-517): when `active_run_full_access` returns `Some(allowed)`, use `allowed` directly; in the `None` fallback (mock desks), require `desk.full_access && live_person_runs`.
   - `crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch/computer_use.rs`:
     - `full_access = caller_full_access_cua_run(host, caller).await` in `handle_computer_use_request` (line 87) and `handle_computer_use_update` (line 518), matching `handle_computer_use_foreground_request` (line 281).
     - **A-Gate R2 P1-2:** In `handle_computer_use_foreground_request` (`computer_use.rs:337-358`), keep `CuaRequestState::Decided(AppAnswer::Deny)` first (fail-closed) and `Decided(AllowOnce|AlwaysAllow)` second, then allow `full_access && caller_full_access_cua_run(host, caller).await` to grant on `CuaRequestState::None | CuaRequestState::Open(_) | CuaRequestState::ClosedAt(_)` (falling back to `needs_foreground_human` / `open_card` if post-fence recheck returns `false`), so a mid-run person steer into an unattended Turn 1 that already opened a foreground card also succeeds on `computer_use.request({ foreground: true })`.

## Verification Plan (incorporating A-Gate R2 P1-3 & P2-2)
- **RED -> GREEN unit tests in `crates/goat2-host-cua/src/cua/desk_log/log_reads_person_run_tests.rs`:**
  - Exact remote-launch key matching (keyed & unkeyed, colon in `origin_thread_id`/`key`), fail-closed without person input, admitted on accepted person steer, rejected if `RemoteLaunch`-shaped input arrives as a mid-run steer (`!started_set.contains(id)`), rejected on remote `thread.send` (`from: System`), rejected on wrong origin thread / malformed key, rejected on in-flight/declined/late person steer.
- **RED -> GREEN cross-platform `CuaAppEngine` tests in `crates/goat2-host-cua` (in-memory `tokio::io::duplex` MCP `CuaDriver`, runs natively on Windows/macOS/Linux with 0 subprocesses):**
  - Directly exercises `AppMethod::BindApp` (`{ window_id: 7 }`), `AppMethod::BringToFront` (`input.rs:286-299`), foreground `AppMethod::FillSecret` (`secret_fill.rs:459-469`), `EngineLiveControlProvider::snapshot` & `EngineDesktopLiveControlProvider::resolve_admitted_target` (`live_providers.rs`) with `desk.full_access() == false` and `desk.full_access_run() == true` / `active_run_full_access() == Some(true)` vs `false` / `Some(false)`, plus explicit `foreground_denied == true`, plus mock-desk default `full_access_run` when `full_access() == false && person_started() == true`.
- **RED -> GREEN end-to-end host + `HostDesk` + `CuaAppEngine` + MCP tests in a new `< 1,000`-line file `crates/goat2-host-mcp-dispatch/src/cua/desk/remote_launch_person_turn_tests.rs` (wired from `crates/goat2-host-mcp-dispatch/src/cua/desk/tests.rs`):**
  1. Pen-2-launched `FullAccess` `ThreadKind::User` thread:
     - Turn 1 (remote launch, no person input): fails closed (`app_needs_approval`, `computer_use.request` apps & foreground -> `NeedsHuman`, `desk.full_access_run == false`, `active_run_full_access == Some(false)`).
     - Host wake (`background-wait:` in the host harness; `pr-watch:` in `log_reads_person_run_tests.rs`, no person input): fails closed (`app_needs_approval`, `NeedsHuman`, `full_access_run == false`).
     - Direct human turn (with `[Capability: Computer; ref=capability_computer-use]` text, and with a host wake steered in): bypasses `app_needs_approval`, `computer_use.request` (apps + foreground) & `computer_use.update` return `granted: true` / `updated: true`, `desk.full_access_run == true`, `active_run_full_access == Some(true)`.
     - Direct human mid-run steer accepted into Turn 1 (even after Turn 1 already opened a foreground approval card): admits CUA & `computer_use.request({ foreground: true })` after acceptance (not while in flight / declined), and a child launched BEFORE the steer still fails closed while a child launched AFTER the steer auto-admits.
     - Local child spawned from Turn 1 fails closed; local child spawned from Turn 2 auto-admits and immediately revokes if the Pen-2 thread is downgraded to `ApprovalRequired`.
     - Negative security invariants:
       - Remote launch whose `origin_thread_id` is an external channel thread (`thr_slack_...` / `thr_discord_...` / `thr_telegram_...` / unlinked) fails closed even on direct human turns (A-Gate R1 P1-1).
       - Remote `thread.send` (`from: System`) steered into a person turn immediately revokes Full Access (`app_needs_approval`, `NeedsHuman`, `active_run_full_access == Some(false)`).
       - Excluded app (`com.1password.1password`) -> `app_excluded`.
       - Explicit same-run `AppAnswer::Deny` -> `app_denied`; explicit `foreground_denied` -> `foreground_denied` error.
       - Plan mode -> `plan_mode_read_only`; non-FullAccess (`ApprovalRequired`) -> `app_needs_approval` + `NeedsHuman`.
       - Remote `task.create` (`ThreadKind::Worker`, `via: DelegateTask`) -> fails closed even on person input.
       - Scheduled task / Slack thread -> fails closed.
- **Targeted commands:**
  - `cargo test -p goat2-host-cua --lib`
  - `cargo test -p goat2-host-core --lib cua::desk`
  - `cargo test -p goat2-host-mcp-dispatch --lib cua::desk`
  - `cargo test -p goat2-host-mcp-dispatch --lib extra_dispatch`
  - `cargo clippy -p goat2-host-cua -p goat2-host-core -p goat2-host-mcp-dispatch --all-targets -- -D warnings`
  - `node scripts/check-discipline.ts origin/goat2 HEAD`
  - Verify `crates/goat2-host-core/src/` net prod lines `<= 0` and every touched Rust file `< 1,000` lines.

## Dual A-Gate Reviews
- **Round 1 — A-Gate Reviewer 1 (`antigravity / gemini-4-neon`, Security & Provenance):** `REQUEST_CHANGES` — P1-1 (reject remote launches with external-channel `origin_thread_id`), P1-2 (`log_reads.rs` / `input.rs` `< 1,000`-line headroom), P2-1 (waive `RemoteLaunch` only in `started_set`), P2-2 (colon-safe `strip_prefix` parsing), P2-3 (`side_chat_of` recursion propagation & both `approve_list.rs` gates). All 5 items folded into Planned Design above.
- **Round 1 — A-Gate Reviewer 2 (`antigravity / gemini-4-neon`, Architecture & Wiring):** `REQUEST_CHANGES` — P1-1 (`log_reads.rs` `< 1,000`-line split), P1-2 (`handle_computer_use_foreground_request` mid-run steer over `Open`/`ClosedAt` card), P1-3 (cross-platform `BindApp` + `BringToFront` + `FillSecret` test coverage on Windows), P2-1 (colon-safe parsing), P2-2 (`live_providers` & `secret_fill` unit tests). All 5 items folded into Planned Design and Verification Plan above.
- **Round 2 — A-Gate Reviewer 1 (`antigravity / gemini-4-neon`):** `APPROVE` (0 P0/P1).
- **Round 2 — A-Gate Reviewer 2 (`antigravity / gemini-4-neon`):** `APPROVE` (0 P0/P1).

## Dual C-Gate Reviews
- **C-Gate Reviewer 1 (`antigravity / gemini-4-neon`, Security & Provenance):** `APPROVE` (0 P0, 0 P1, 0 P2, 3 P3 nits: UTF-8 BOM on commit subject, stale doc comment on `ApprovalDesk::full_access_run`, test comment alignment — all 3 resolved).
- **C-Gate Reviewer 2 (`antigravity / gemini-4-neon`, Code Quality, Correctness & Test Coverage):** `APPROVE` (0 P0, 0 P1, 1 P2, 4 P3 nits: added explicit `foreground_denied` MCP assertion after accepted mid-run person steer in `remote_launch_person_turn_tests.rs`, simplified `CuaDriver::from_test_mcp_service` to `transport_eof: None`, updated doc comment & devlog proofs, stripped UTF-8 BOM from commit subject — all resolved).

## Verification Proofs
### RED (on unfixed baseline `39c89a0694695fc223d06b9a038abf55936528c0`)
- `cargo test -p goat2-host-cua --lib full_access_run_gate`:
  - `default_approval_desk_full_access_run_stays_fail_closed_when_full_access_is_false` FAILED (`default ApprovalDesk::full_access_run must require full_access() == true`).
- `cargo test -p goat2-host-mcp-dispatch --lib remote_launch_person_turn`:
  - `pen2_launched_full_access_thread_admits_direct_human_turns_and_blocks_unattended_runs` FAILED (`assertion failed: h.desk.full_access_run(&tid, &human_run.run_id).await`).
  - `pen2_launched_turn1_midrun_person_steer_admits_after_acceptance_without_laundering` FAILED (`assertion failed: h.desk.full_access_run(&tid, &turn1.run_id).await`).
  - `pen2_negative_boundaries_fail_closed_even_on_direct_human_turns` ok.

### GREEN (final verified state)
- `cargo test -p goat2-host-cua --lib cua::desk_log`: `ok. 10 passed; 0 failed; 0 ignored` (0.00s).
- `cargo test -p goat2-host-cua --lib cua::engine`: `ok. 64 passed; 0 failed; 4 ignored` (0.22s; ignored = 4 macOS real-desktop tests; includes cross-platform in-memory MCP `CuaDriver` test exercising `BindApp`, `BringToFront`, foreground `prepare_secret_fill_context`, and `live_providers` natively on Windows).
- `cargo test -p goat2-host-core --lib cua::desk`: `ok. 32 passed; 0 failed; 0 ignored` (19.81s).
- `cargo test -p goat2-host-mcp-dispatch --lib cua::desk`: `ok. 22 passed; 0 failed; 0 ignored` (18.79s; includes unchanged `dispatched_full_access_tests.rs:1015`, `wake_lifecycle_tests.rs`, `midrun_steer_provenance_tests.rs`, and all 3 `remote_launch_person_turn_tests.rs` tests including explicit `foreground_denied` after mid-run person steer).
- `cargo test -p goat2-host-mcp-dispatch --lib extra_dispatch`: `ok. 83 passed; 0 failed; 1 ignored` (23.41s; ignored = live GitHub `pull_request_watch_live_public_cycle`).
- `cargo clippy -p goat2-host-cua -p goat2-host-core -p goat2-host-mcp-dispatch --all-targets -- -D warnings`: exited 0 (0 warnings, 0 errors).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`.
- `crates/goat2-host-core/src/` net production lines: `0` (`<= 0`, untouched).
- Every touched Rust file `< 1,000` lines (largest: `crates/goat2-host-cua/src/cua/engine/input.rs` at 998 lines; `log_reads.rs` reduced from 953 to 790 lines).
- `NOT RUN:` Full workspace `cargo test --workspace` and live desktop interactive E2E; `goat2-host-cua --lib` full crate run on Windows passed 710/713 with 3 unrelated pre-existing Unix-path assertions in untouched `open_file.rs` and `launch.rs`.

