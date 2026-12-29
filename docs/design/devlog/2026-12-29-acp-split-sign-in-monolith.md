# ACP `sign_in.rs` Monolith Decomposition

## Goal
Decompose `crates/goat2-engine-acp/src/sign_in.rs` (2,512 lines at baseline `4bc33b8c`) into cohesive submodules well under 1,000 lines each under `crates/goat2-engine-acp/src/sign_in/`, eliminate intra-file copy-paste duplication without altering any auth or C4 security invariant, clear 1 file from `rust-file-lines-over-1000`, and keep 100% of external `crate::sign_in::*` signatures and allowlists intact.

## Baseline & Audit Evidence
- Baseline commit: `4bc33b8c` (`origin/goat2`, 2026-12-29).
- Observed now: `wc -l crates/goat2-engine-acp/src/sign_in.rs` -> `2512`.
- Observed now: `scripts/disk-preflight.sh` -> `247 GB free` (disk ok; `dev-machine-check` reports missing kache/rustc-wrapper/libssl-dev on the sandbox host, left untouched per owner-only toolchain/global-config rules).
- Observed now: `python3 scripts/check-layers.py --manifests` -> `ok, 80 crates, 0 without a layer, 0 layer violations`.
- Observed now (audit of repo allowlists pinning exact file paths):
  - `crates/goat2-host/tests/vault_fence_starts.rs:63` pins `("goat2-engine-acp/src/sign_in.rs", 1, Asks)`: `crates/goat2-engine-acp/src/sign_in.rs` MUST remain the module root (not `sign_in/mod.rs`) and MUST retain the single `Command::new(` + `vault_fence::refuse_unasked()?` call, with zero `Command::new(` calls in sibling `sign_in/*.rs` files.
  - `scripts/lib/ratchet-source.ts:654` (`PRE_EXEC_ALLOWLIST`) pins `"crates/goat2-engine-acp/src/sign_in.rs"` with `maxMatches: 1` (checked by `staleAllowlistFindings`, so moving `pre_exec(` out of `sign_in.rs` would fail ratchets unless the allowlist were edited, which is out of scope).
  - `scripts/lib/ratchet-source.ts` (`unlockedSpawnSites`) requires `libc::openpty` inside `spawn_guard::create_locked` and `command.spawn()` inside `spawn_guard::spawn_locked`.
- Observed now (intra-file duplication inventory in `crates/goat2-engine-acp/src/sign_in.rs` at `4bc33b8c`):
  1. `SignInFlows::cancel` (`sign_in.rs:1299-1321`) and `SignInFlows::end` (`sign_in.rs:1324-1336`) repeat the exact task abort, terminal kill, and cancelled state emission sequence; `cancel` (`:1309`) and `FlowHandle::finish` (`:1712-1721`) both repeat `get` + `remove().expect("checked")`.
  2. Four sites (`respond` for Credentials at `:1186`, `complete` at `:1286`, `FlowHandle::verifying` at `:1450-1465`, `FlowHandle::verifying_with` at `:1697-1707`) repeat `ProviderAuthPhase::Verifying` state construction.
  3. `FlowHandle::ask_credentials_with` (`:1515`) and `FlowHandle::ask_code` (`:1659`) repeat the `oneshot::channel` + `publish` + `Waiting::Credentials` + `rx.await` scaffolding.
  4. `#[cfg(unix)] mod pty` and `#[cfg(windows)] mod pty` both wrap `Typed` and repeat `remember_typed`, `masked`, and `nothing_typed` forwarding methods.

