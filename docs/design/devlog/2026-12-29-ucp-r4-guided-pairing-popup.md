# R4 Single-Use User-Presence Guided Pairing & VM Attach/Detach (`human_approval/1`)

## Goal
Make Pen VM/machine attach/detach (e.g. spinning up/down cloud worker VMs like `cc-11`..`cc-15`) and phone pairing
agent-initiated yet strictly gated behind a single-use R4 `human_approval/1` confirmation popup — never silent, never
unattended, never leasable, and never requiring Face ID / Touch ID biometric prompts (permanently retired by owner
decision on 2026-12-29 in favor of 1-click in-app confirmation).

## Baseline & Audit Evidence
- Base branch: `origin/goat2` (`0edaca8b`) merged with `origin/feat/ucp-p1-human-approval-lease` (`e558e147`).
- Audited `crates/goat2-host-mesh/src/pen_links/{machines,bindings,fleet_rows}.rs`, `crates/goat2-host-mesh/src/phones.rs`,
  `crates/goat2-host-mesh/src/machine_invite.rs`, `crates/goat2-contracts/src/human_approval.rs`,
  `crates/goat2-host-mcp/src/human_approval_lease.rs`, `crates/goat2-host-control-runtime/src/control/gate.rs`, and
  `crates/goat2-host-mcp-catalog/src/catalog/`.
- Verified `crates/goat2-host-core/src` has 0 net production lines (only 6 test-only lines in
  `instructions_catalog_groups_tests.rs` required by `scripts/mcp-catalog-codegen.ts`), `Host::Inner` adds 0 fields/locks/deps,
  `ClientFrame` adds 0 variants, and prompt budget adds 0 bytes (all 6 `pen.*` tools are lazy-discovered via `goat_describe`).

## Decisions
Recorded in [`docs/DECISIONS.md`](../../DECISIONS.md) under `## 2026-12-29`:
- **R4 guided pairing & VM attach/detach**: all mutating `pen.*` tools (`pen.pair_machine`, `pen.unpair_machine`,
  `pen.create_phone_invite`, `pen.answer_phone_pairing`, `pen.cancel_phone_invite`) are unconditionally `ApprovalRiskClass::R4`
  (`leasable = false`, `requires_user_presence = true`, never auto-approved in `FullAccess`/`Auto`, never approvable by
  `DeviceKey`, never covered by `ScopedTaskLease`).
- **Face ID / Touch ID & `biometry_current_set` permanently retired**: added `UvMethod::InAppConfirmation`
  (`"in_app_confirmation"`, `proves_user_presence() == true`) representing explicit 1-click in-app human confirmation on
  desktop or a paired phone displaying exact target machine/VM name, Pen node/Noise fingerprint or 6-digit SAS code, and
  action summary. `DeviceKey` continues to return `proves_user_presence() == false`.
- **Legacy parity (`P1-1`)**: `machine.trust` and `machine.forget` in `crates/goat2-host-control-runtime/src/control/gate.rs`
  now set `full_access_bypass: false` and `allow_session: false` so no legacy tool silently bypasses human confirmation in
  `FullAccess`; legacy `ssh.host_add` remains an open follow-up pending owner disposition and R4 migration alongside PR-9.
- **Secret isolation (`P1-3`)**: raw Pen invite tokens (`goat2pen1_...`) and phone QR secrets (`goat2://pair...`) never enter
  MCP responses, errors, durable key stores, or audit logs; they travel exclusively over `LocalUiInviteDelivery` to a live
  local UI subscriber (`subscribe_local_ui_invites`), failing closed with `local_ui_required` before creating or replacing any
  live invite when no local UI listener is attached.
- **Offline & atomic binding safety (`P1-4`, `P2-1..P2-4`)**: offline bound machines resolve their real persisted Pen node ID
  via `PenLinks::bound_node_for_device` (never a placeholder), revisions bind monotonic `bindings_generation` / `pairing_gen`
  and former Pen node on `retrust`, execution re-verifies `state_revision` after `HumanApprovalGate::start`, and final writes
  atomically check `expected_pen_node_id` under `reconcile_lock` (`set_machine_enabled_for_node`, `forget_for_node`).

