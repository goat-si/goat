# Aside Parity Follow-ups (Post-Train #8)

## Goal
Resolve the four explicit follow-up items recorded by Aside parity review after PRs #7863, #7826, and #7827 landed on `origin/goat2` (`1ad71be510c6`), each proven RED -> GREEN, with zero overlap with open PR #7867, zero lines added to `crates/goat2-host-core/src`, and zero native mobile edits, ready as an unmerged Stage 1 PR against `goat2`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `1ad71be510c6` (`train: batch #8 (#7879)`).
- **Item 1 — Remote Control confirmed-local-host `goatTurn` gate** (observed in code & RED test):
  - `crates/goat2-aside-acp/src/prompt.rs` previously gated `goatTurn` using `config.on_this_machine()`, which returned `true` whenever `host` was unset. When Remote Control resolved an unset host to the first online remote machine, `goatTurn` was still attached, causing that remote GOAT to refuse tool calls with `goat_turn_invalid`.
  - RED proof: `goat_turn::remote_control_attaches_goat_turn_only_when_resolved_host_is_confirmed_local` in `crates/goat2-aside-acp/tests/steer/goat_turn.rs` failed because the unset-host-resolves-remote case still embedded `goatTurn`.
- **Item 2 — `provider.list` outside-client `thread_not_found` bug** (observed in code & RED test):
  - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/provider_list.rs` unconditionally looked up `self.store().card(&caller.thread_id)` and returned `thread_not_found` even for allowlisted outside-client tokens that have no thread card.
  - RED proof: `outside_client_provider_list_succeeds_while_preserving_thread_and_scope_boundaries` in `crates/goat2-host/tests/mcp_aside_thread_bridge.rs` failed with `{"status":"error","error":{"code":"not_found","reason":"thread_not_found","message":"calling thread not found","retryable":false}}`.
- **Item 3 — Sign-in-link wait start path `goatTurn` lifecycle** (observed in code & RED test):
  - `crates/goat2-engine-acp/src/engine/signin.rs` cloned `self.goat_turn` without consuming or clearing it on declined/stopped/shutdown starts, allowing a stale `goatTurn` to leak into subsequent turns after sign-in.
  - RED proof: `signin_pending_binds_and_cleans_up_goat_turn_without_leaking_across_turns` and `signin_pending_forwards_goat_turn_on_restart_turn_after_signin` in `crates/goat2-engine-acp/tests/send_gate.rs` failed showing leaked `goatTurn` values on subsequent turns.
- **Item 4 — Antigravity `modelLimited` / `quotaWindowsForModel` regression** (observed in code & RED test):
  - `packages/goat2-client/src/shared/antigravityQuota.ts` partitioned all Antigravity windows strictly by window `id` family, ignoring explicit `modelIds` when a window's `id` family differed from the model's family.
  - RED proof: `apps/web/src/providers/accounts.test.ts` and `packages/goat2-client/src/shared/antigravityQuota.test.ts` failed when a window carried explicit `modelIds` whose model family differed from the window `id`.

## Decisions
1. **Fail-closed Remote Control host locality (`crates/goat2-aside-acp/src/{remote.rs,turn.rs,prompt.rs,remote_stream.rs}`):**
   - Keep `goatTurn` parsed in `ExtractedPrompt::for_aside` (preserving signature to avoid touching `server.rs` owned by PR #7867) and gate at dispatch time (`for_remote(confirmed_local)` and `for_cli(on_this_machine)`).
   - Confirm locality via `RemoteControlClient::is_host_confirmed_local(host_id)` backed by `/remote/hosts` metadata (`isLocal`, `hostname`, `deviceName`) compared against `LocalMachineIdentity` (OS hostname, macOS `scutil` spawned under `goat2_engine_api::spawn_guard::spawn_locked`, Linux `PRETTY_HOSTNAME`).
   - Fail closed on `"remote"`, `isLocal == false`, ambiguous duplicates, generic/loopback machine names (`localhost`, `MacBook Pro`, etc.), contradictory `isLocal: true` + mismatched `hostname`, or unreachable lookups; use lenient optional deserialization so malformed optional fields never empty the host list; race uncached locality lookups with `cancel_rx` so Stop is immediate.
2. **Outside-client `provider.list` (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/provider_list.rs`, `crates/goat2-host-engines/src/providers/mcp_list.rs`):**
   - Resolve `outside_client_for_caller(caller)` before looking up a thread card: outside clients pass `parent_thread_id: None`, `inherited: None`, `runtime_mode: outside_client.runtime_mode_ceiling()`, and `is_plan_mode: false`, while non-outside callers with a missing thread still return `thread_not_found`.
   - Keep `canRunChildTask` semantics aligned with `provider_list_compact` so `compact: true` outside-client listings continue to surface usable providers instead of classifying all providers into `notReady`.