## Decisions
- Keep `crates/goat2-engine-acp/src/sign_in.rs` as the module root holding re-exports, public timeout constants, and `#[cfg(unix)] mod pty` (satisfying both `vault_fence_starts.rs` and `PRE_EXEC_ALLOWLIST` without touching files outside write scope).
- Split remaining responsibilities into cohesive submodules under `crates/goat2-engine-acp/src/sign_in/`:
  - `redaction.rs` (278L): `Secrets` (`pub(super)`), `MIN_REDACTED_CHARS`, `redact`, `inherited_secrets` (`pub(super)`), `stderr_sign_in_url`, `sign_in_prompt` (`pub(super)`), `device_code`, `error_text`, `failure_detail`, percent/echo helpers.
  - `run.rs` (246L): `SignInAction`, `SignInOutcome`, `SignInRun`, stderr link watcher.
  - `operations.rs` (249L): `provider_auth_methods`, `run_on_agent`, `discover_methods`, `discover_program`, `sign_out`, `settable_credential_name`, `credential_names`, `sign_in`.
  - `terminal.rs` (302L, `#[cfg(any(unix, windows))]`): `LoginTerminal` (wrapping platform `pty::Terminal` + `Typed` once), `run_terminal_sign_in`, `pty_sign_in_url`, `append_terminal_output`.
  - `pty_windows.rs` (77L, `#[cfg(windows)]`): Windows ConPTY `Terminal` + `Reader`.
  - `flow.rs` (747L): `SignInFlows`, `FlowHandle`, `Flow`, `Waiting`, deduplicated `take_flow` (removing 2 production `.expect("checked")` calls), `Flow::abort_cancelled`, `verifying_state` (pure builder preserving `flow.waiting` in `complete`), and `FlowHandle::await_credentials`. Also added missing `#[cfg(any(unix, windows))]` gate around `Waiting::Terminal` kill in `FlowHandle::finish`.
  - `tests.rs` (479L, `#[cfg(test)]`): all 13 original unit tests plus 2 new async tests (15 total) covering `ask_code` redaction and `cancel`/`end` flow cleanup.
- Cross-Model C4 Review Round 1 (Codex `anthropic/claude-opus-5-6` `high` on `51f26a1d`): **0 P0, 0 P1, 1 P2, 2 P3; READY.**
  - Fixed P2 (`SignInFlows::end` in `sign_in/flow.rs`): bound `let flow = self.lock().remove(instance_id);` before `if let Some(flow) = flow` so Rust 2024 `if let` drop order does not hold the flow-map `MutexGuard` across `abort_cancelled()` / `terminal.kill()` / `Drop`.
  - Fixed P3 (devlog): corrected original test count (13 -> 15) and exact baseline line numbers from `4bc33b8c`.
  - Deferred P3 (`docs/PROVENANCE.md:1356-1358, :2659` path pointers): intentionally not modified to honor strict lane write scope (`sign_in.rs`, `sign_in/*`, and devlog only).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-split-sign-in-monolith` | ACP sign-in split lane | `crates/goat2-engine-acp/src/sign_in.rs`, `crates/goat2-engine-acp/src/sign_in/*`, devlog | `51f26a1d` (Round 1 reviewed) + P2/P3 fix commit (2026-12-29) |

## Verification Proofs
- Observed now (post-P2 fix): `wc -l crates/goat2-engine-acp/src/sign_in.rs crates/goat2-engine-acp/src/sign_in/*.rs` -> `sign_in.rs` 312L, `flow.rs` 747L, `operations.rs` 249L, `pty_windows.rs` 77L, `redaction.rs` 278L, `run.rs` 246L, `terminal.rs` 302L, `tests.rs` 479L (every production file <= 747L).
- Observed now (post-P2 fix): `cargo fmt --all -- --check` -> pass (exit 0).
- Observed now (post-P2 fix): `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings` -> pass (exit 0, 0 warnings).
- Observed now (post-P2 fix): `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp` -> pass (exit 0; 985 unit tests + all integration tests + `vault_fence` test green, 0 failures).
- Observed now (post-P2 fix): `python3 scripts/check-layers.py --manifests` -> `ok, 80 crates, 0 without a layer, 0 layer violations`.
- Observed now (post-P2 fix): `pnpm check:ratchets` -> pass (exit 0; `rust-file-lines-over-1000` `116/118`, `rust-production-unwrap-expect` `1220/1610`, `production-pre-exec` `0/0`, `unlocked-spawns-and-pipes` `0/0`).
- Observed now: `rg -n "Command::new\(|posix_spawnp?\(|pre_exec\(|vault_fence::" crates/goat2-engine-acp/src/sign_in.rs crates/goat2-engine-acp/src/sign_in/` -> only `sign_in.rs` matches (1 `vault_fence::`, 1 `Command::new(`, 1 `pre_exec(`; 0 in `sign_in/*`).
- Observed now (post-P2 fix): `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- NOT RUN: Windows target compilation (`pty_windows.rs` is `#[cfg(windows)]` and audited manually against `goat2-engine-api/src/conpty.rs`; CI Windows check will verify on PR); `cargo test -p goat2-host --test vault_fence_starts` (sandbox lacks `libssl-dev` for `goat2-host`; regex & file-path invariants verified statically against `crates/goat2-host/tests/vault_fence_starts.rs`).

## Open Gaps
- P3 follow-up (outside write scope): update `docs/PROVENANCE.md:1356-1358` and `:2659` to reference the new `sign_in/*.rs` submodules in a subsequent docs/provenance pass.
