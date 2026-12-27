# VULN-2 P1 Security Fixes: Approval Option Bypass & In-Process Phone Foreground TOCTOU

- **Date:** 2026-12-26
- **Class:** C4 (Security / permissions / concurrency)
- **Base:** `origin/goat2` (`698a2f3171`)
- **Scope:**
  - **P1-1:** Approval option bypass in `crates/goat2-host-core/src/core/actor/resolve.rs` (and defense-in-depth in `crates/goat2-host-core/src/cua/desk/approval.rs`).
  - **P1-2:** In-process phone foreground TOCTOU in `crates/goat2-phone/src/engine/` (`execution.rs`, `execution_fill.rs`, `execution_surface.rs`, `observation.rs`) and `crates/goat2-phone/src/adapter.rs`.

## Phase P: Research Record (`RESEARCH-GATE-01`)

### Read-Only Research Lanes
1. **P1-1 Approval Options & CUA Approvals** (`thr_fb78a2710c367a1e4e54ee951c1e03ad`, completed)
   - Inventoried all `RequestKind::Approval` producers across host gates, CUA desk, and engines (`grants.rs`, `escalation.rs`, `cua/desk/open.rs`, `cua/desk/approval.rs`, `cua/desk_log/late_cards.rs`, `cua_approvals.rs`, `control/gate.rs`, `project_delete_approval.rs`, `write_policy.rs`, `scheduled_tasks/gate.rs`, `mcp_thread_prompts.rs`, `attachments_requests.rs`, `engine_events.rs`, `steer.rs`, `goat2-engine-{codex,claude,acp,sdk}`).
   - Confirmed `resolve.rs:197-213` currently accepts `AcceptForSession` for every non-code-cell `RequestKind::Approval` without loading the linked `LogEvent::ItemCompleted` (`request.item_id`) or checking `request.item` `TurnItemBody::ApprovalRequest.options`.
   - Confirmed sensitive CUA approvals (`foreground_request_id`, `permission_request_id`, `resume_request_id`, `code_cell_approval`, ephemeral PID keys) must never accept `AcceptForSession`, while non-code-cell, non-ephemeral, non-excluded per-app CUA cards (`computer_use_app: Some(app)`) legitimately allow `AcceptForSession`.
2. **P1-2 In-Process Phone Foreground TOCTOU** (`thr_80034ee7eb2418c49ed79e30e0bb9aaf`, completed)
   - Audited all in-process mutating paths in `crates/goat2-phone`: `CommandEngine::execute_one_with_secret_provider`, `execute_fill_secret`, `execute_open_url`, `execute_clipboard`, `dispatch_live_input`, and `Goat2PhoneAdapter::with_mock`.
   - Confirmed `execute_one_with_secret_provider` evaluates `policy_guard` against stale `session.last_observation.foreground_bundle`, never calls `is_protected_app`, never performs a live `driver.observe()` probe, and performs no pre-dispatch curtain/state TOCTOU recheck before `driver.send_command()`.
   - Confirmed `Goat2PhoneAdapter::with_mock` leaves `engine.policy_guard = NeutralPolicyGuard` instead of wiring `sensitive_denylist`.
   - Confirmed `execute_fill_secret` runs no live probe before or after `provider.resolve().await`, and skips `fill_fences_still_hold` for device-held secrets.

### Sources Reopened & Verified
- `crates/goat2-host-core/src/core/actor/resolve.rs:197-213,306-396`
- `crates/goat2-host-core/src/core/actor/engine_events.rs:290-367`
- `crates/goat2-host-core/src/core/actor/steer.rs:519-575`
- `crates/goat2-host-ports/src/bot/decisions.rs:163-190` (`request_item` handles reused `item_id` across runs)
- `crates/goat2-host-channels/src/slack_agent/cards.rs:235-254` (`approval_allows_session` fail-closed pattern)
- `crates/goat2-host-cua/src/cua/desk_log/late_cards.rs:90-160,280-342` (`carry_late_answers`, `foreground_card`)
- `crates/goat2-host-core/src/cua/desk/open.rs:75-150` and `approval.rs:146-186,330-435`
- `crates/goat2-host/tests/core_behaviour.rs:4005-4045,10435-10500` and `reused_item_ids.rs:1-91`
- `crates/goat2-engine-sdk/src/pi/events/requests.rs:150-220`
- `crates/goat2-phone/src/engine/execution.rs:151-575`
- `crates/goat2-phone/src/engine/execution_fill.rs:8-171`
- `crates/goat2-phone/src/engine/execution_surface.rs:28-586`
- `crates/goat2-phone/src/engine/observation.rs:137-260`
- `crates/goat2-phone/src/protocol_driver.rs:403-520`
- `crates/goat2-phone/src/adapter.rs:220-260,447-510`
- `crates/goat2-phone/src/tests.rs:8-310` and `guards/policy_tests.rs:310-365`
- `crates/goat2-host-device/src/device/android_bridge_driver.rs:174-260`
- `crates/goat2-host-device/src/device/android_bridge_session.rs:235-305`