3. **Atomic `goatTurn` lifecycle in `SigninPending` + `AcpSession` (`crates/goat2-engine-acp/src/engine/{signin.rs,session.rs}`):**
   - Consume `SigninPending.goat_turn` once per start; pass `goat_turn_override` into `AcpSession::start_turn_stoppable` so it installs only after acquiring `state.starting` and clears automatically via `StartInFlight::drop` if the start is declined, fails, or is cancelled.
   - Forward pending `goat_turn` on accepted `start_continuation` / `start_continuation_gated` (C4 P2-2 fix) and clear on `set_goat_turn(None)` and all shutdown paths.
4. **Antigravity explicit `modelIds` matching (`packages/goat2-client/src/shared/antigravityQuota.ts`):**
   - Partition Antigravity windows into explicit-`modelIds` scoped windows (matched by `modelIds.includes(model)`, or all when `model === null`) and account-level windows (matched by family with Gemini Argon/Carbon fallback), preserving original window order and zero non-null assertions.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-parity-followups` | `thr_e1468b5f90d4c9462f340a9930493b76` | 4 Aside parity follow-ups (Stage 1 PR, unmerged) | Pre-C4 commit `0c0f437213078640817ae33b46f0dd97dca65806`; final C4-hardened tip recorded on PR (2026-12-30) |

## Cross-Model C4 Pre-PR Review
- Reviewer: `codex` / `anthropic/claude-opus-5-6` (`reasoningEffort: high`, `runtimeMode: full-access`), thread `thr_29139a8e2e6f1ed298ad29f9b0d819a7`, reviewing `0c0f437213078640817ae33b46f0dd97dca65806`.
- Verdict: **`PASS WITH P2/P3`** (0 P0, 0 P1, 2 P2, 6 P3).
- Addressed post-review before opening PR:
  - **P2-1 / P3-1 / P3-2**: rejected generic/loopback machine names, rejected duplicate or hostname-contradicted `isLocal: true`, added lenient optional deserializers for `hostname` and `isLocal`, added unit test coverage in `crates/goat2-aside-acp/src/remote.rs`.
  - **P2-2**: forwarded pending `goatTurn` on accepted `start_continuation` / `start_continuation_gated` in `crates/goat2-engine-acp/src/engine/signin.rs`.
  - **P3-4**: raced uncached `is_host_confirmed_local` with `cancel_rx` in `crates/goat2-aside-acp/src/turn.rs`.
  - **P3-5 / P3-6 notes**: intentionally preserved `canRunChildTask` for outside clients so `provider.list { compact: true }` continues to return ready providers; intentionally kept `_config` parameter on `ExtractedPrompt::for_aside` to avoid touching `server.rs` (PR #7867 overlap guard).

## Verification Proofs (observed fresh after final code edits)
- `scripts/disk-preflight.sh` -> exit 0 (dev-machine-check ok, >=40 GB free).
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-aside-acp -p goat2-engine-acp -p goat2-host-engines -p goat2-host-mcp-dispatch -p goat2-host -- -D warnings` -> exit 0 (0 warnings).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-aside-acp` -> exit 0 (179 passed, 0 failed across unit + 12 integration test binaries).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --test send_gate --test aside_steer` -> exit 0 (16 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines --lib providers::mcp_list` -> exit 0 (4 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp-dispatch --lib provider_list` -> exit 0 (7 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test mcp_aside_thread_bridge` -> exit 0 (25 passed, 0 failed, 3 ignored).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test provider_accounts_mcp` -> exit 0 (9 passed, 0 failed).
- `pnpm --filter @goat2/client typecheck` -> exit 0.
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm --filter @goat2/web exec vitest run src/providers/accounts.test.ts` -> exit 0 (14 passed, 0 failed).
- `pnpm --filter @goat2/client exec vitest run src/shared/antigravityQuota.test.ts` -> exit 0 (5 passed, 0 failed).
- `pnpm check:ratchets` -> exit 0 (0 regressions).
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`ok, 80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified on final HEAD (`0 finding(s)`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.

**NOT RUN:**
- `cargo test --workspace` (scoped to touched crates/integration tests per fast local verification floor; full workspace runs on CI).
- Live Aside `/remote/hosts` network probe and macOS/installed-Aside ignored tests (`listing::the_client_of_the_installed_aside_sends_the_id_back`, `concurrent::a_thousand_turns_*`).
- Full `goat2-host-mcp-dispatch` lib suite outside `provider_list` (11 unrelated pre-existing tests in `goat2-host-mcp-dispatch` failed on the local worktree path sensitive-root check / `force_stop_answers_when_the_engine_never_stops` timing; zero `provider_list` failures).
- Native mobile iOS/Android builds and Playwright UI E2E (no UI or native mobile changes).

## Open Gaps
- P3 follow-up (non-blocking): if Aside's `/remote/hosts` API adds a stable per-machine ID matching local Aside config, replace name-based locality fallback in `crates/goat2-aside-acp/src/remote_locality.rs` with stable ID comparison.
- P3 follow-up (non-blocking): add a dedicated continuation-steer integration test for `SigninPending`, and optionally reject resuming a legacy session previously bound to a remote host when `host: "local"` is configured once PR #7867 lands on `server.rs`.

---

# Aside Parity Follow-ups — Round 2 (Post-Train #14)

## Goal
Resolve the 3 remaining polish items recorded by Aside parity review on PR #7915 on top of `origin/goat2` (`204e1710d3f`, post-Train #14), each proven RED -> GREEN, with zero overlap with open PR #7867, zero `goat2-host-core/src` or native mobile edits, and all `#7884` bloat ratchets strictly `<= origin/goat2`, delivered as an unmerged Stage 1 PR (`feat/aside-parity-followups-2`).

## Decisions & Fixes
1. **P2 — One-time diagnostic notice & structured warning log on generic machine name (`crates/goat2-aside-acp/src/{remote_locality.rs,remote.rs,prompt.rs,turn.rs}`):**
   - Added `HostLocality::{ConfirmedLocal, OmittedGenericMachineName, Unconfirmed}` and `ExtractedPrompt::has_goat_turn()`.
   - Normalizes macOS NBSP (`\u{a0}`) and hyphen/space variants (`MacBook-Pro.local` <-> `MacBook Pro`). Classifies `OmittedGenericMachineName` only when local identity is complete with no unique local name (`local.names.is_empty()`), the host is not explicitly remote, and neither `hostname` nor `deviceName` is non-generic.
   - Emits a one-time (`AtomicBool` on `RemoteControlClient`) non-identifying ACP `sessionUpdate: "notice"` (`severity: "warning"`) and structured stderr JSON warning log explaining why `goatTurn` was omitted and how to fix it in System Settings (then start a new thread or restart GOAT), never leaking raw `goatTurn` values or machine identifiers.
2. **P3-1 — Bounded retry TTL for incomplete `scutil` local identity (`crates/goat2-aside-acp/src/{remote_locality.rs,remote.rs}`):**
   - Replaced permanent `OnceLock<LocalMachineIdentity>` with `LocalIdentityCache` (`INCOMPLETE_IDENTITY_RETRY_TTL = 5s`, probed outside the mutex) distinguishing `ScutilProbe::{Value, NotSet, TransientFailure}` while keeping the single `Command::new("/usr/sbin/scutil")` site registered in `crates/goat2-host/tests/vault_fence_starts.rs`.
   - Replaced `RemoteControlClient::host_locality` `HashMap<String, bool>` with `CachedHostLocality { hosts, results, identity_complete }`, reclassifying current cached hosts in place on subsequent turns until complete, and freezing once complete.
   - In `discover_host_id`, when `host: "local"` fails with an incomplete identity, runs one bounded TTL-bypassing async re-probe before failing with a distinct computer-name lookup error so a single transient `scutil` timeout does not poison `resolve_catalog` with CLI fallback.
3. **P3-2 — Fail closed for explicit `host: "local"` (`crates/goat2-aside-acp/src/{remote_locality.rs,remote.rs}`):**
   - `resolve_local_host_id` no longer falls back to `online.first()`. It preserves confirmed-local resolution (`isLocal == true`, `id == "local"` including matching generic hostnames, or unique local name match) and fails closed with `HOST_DISABLED`, `HOST_OFFLINE`, `NO_ONLINE_HOST`, or actionable `HOST_FORBIDDEN` for remote (`isLocal == false`), non-local, or unconfirmed hosts.
   - Accepted limit (C4 P3-4): previously persisted sessions already bound to a remote host in `server.rs` keep their existing binding until `server.rs` is unlocked after PR #7867 (`goatTurn` remains withheld).

## Cross-Model C4 Pre-PR Review (Round 2)
- Reviewer: `codex` / `anthropic/claude-opus-5-6` (`reasoningEffort: high`, `runtimeMode: full-access`), thread `thr_74d024aafe2958df4bd23cdf96b858c6`, reviewing `d0c4cc3ab9dc6284edea0c1cb313ae89a2565d49`.
- Verdict: **`PASS WITH P2/P3`** (0 P0, 0 P1, 2 P2, 5 P3).
- Addressed post-review before opening PR:
  - **P2-1**: Added one-shot TTL-bypass re-probe in `discover_host_id` + distinct incomplete-name error + `probe_catalog` recovery test.
  - **P2-2**: Preserved `ConfirmedLocal` when `isLocal: true` / `id: "local"` carries a matching generic `hostname`.
  - **P3-1 / P3-2 / P3-3 / P3-5**: Tightened `host_matches_generic_local_name` (`local.names.is_empty()` and no non-generic `deviceName`), added start-new-thread/restart guidance to notice/stderr/error, reclassified current `cache.hosts` in place to prevent stale host-list overwrites, and updated this devlog.

## Verification Proofs (Round 2, fresh on final HEAD)
- `scripts/disk-preflight.sh` -> exit 0.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-aside-acp -- -D warnings` -> exit 0.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-aside-acp` -> exit 0 (unit + all integration suites green).
- `pnpm check:ratchets` -> exit 0 (`test-files-total`, `test-lines-total`, `comment-lines-total` all `<= origin/goat2`).
- `python3 scripts/check-layers.py --manifests` -> exit 0 (0 violations).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (0 findings).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.

**NOT RUN (Round 2):**
- `cargo test --workspace` (scoped to `goat2-aside-acp`; full workspace runs on CI).
- Live Aside `/remote/hosts` network probe, Linux/Windows builds, and ignored installed-Aside tests.
- Native mobile iOS/Android builds and Playwright UI E2E (`no UI change`).
