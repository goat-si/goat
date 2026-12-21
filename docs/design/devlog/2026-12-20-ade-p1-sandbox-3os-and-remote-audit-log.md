# ADE P1: 3-OS Sandbox Hardening & Owner-Only Remote Invocation Audit Log

## Goal
Deliver two P1 security hardening upgrades on `goat2`:
1. **`crates/goat2-sandbox/` 3-OS Hardening:**
   - **Linux (`bwrap.rs` + `bwrap_fd_bind.rs` + `bwrap_exec.rs`):** Pass raw `OsString` arguments end-to-end to `bwrap` (eliminating `to_string_lossy()` on mount paths), add `--bind-fd` / `--ro-bind-fd` FD-pinned mount support with component-walked `openat(..., O_NOFOLLOW)` descriptors and pre/post ancestor `(dev, ino)` swap verification, and fall back safely to `--bind` / `--ro-bind` when `bwrap` lacks `--bind-fd`.
   - **macOS (`macos.rs`):** Emit explicit `(deny file-link)` and `(deny file-clone)` Seatbelt rules scoped so hardlink/APFS clone escapes out of writable paths (and any links/clones touching masked credential paths) are blocked while normal operations inside allowed writable subpaths remain intact.
   - **Windows (`windows.rs` + `windows_wfp.rs`):** Wire AppContainer-scoped (`FWPM_CONDITION_ALE_PACKAGE_ID`) dynamic WFP egress filter policy/helpers (`FWPM_SESSION_FLAG_DYNAMIC`) with fail-closed enforcement vs clean non-elevated degradation while preserving explicit GOAT host loopback IPC ports.
2. **Owner-Only Remote Invocation Audit Log (`0600`, metadata-allowlist redaction, `4 MiB x 5` rotation):**
   - Self-contained Layer 1 module (`crates/goat2-host-kit/src/remote_audit.rs`) recording incoming remote RPC, peer MCP proxy, Remote MCP, and thread-dispatch calls to `<data_dir>/audit/remote-calls.jsonl` with `0o700` dir / `0o600` files (owner-only DACL on Windows), `4 MiB x 5` atomic size-based rotation, symlink/reparse-point fail-closed checks, and a strict source-level metadata allowlist (never logging prompts, file contents, secrets, env vars, or raw args) with `+0` lines in `crates/goat2-host/src/`.

## Baseline & Audit Evidence
- Initial checkout baseline: `a83b2e181117288789f6011d8406360c98ea633a` (2026-12-20); cleanly rebased onto `origin/goat2` `6e85c1d0358` (`fix: delete idle bot tasks with approval and unblock failed workspace retries (#5917)`).
- **Pre-Build Independent A-Gate (`thr_90664f69f1390244c558c20c23ff3033`):** Identified 2 P0 and 6 P1 items, all incorporated before Phase C:
  - Direct `ImmutableSafetyGate` enforcement in `crates/goat2-sandbox/src/linux/bwrap.rs` plus raw-byte Unix path normalization/canonicalization/write-root checks (`crates/goat2-sandbox/src/unix_paths_raw.rs`) and explicit Windows UTF-8 path guards in `crates/goat2-sandbox/src/windows.rs`.
  - Component-by-component `openat(..., O_PATH|O_CLOEXEC|O_NOFOLLOW)` with per-hop `fstat` and Linux `/proc/self/fd` verification + zero-spawn chunked `bwrap` probe (`crates/goat2-sandbox/src/linux/bwrap_fd_bind.rs`).
  - Mandatory `FWPM_CONDITION_ALE_PACKAGE_ID` scoping on every WFP rule, single dedicated dynamic sublayer, strict `NetworkPolicy::Deny` (zero blanket loopback permits), exact `127.0.0.1:<port>` / `::1:<port>` permits for `ProxyOnly`, honest `fallback_enforced` reporting, and `ERROR_ACCESS_DENIED` (`5`) / `FWP_E_ACCESS_DENIED` (`0x8032_0001`) classification (`crates/goat2-sandbox/src/windows_wfp.rs`).
  - Pre-create/pre-rewrite/pre-rotate symlink & reparse-point fail-closed checks in `crates/goat2-host-kit/src/remote_audit.rs`, HTTP 200 Remote MCP policy-denial classification (`crates/goat2-host-mcp/src/mcp/remote_mcp_policy.rs`), single-audit of `FleetHub` (`crates/goat2-host-ws/src/ws/peer/rpc.rs` + `crates/goat2-host-core/src/mcp/remote_dispatch/peer_entry.rs`), and `.goat2*/audit` credential-catalog masking (`crates/goat2-sandbox/src/credentials.rs`).