## Security Review (Opus 5.6 `anthropic/claude-opus-5-6` `high`)
- **Round 1 (`thr_681abee0af3f270f4a90d1328258e818`)**: 0 P0, 4 P1, 8 P2, 4 P3.
  - Resolved all 4 P1s: closed `machine.trust`/`machine.forget` FullAccess bypass (`P1-1`); implemented persistent fail-closed
    `HostApproverKeys` (`human-approvers.json`, cross-checked against live `Phones::rows()`) + `enroll_in_app_approver` /
    `revoke_approver` (`P1-2`); added `LocalUiInviteDelivery` local-UI-only delivery with `local_ui_required` pre-check (`P1-3`);
    replaced `"offline-bound"` placeholder with real `PenLinks::bound_node_for_device` (`P1-4`).
  - Resolved P2-1..P2-5, P2-7, P2-8 and P3-1, P3-3, P3-4: post-`start` re-resolution + `state_revision` verification,
    atomic `*_for_node` writes under `reconcile_lock`, monotonic `bindings_generation`, consistent Pen node + Noise fingerprints,
    `failure_classes.rs` classification for all `approval_*` and `pen_*` pre-execution refusals, scrubbed `reason` & decode
    errors, fail-closed Pen `identity.json` signer loading, logged `finish` audit warnings, and rejected already-ended phone
    invites on `pen.cancel_phone_invite`.
- **Round 2 (`thr_681abee0af3f270f4a90d1328258e818`)**: 0 P0, 1 P1 (`P1-A`: unwired production callers / split-feature switch), 6 P2, 6 P3. Confirmed all Round 1 security bypasses closed.
  - Resolved `P1-A`: exposed `pen_pairing` publicly (`pub mod pen_pairing`) and gated all 5 mutating `pen.*` tools behind the default-off `GOAT2_ENABLE_R4_GUIDED_PAIRING` switch (`r4_guided_pairing_disabled` fail-closed until UCP PR-9 enables the desktop/mobile popup; `set_r4_guided_pairing_enabled` for host/test opt-in).
  - Resolved Round 2 compile coercion (`Arc<dyn ApproverKeys>`), save-before-publish in `HostApproverKeys::enroll` (`P2-4`), separate desktop vs phone enrollment APIs (`enroll_desktop_in_app_approver`, `enroll_phone_in_app_approver`), distinct post-start error codes (`pen_invite_unavailable`, `invite_delivery_failed`), `"machine.forget"` added to `EXPLICIT_CARD_PATHS`, stale FullAccess text updated in `gate.rs` / `control.json` / `control/tests.rs`, and `DECISIONS.md` cleaned of unauthorized `ssh.host_add` owner-exception wording.
- **Round 3 (`thr_681abee0af3f270f4a90d1328258e818`)**: **0 P0, 0 P1** — security review gate cleared for this slice with `GOAT2_ENABLE_R4_GUIDED_PAIRING` off by default. Aligned `ssh.host_add` wording in `DECISIONS.md` and this devlog, fixed 5 Clippy style lints (`collapsible_if`, `unused_imports`, `match_like_matches_macro`, `too_many_arguments`), and kept the remaining P2 items tracked as UCP PR-9 prerequisites below.

