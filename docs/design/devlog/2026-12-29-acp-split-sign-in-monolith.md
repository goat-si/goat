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
  1. `SignInFlows::cancel` (`sign_in.rs:1319-1338`) and `SignInFlows::end` (`sign_in.rs:1341-1353`) repeat the exact task abort, terminal kill, and cancelled state emission sequence; `cancel` (`sign_in.rs:1321-1326`) and `FlowHandle::finish` (`sign_in.rs:1641-1647`) both repeat `get` + `remove().expect("checked")`.
  2. Four sites (`respond` for Credentials at `:1185-1192`, `complete` at `:1298-1305`, `FlowHandle::verifying` at `:1463-1470`, `FlowHandle::verifying_with` at `:1624-1632`) repeat `ProviderAuthPhase::Verifying` state construction.
  3. `FlowHandle::ask_credentials_with` (`:1495-1523`) and `FlowHandle::ask_code` (`:1595-1620`) repeat the `oneshot::channel` + `publish` + `Waiting::Credentials` + `rx.await` scaffolding.
  4. `#[cfg(unix)] mod pty` and `#[cfg(windows)] mod pty` both wrap `Typed` and repeat `remember_typed`, `masked`, and `nothing_typed` forwarding methods.

## Decisions
- Keep `crates/goat2-engine-acp/src/sign_in.rs` as the module root holding re-exports, public timeout constants, and `#[cfg(unix)] mod pty` (satisfying both `vault_fence_starts.rs` and `PRE_EXEC_ALLOWLIST` without touching files outside write scope).
- Split remaining responsibilities into cohesive submodules under `crates/goat2-engine-acp/src/sign_in/`:
  - `redaction.rs` (278L): `Secrets` (`pub(super)`), `MIN_REDACTED_CHARS`, `redact`, `inherited_secrets` (`pub(super)`), `stderr_sign_in_url`, `sign_in_prompt` (`pub(super)`), `device_code`, `error_text`, `failure_detail`, percent/echo helpers.
  - `run.rs` (246L): `SignInAction`, `SignInOutcome`, `SignInRun`, stderr link watcher.
  - `operations.rs` (249L): `provider_auth_methods`, `run_on_agent`, `discover_methods`, `discover_program`, `sign_out`, `settable_credential_name`, `credential_names`, `sign_in`.
  - `terminal.rs` (302L, `#[cfg(any(unix, windows))]`): `LoginTerminal` (wrapping platform `pty::Terminal` + `Typed` once), `run_terminal_sign_in`, `pty_sign_in_url`, `append_terminal_output`.
  - `pty_windows.rs` (77L, `#[cfg(windows)]`): Windows ConPTY `Terminal` + `Reader`.
  - `flow.rs` (744L): `SignInFlows`, `FlowHandle`, `Flow`, `Waiting`, deduplicated `take_flow` (removing 2 production `.expect("checked")` calls), `Flow::abort_cancelled`, `verifying_state` (pure builder preserving `flow.waiting` in `complete`), and `FlowHandle::await_credentials`. Also added missing `#[cfg(any(unix, windows))]` gate around `Waiting::Terminal` kill in `FlowHandle::finish`.
  - `tests.rs` (479L, `#[cfg(test)]`): all 11 original unit tests plus 2 new async tests covering `ask_code` redaction and `cancel`/`end` flow cleanup.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-split-sign-in-monolith` | ACP sign-in split lane | `crates/goat2-engine-acp/src/sign_in.rs`, `crates/goat2-engine-acp/src/sign_in/*`, devlog | Pre-review working tree on `4bc33b8c` (2026-12-29) |

## Verification Proofs
- Observed now: `wc -l crates/goat2-engine-acp/src/sign_in.rs crates/goat2-engine-acp/src/sign_in/*.rs` -> `sign_in.rs` 312L, `flow.rs` 744L, `operations.rs` 249L, `pty_windows.rs` 77L, `redaction.rs` 278L, `run.rs` 246L, `terminal.rs` 302L, `tests.rs` 479L (every production file <= 744L).
- Observed now: `cargo fmt --all -- --check` -> pass (exit 0).
- Observed now: `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings` -> pass (exit 0, 0 warnings).
- Observed now: `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp` -> pass (exit 0; 985 unit tests + all integration tests + `vault_fence` test green; 0 failed).
- Observed now: `pnpm check:ratchets` -> pass (exit 0; `rust-file-lines-over-1000` dropped `117/118` -> `116/118`; `rust-production-unwrap-expect` dropped `1222/1610` -> `1220/1610`; `production-pre-exec` `0/0`; `unlocked-spawns-and-pipes` `0/0`).
- Observed now: `python3 scripts/check-layers.py --manifests` -> `ok, 80 crates, 0 without a layer, 0 layer violations`.
- Observed now: `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- Observed now: `rg -n "Command::new\(|posix_spawnp?\(|pre_exec\(|vault_fence::" crates/goat2-engine-acp/src/sign_in.rs crates/goat2-engine-acp/src/sign_in/` -> only `sign_in.rs` matches (1 `vault_fence::`, 1 `Command::new(`, 1 `pre_exec(`; 0 in `sign_in/*`).
- NOT RUN: Windows target compilation (`pty_windows.rs` is `#[cfg(windows)]` and audited manually against `goat2-engine-api/src/conpty.rs`); `cargo test -p goat2-host --test vault_fence_starts` (sandbox lacks `libssl-dev` for `goat2-host`; regex & file-path invariants verified statically against `crates/goat2-host/tests/vault_fence_starts.rs`).

## Open Gaps
- Commit changes, run `node scripts/check-discipline.ts origin/goat2 HEAD`, complete cross-model C4 review (Codex `anthropic/claude-opus-5-6` high), resolve any P0/P1 findings, and push/open PR (or produce verified git bundle on 403).