- **Post-Build Independent C-Gate Round 1 (`thr_c8f60b5e27b7fe462d1fb022381b2495`):** Caught 3 P1 items + 1 P2 hardening note, all resolved:
  - Gated `validate_resolved_write_os_path` to `#[cfg(target_os = "linux")]` (`crates/goat2-sandbox/src/unix_paths_raw.rs`, `crates/goat2-sandbox/src/unix_paths.rs`) to avoid `dead_code` on macOS.
  - Split non-UTF-8 `bwrap` filesystem test (`#[cfg(target_os = "linux")]`) from pure in-memory non-UTF-8 planning test (`#[cfg(unix)]`) in `crates/goat2-sandbox/src/linux/bwrap_tests.rs` so macOS APFS (`EILSEQ`) tests stay green.
  - Enforced `StrictFailClosed` whenever `NetworkPolicy::Deny` supplies non-empty `loopback_ipc_ports` (since `CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER` requires WFP) and added `apply_windows_wfp_egress_plan` SID-match + permit-mode runtime invariants (`crates/goat2-sandbox/src/windows_wfp.rs`, `crates/goat2-sandbox/src/windows_tests.rs`).
  - Strengthened `ensure_private_or_absent_regular_file` in `crates/goat2-host-kit/src/remote_audit.rs` to call `reject_unsafe_file_metadata` on the opened handle.

## Decisions
- Placed `remote_audit` in Layer 1 (`crates/goat2-host-kit/src/remote_audit.rs`) and exhaustive `PeerRpcBody` metadata extraction in Layer 1 (`crates/goat2-host-peer/src/audit.rs`) to keep `crates/goat2-host/src/` at `+0` lines and `crates/goat2-host-core/src/` net negative (`host-core-src-lines` within ceiling with zero ratchet raises).
- Used zero-spawn 64 KiB chunked binary scanning in `probe_bwrap_bind_fd_support` so `goat2-sandbox` stays compliant with `unlocked-spawns-and-pipes` and safe under strict `RLIMIT_AS` / execute-only setuid `bwrap`.
- Extracted `crates/goat2-host-mcp/src/mcp/remote_mcp_policy_tests.rs` and added `crates/goat2-sandbox/src/macos_hardening_tests.rs` to keep all production files comfortably under the 1,000-line ratchet.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ade-sandbox-3os-and-remote-audit-log` | `thr_248f993bf3eff38c38051c8450d027ef` | `goat2-sandbox` 3-OS hardening + owner-only remote invocation audit log | rebased on `origin/goat2` `6e85c1d0358` (2026-12-20) |

## Verification Proofs
Observed on current branch head (Linux x86_64):
- `cargo fmt --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 76 crates, 0 without a layer, 0 layer violations`.
- `cargo clippy --locked -p goat2-sandbox -p goat2-host-kit -p goat2-host-peer -p goat2-host-ports -p goat2-host-mcp -p goat2-host-core -p goat2-host-ws --all-targets -- -D warnings` -> exit 0 (0 warnings).
- `TMPDIR=/tmp cargo test --locked -p goat2-sandbox --lib` -> 71 passed, 0 failed.
- `TMPDIR=/tmp cargo test --locked -p goat2-sandbox --bin goat2-sandbox-exec` -> 2 passed, 0 failed.
- `cargo test --locked -p goat2-host-kit remote_audit` -> 4 passed, 0 failed.
- `cargo test --locked -p goat2-host-peer audit` -> 1 passed, 0 failed.
- `cargo test --locked -p goat2-host-mcp remote_mcp_policy` -> 7 passed, 0 failed.
- `cargo test --locked -p goat2-host-ws fleet_hub_requires_negotiation` -> 1 passed, 0 failed (observed pre-C-Gate-fix; ws files unchanged since).
- `pnpm check:ratchets` -> exit 0 (0 regressions; re-verified on final head).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.

NOT RUN:
- Native macOS `sandbox_init` execution tests (`aarch64-apple-darwin` CI runner owns live Seatbelt enforcement tests).
- Native Windows `x86_64-pc-windows-msvc` compilation, `apply_windows_wfp_egress_plan`, and owner-only DACL tests (Windows CI runner owns live WFP/DACL tests).
- Live `bwrap --bind-fd` kernel execution (host lacks `/usr/bin/bwrap`; unit tests verify `open_pinned_mount_fd`, ancestor `(dev, ino)` swap detection, raw `OsString` args, and probe/fallback behavior).
- Full-workspace cargo test sweep (owned by remote PR CI per owner directive).

## Open Gaps
- Remote PR CI cross-platform verification on macOS (`aarch64-apple-darwin`) and Windows (`x86_64-pc-windows-msvc`).
