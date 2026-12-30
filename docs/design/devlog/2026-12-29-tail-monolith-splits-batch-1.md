# Tail Monolith Splits Batch 1

## Goal
Decompose 6 remaining `>1,000L` production Rust files (6,264 total lines at `4bc33b8cce2`) into cohesive `<=1,000L` submodules and eliminate intra-module duplication while preserving 100% of external imports/re-exports, allowlist pins, and security/transport/policy/scanner invariants.

## Baseline & Audit Evidence
- Baseline commit: `4bc33b8cce2`, rebased cleanly onto `origin/goat2` `52ab93e2ca1` (zero file overlap).
- Baseline line counts (observed):
  - `crates/goat2-host-engines/src/providers/usage_ledger/provider_scanners.rs`: 1,108 lines
  - `crates/goat2-host/src/pen_service.rs`: 1,058 lines
  - `crates/goat2-host-device/src/device/toolchain.rs`: 1,055 lines
  - `crates/goat2-mobile-transport/src/svc/tunnel_v2.rs`: 1,038 lines
  - `crates/goat2-host-assets/src/assets/host_media.rs`: 1,003 lines
  - `crates/goat2-host-ws/src/ws/phone_policy.rs`: 1,002 lines
- Allowlist audit (observed):
  - `crates/goat2-host/tests/vault_fence_starts.rs`: pins `Command::new(target)` (count 1) + `fenced_start::` in `crates/goat2-host-device/src/device/toolchain.rs`.
  - `scripts/lib/os-side-effect-allowlist.ts`: pins 2 `"xcrun"` PATH lookups (`OS-DEVTOOLS`) in `crates/goat2-host-device/src/device/toolchain.rs`.
  - Both pinned items remain in `crates/goat2-host-device/src/device/toolchain.rs`.

## Decisions
1. **`usage_ledger/provider_scanners`**: Split into `provider_scanners/{antigravity,grok,opencode,pi_muse}.rs` with shared context/cost/timestamp/usage-object helpers (`resolve_session_and_model`, `first_usage_object`, `first_cost_usd`, `first_timestamp`) in `provider_scanners.rs` and `read_camel_or_snake_tokens` in `grok.rs`.
2. **`pen_service`**: Split into `pen_service/{supervisor,raft,session}.rs` alongside existing `support.rs` and `tests.rs`; deduplicated Raft registration spawning (`spawn_raft_registration`) and reconnect backoff scheduling (`schedule_raft_reconnect`), and stayed under the `8,000L` `goat2-host-src-lines` ratchet.
3. **`device/toolchain`**: Split into `toolchain/{paths,install,path_lookup}.rs` with its tests inline in `toolchain.rs`, extracting `collect_installed_versions` and `install_failed` while keeping `run_installer_command` (`Command::new` + `fenced_start::`) and `platform_availability` / `diagnose_local_host` (`"xcrun"` lookups) in `toolchain.rs`.
4. **`svc/tunnel_v2`**: Split into `tunnel_v2/{types,sock,stream}.rs` alongside existing `{conn,link,stale_tests}.rs`; deduplicated relay unsupported marking in `TunnelSock::fail_unsupported`.
5. **`assets/host_media`**: Split into `host_media/{verify,open}.rs` with its tests inline in `host_media.rs`; deduplicated network-path root containment into `is_network_path_within_root` while keeping pre-canonicalize sensitive/internal checks, magic-byte/SVG checks, and `(dev, ino)` / Windows handle pinning intact.
6. **`ws/phone_policy`**: Split into `phone_policy/{settings,projects_and_vcs}.rs` using `#[path = "phone_policy/*.rs"]` (matching `ws/phone.rs`'s `#[path = "phone_policy.rs"]` module layout), keeping `phone_frame_policy` exhaustive with zero wildcard arm on `ClientFrame` and `update_settings_policy` exhaustive with zero `..` on `ClientFrame::UpdateSettings`.

7. **Merge with `origin/goat2` `d0a376bfad3` (2026-12-31)**: #8020 had already moved the policy types and grant checks into `phone_policy_rules.rs` beside the Vault rules, so that file is kept unchanged and this branch's duplicate `phone_policy/grants.rs` is deleted. The other five files had no changes on `goat2` since the branch base. The review below covers the code before this merge.

## Independent C4 Review
- Thread `thr_79059fa20b40c05fa5833492cec6db12` (`antigravity-2`, `gemini-4-hydrogen`, `thought_level: high`, `full-access`) reviewed `55c840c8f38f` (`origin/goat2..HEAD`): **Verdict `APPROVE`**, 0 P0/P1/P2 findings.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `feat/tail-monolith-splits-batch-1` | `thr_ffb91103c56351d3d67f49c4eedd180b` | 6 monolith splits + devlog | final amended commit on `52ab93e2ca1` |

## Verification Proofs
- Run on exact final head after devlog update (see command list in PR body):
  - `scripts/disk-preflight.sh`
  - `cargo fmt --all -- --check`
  - `python3 scripts/check-layers.py --manifests`
  - `pnpm check:ratchets`
  - `node scripts/check-discipline.ts origin/goat2 HEAD`
  - `cargo clippy --locked --all-targets -p goat2-host-engines -p goat2-host-device -p goat2-mobile-transport -p goat2-host-assets -p goat2-host-ws -p goat2-host -- -D warnings`
  - `cargo test --locked -p goat2-host --test vault_fence_starts`
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines -p goat2-host-device -p goat2-mobile-transport -p goat2-host-assets -p goat2-host-ws`
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --lib pen_service`
  - `NOT RUN:` full workspace test suite (`cargo test --workspace`), Windows/macOS builds (Linux host).

## Open Gaps
- Pre-existing unrelated failure in `goat2-mobile-transport` integration test `svc_l2cd_go_interop::committed_rust_vectors_are_what_the_core_emits` (stale `rust_vectors.json` for `outbox`/`sleep`).
- Stage 1 Batch/Train policy: push `feat/tail-monolith-splits-batch-1` and open PR against `goat2` (do not direct-merge).