## Verification Proofs
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-contracts --test human_approval`: **10 passed, 0 failed**.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-mcp-catalog`: **45 passed (39 unit + 4 output_schema_conformance + 2 strict_schema_catalog), 0 failed**.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-ports --lib -- pen_pairing failure_classes chat_approval`: **22 passed, 0 failed** (pre-style-only `collapsible_if` collapse; verified post-edit via Clippy `--all-targets`).
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-control-runtime --lib -- gate`: **6 passed, 0 failed**.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-mcp --lib -- human_approval_lease canonical_routes registry_examples registry_schema outside_client remote_mcp_policy gate`: **80 passed, 0 failed**.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-mesh --lib -- pen_links`: **124 passed, 0 failed**.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-mcp-dispatch --lib -- pen_pairing machine_trust full_access_runs_operational`: **11 passed, 0 failed** (pre-style-only Clippy lint cleanup in `mod.rs`/`execute.rs`; verified post-edit via Clippy `--all-targets`).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-contracts -p goat2-host-mcp-catalog -p goat2-host-ports -p goat2-host-mesh -p goat2-host-mcp -p goat2-host-control-runtime -p goat2-host-mcp-dispatch -- -D warnings`: **passed (0 warnings, exit 0)** on final Rust tree.
- `rustfmt --edition 2024 --check` on all 32 modified/created `.rs` files: **passed (`RUSTFMT_OK`)**.
- `node scripts/mcp-catalog-codegen.ts --check`: **in sync**.
- `python3 scripts/check-layers.py --manifests`: **ok, 80 crates, 0 without a layer, 0 layer violations**.
- `node scripts/check-ratchets.ts`: **passed (exit 0)**, including `prompt-budget`, `host-core` production lines/fields/locks, `audit-unwired-seams`, `perf-guards`, and `regex-linear`.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **0 findings** (verified on committed HEAD).
- `find target/debug/deps -name '*.dSYM' | wc -l`: **0**.
- `git diff --stat e558e147 -- crates/goat2-host-core/src/`: **0 production lines** (+6 test-only lines in `instructions_catalog_groups_tests.rs`).
- Every modified/created production `.rs` file is `<= 960` lines (`<= 1,000` cap).
- `NOT RUN:` Full-workspace `cargo test --workspace` and post-style-fix re-execution of `goat2-host-ports` / `goat2-host-mcp-dispatch` unit tests (only Clippy style edits—`collapsible_if`, `#[cfg]` import gate, `!matches!`, `#[allow(clippy::too_many_arguments)]`—occurred after the green test runs, and `cargo clippy --locked --all-targets ... -- -D warnings` passed cleanly after those edits); whole-workspace `cargo fmt --all -- --check` (all 32 touched `.rs` files verified via `rustfmt --edition 2024 --check`); desktop/mobile UI E2E (deferred to UCP PR-9 while `GOAT2_ENABLE_R4_GUIDED_PAIRING` is off by default).

## Open Gaps / PR-9 Prerequisites
1. **Desktop/mobile confirmation popup & switch removal (UCP PR-9)**: client popup rendering and signing for `human_approval_r4` wires in UCP PR-9 alongside `human_approval/1` transport advertisement; until then, mutating `pen.*` tools stay fail-closed behind `GOAT2_ENABLE_R4_GUIDED_PAIRING`.
2. **Cross-run approval continuation (`run_id` binding, Round 1 P2-6 / Round 2 P2-5)**: `HumanApprovalGate` binds offers to `(thread_id, run_id, origin)`. If an agent ends its turn while waiting for confirmation, PR-9 must either hold the run open or execute the confirmed request directly on the host upon popup confirmation.
3. **Approver key storage hardening (`P2-2`, `P2-3`)**: before PR-9 enrolls real desktop/phone keys in production, move `human-approvers.json` to OS keychain / authenticated host storage inaccessible to agent shells and verify `PhoneTrustLevel::Owner` + pinned `sign_pub` on phone approvers.
4. **Legacy `machine.trust` / `machine.forget` per-call consumption (`P2-1`) and `ssh.host_add` (`P2-6`)**: `machine.trust` and `machine.forget` now require tap-only human confirmation in every runtime mode (`full_access_bypass: false`, `allow_session: false`, `EXPLICIT_CARD_PATHS`); moving them from per-run scope to single-use `human_approval/1` R4 and evaluating `ssh.host_add` follow with PR-9.