### Alternatives Considered & Decisions (Updated after Plan Audit `thr_f9073956324b2d9be440f80cd7c2ef32`)

#### P1-1: Approval Option Validation
- **Option A (Selected, tightened per Plan Audit):**
  - Resolve approval `TurnItem` from `request.item` or linked `LogEvent::ItemCompleted` via `goat2_host_ports::bot::decisions::request_item(&lines, &request)` (handles reused `item_id` across runs).
  - Hard-deny `AcceptForSession` regardless of options on `code_cell_approval`, escalations, and sensitive CUA approvals (`foreground_request_id`, `permission_request_id`, `resume_request_id`, ephemeral PIDs, excluded apps).
  - For `item.body = TurnItemBody::ApprovalRequest { options: Some(opts), .. }`: require every non-`Cancel` outcome (`Accept`, `AcceptForSession`, `Decline`) to be explicitly present in `opts`.
  - For `options: None`: reject `AcceptForSession` (fail closed), allow `Accept`/`Decline`/`Cancel`.
  - For missing/unreadable `TurnItem`:
    - If `store.read_after` fails, or `TurnItem` body is not `ApprovalRequest`, or `request.item_id` starts with `engine-session:` with `request.item.is_none()` (oversized stripped card), or `request.item_id` is a non-synthetic ID whose `ItemCompleted` is missing: **fail closed — reject BOTH `Accept` and `AcceptForSession`** (only `Cancel` / safe abort allowed; `Decline` also safe non-grant? Keep `Cancel` always allowed, `Decline` allowed so engine isn't wedged, NEVER `Accept` or `AcceptForSession`).
    - Only when `request.item_id` is `None` or synthetic `engine-request_...` (from `EngineEvent::RequestOpened { item: None, item_id: None }`), allow `Accept`/`Decline`/`Cancel` while rejecting `AcceptForSession` unless the request is a verified non-code-cell, non-ephemeral, non-excluded per-app CUA card (`origin == Some(Engine)`, `code_cell_approval.is_none()`, `request.item.is_none()`, `approval_app(request, &self.id)` non-ephemeral).
  - Defense in depth: tighten `HostDesk::foreground_allowed`, `HostDesk::resumed` (`crates/goat2-host-core/src/cua/desk/approval.rs`), and `carry_late_answers` (`crates/goat2-host-cua/src/cua/desk_log/late_cards.rs`) to accept `AppAnswer::AllowOnce` / `RequestOutcome::Accept` only (never `AcceptForSession`) for foreground/resume cards.
- **Option B (Rejected):** Reject even `Accept` when `options: None` or `EngineEvent::RequestOpened { item: None, item_id: None }`. Counter-evidence: breaks real Pi `confirm`/cacheable permissions (`crates/goat2-engine-sdk/src/pi/events/requests.rs:167-215`) and existing host tests (`core_behaviour.rs:4005,10448`, `reused_item_ids.rs:28`).

#### P1-2: In-Process Phone Foreground TOCTOU
- **Option A (Selected, tightened per Plan Audit):**
  - Add defaulted `PhoneDriver::peek_observation(&self, device_id) -> Result<Observation, PhoneError>` (`crates/goat2-phone/src/protocol_driver.rs`, defaulting to `self.observe(device_id).await`), and override it on `AndroidBridgeDriver` via `AndroidBridgeSession::peek_screen()` (`read_screen()` without mutating `self.seen`) so companion Android `Tap`/`Fill`/`FillSecret` snapshot bindings are never invalidated by pre-dispatch security probes.
  - Perform a fresh live `driver.peek_observation(device_id)` probe (never overwriting `session.last_observation`) + live `foreground_bundle` / `is_protected_app` / `policy_guard` / `foreground_changed` (when `last_obs` had a prior `foreground_bundle`) / `secure_screen_detected` / live secure-element screening + final pre-dispatch curtain & state-fence (estop/epoch/pause/allow_control/taint/wait-auth/snapshot) TOCTOU recheck immediately before EVERY in-process mutating dispatch: `Tap`, `Fill`, `Swipe`, `Pinch`, `Rotate`, `ScrollUntilVisible`, `PressKey`, `Button`, `OpenApp`, `FillSecret`, `OpenUrl`, `Clipboard` (`Read` & `Write`), and `dispatch_live_input` (non-`TouchCancel` events, also checking `live_obs.locked == Some(true)`).
  - For `execute_fill_secret`: run pre-resolve `peek_observation` + target/policy/foreground/curtain check BEFORE `acquire_device_hold` and `provider.resolve()`; snapshot `curtain_with_hold` right after `acquire_device_hold`; after `provider.resolve().await`, run a second `peek_observation` + full target/policy/foreground recheck + `fill_fences_still_hold` for **both** host-held and device-held secrets + verify `curtain.snapshot(device_id) == curtain_with_hold && !curtain.is_global_curtain()`.
  - Wire `engine.with_policy_guard(Arc::clone(&policy_guard))` in `Goat2PhoneAdapter::with_mock`.
  - Update the two stale `MockPhoneDriver::default()` tests (`tests.rs:65` and `tests.rs:144`) that previously relied on missing live probes while `locked: true` (unlocking mock driver where lockscreen was unintended).
- **Option B (Rejected):** Call `driver.observe()` directly everywhere without `peek_observation`. Counter-evidence (Plan Audit P0): `AndroidBridgeSession::observe()` mutates `self.seen`, breaking 100% of companion Android `Tap`/`Fill`/`FillSecret` calls with `stale_snapshot`.

## Phase A: Plan & Verification Gates

1. **Red-first regression tests** (must fail before fix, pass after):
   - P1-1:
     - Engine approval with linked `ItemCompleted` (`request.item_id`) offering `[Accept, Decline]` rejects `AcceptForSession` with `Reason::InvalidRequest` and forwards 0 answers to engine.
     - Engine approval with linked `ItemCompleted` offering `[Decline]` (or `[]`) rejects `Accept` (and `AcceptForSession`).
     - Engine approval with `request.item_id` whose `ItemCompleted` is missing or has `options: None` fails closed on `AcceptForSession`.
     - Reused `item_id` across two runs validates against the current run's `ItemCompleted` options (not an earlier run that offered `AcceptForSession`).
     - Inline-item approval (`request.item`) offering `[Accept, Decline]` rejects `AcceptForSession`.
     - Sensitive CUA approvals (`foreground_request_id`, `permission_request_id`, `resume_request_id`, ephemeral PID app) reject `AcceptForSession` while still allowing `Accept` / `Decline`.
     - Valid non-ephemeral per-app CUA approval and engine approval explicitly offering `AcceptForSession` still accept `AcceptForSession`.
   - P1-2:
     - After observing an allowed app, switching live foreground to a protected/denylisted app (`com.apple.Passwords`) causes in-process `PressKey`, `Button`, `Tap`, `Fill`, `Swipe`, `Pinch`, `Rotate`, `ScrollUntilVisible`, `FillSecret`, and `dispatch_live_input` to refuse fail-closed with `hard_denied_app` and 0 commands delivered to driver.
     - Switching live foreground from benign app A to benign app B after `observe()` causes in-process `PressKey`, `Button`, `Tap`, `Fill`, etc. to refuse with `foreground_changed`.
     - Enabling `secure_screen_detected` after `observe()` causes in-process mutating dispatch to refuse with `secure_screen_detected`.
     - Final TOCTOU recheck: raising privacy curtain / emergency stop / pausing control / invalidating epoch / tainting session during the async `observe()` probe refuses dispatch before `driver.send_command()` runs.
     - `FillSecret` post-resolve TOCTOU: switching foreground to a protected app or browser during `provider.resolve().await` refuses before `driver.fill_secret_at()`.
     - `OpenApp` targeting a protected app or invoked over a protected foreground app refuses fail-closed.
2. **Verification commands:**
   - `cargo fmt --all -- --check`
   - `cargo clippy -p goat2-host-core -p goat2-phone --all-targets -- -D warnings`
   - `cargo test -p goat2-host-core` and `cargo test -p goat2-phone` (plus targeted `goat2-host` integration tests if compilable on this host without `openssl-sys`, otherwise documented under `NOT RUN:`)
   - `node scripts/check-discipline.ts origin/goat2 HEAD`
   - Independent C-Gate security code review (0 P0 / 0 P1)
   - Verify 0 `.dSYM` bundles and clean git status before PR/report handoff.

## Audit & Execution Log
- [x] **Phase P:** 2 parallel read-only research leaves (`thr_fb78a2710c367a1e4e54ee951c1e03ad`, `thr_80034ee7eb2418c49ed79e30e0bb9aaf`) completed; all key sources reopened and verified.
- [x] **Phase A (Plan Audit):** Independent reviewer (`thr_f9073956324b2d9be440f80cd7c2ef32`, Gemini 4 Neon high) caught 2 P0s (`AndroidBridgeDriver::observe` mutating `self.seen` -> added `PhoneDriver::peek_observation` / `AndroidBridgeSession::peek_screen`; `execute_fill_secret` self-curtain trap) and 4 P1s (oversized `SessionRequestOpened` / non-synthetic missing `ItemCompleted` failing closed on `Accept`; `approval_app` + `late_cards.rs` tightening; `execute_open_url` / `execute_clipboard` final state-fence TOCTOU recheck; locked mock fixtures in `tests.rs`). All 6 findings incorporated into the plan before coding.
- [x] **Phase B (Red -> Green):**
  - Red-first run on unpatched code:
    - `cargo test -p goat2-phone --lib inproc_foreground_toctou_tests`: `0 passed; 4 failed`
    - `cargo test -p goat2-host-core --lib approval_options_tests`: `0 passed; 5 failed`
  - Applied minimal fixes across `goat2-host-core`, `goat2-host-cua`, `goat2-phone`, and `goat2-host-device`.
- [x] **Phase C (Independent C-Gate Review):**
  - **Round 1** (`thr_e4aefde3623a4f55464dcfcfba6c9524`, Gemini 4 Neon high): `REQUEST_CHANGES (0 P0 / 4 P1)` — (1) restore engine-native `options: None` (`origin: None`) `AcceptForSession` parity while keeping host-origin `options: None` fail-closed; (2) run `peek_observation` on `TouchMove`/`TouchEnd` in `dispatch_live_input`; (3) validate exact `curtain_with_hold.epoch == { global_epoch, device_epoch + 1 }` before `provider.resolve()`; (4) check `has_secure_field(&live_obs)` in `PressKey`. All 4 resolved with regression tests.
  - **Round 2** (`thr_e4aefde3623a4f55464dcfcfba6c9524`, continued): **`APPROVE (0 P0 / 0 P1)`**.
- [x] **Phase C (Fresh Verification Proofs on final code):**
  - `cargo fmt --all -- --check` -> exit `0`
  - `cargo clippy -p goat2-phone -p goat2-host-device -p goat2-host-cua -p goat2-host-core --all-targets -- -D warnings` -> exit `0` (0 warnings)
  - `cargo test -p goat2-phone --lib` -> `371 passed; 0 failed; 0 ignored` (incl. 4/4 `inproc_foreground_toctou_tests`)
  - `cargo test -p goat2-host-device --lib` -> `542 passed; 0 failed; 1 ignored`
  - `cargo test -p goat2-host-cua --lib desk_log` -> `11 passed; 0 failed; 0 ignored` (full `goat2-host-cua --lib` ran `1258 passed; 2 failed` due to 2 pre-existing Linux headless `foreign_input_tests` screenshot window-bounds failures unrelated to `late_cards.rs`)
  - `cargo test -p goat2-host-core --lib` -> `780 passed; 0 failed; 3 ignored` (incl. 5/5 `approval_options_tests`)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`
  - `.dSYM` bundles in `target/debug/deps`: `0`
  - `NOT RUN:` `cargo test --workspace` / `goat2-host` full integration binary (host lacks `libssl-dev` / `pkg-config` for unrelated `openssl-sys` workspace crates); `pnpm -r typecheck` / mobile builds (Rust-only security diff, no TS/mobile files touched).
- [x] **Phase D:** Committed as `JUN <jun@lidgeai.com>`, cleaned `target/`, and completed PR/patch handoff without merging (`authority.merge = false`).

## Follow-up: requests with no card, and waits on a thread that goes idle

`lane=full` on `82d78a06ff93` failed five `goat2-host` tests in `host-it-1-of-3`.

- **A runless approval the engine raised with no card (regression of P1-1).** `SessionRequestOpened` with neither `item` nor
  `itemId` was refused like a card left out for its size, so nobody could accept it. The actor now remembers these requests of
  the live session. They take `Accept` or `Decline`, never `AcceptForSession`, as a request inside a run does. A card over the
  size limit, a card the engine named but did not send, and a request from before a restart still take no grant.
- **Two tests sent `AcceptForSession` to a card that did not offer it** (`agent_grants`, `mcp_part5_ops`). The refusal is P1-1
  working as decided. The tests now expect it, and that the request stays open.
- **`thread.wait` slept until its deadline (not P1-1).** A run's last line is published before the thread stops being busy, and
  that change writes no line. #7425 moved the append off the async worker, which widened the gap enough to fail every time in
  `a_child_waiting_for_its_parent_to_settle_never_waits_on_itself`. The end of busy now wakes run-end and reply waits.
