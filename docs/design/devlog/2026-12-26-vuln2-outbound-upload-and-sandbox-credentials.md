# VULN-2: Outbound Upload Guard & Sandbox Credentials Hardening

## Goal
Close two independently verified security findings (Work Class C4) in outbound upload inspection and ordinary sandbox credential masking without introducing new third-party dependencies:

1. **P0 — Pen identity keys & GOAT auth stores:** Prevent exfiltration of `pen/` (`pen/identity.json` raw `signSeed`/`noisePriv` keys, `entitlement.token`, `offers.json`, `ssh/`, etc.), `mesh/` (`phones.json`, `offline-trust.sqlite*`, `secret-burn.sqlite*`, etc.), `provider-homes/`, `claude-home/`, `forge-credentials/`, `mcp-keys/`, `owh-secrets/`, `cache/mcp-lazy/{key,mcp-events.jsonl}`, `client-tokens.json`, `provider-secrets.json`, and related GOAT data-folder stores across outbound upload surfaces (`crates/goat2-host-secrets/`) and ordinary sandbox masks (`crates/goat2-sandbox/src/credentials.rs`), plus block `signSeed`/`noisePriv` key material by content without triggering false positives on benign code/diffs.
2. **P1 — Non-ZIP compressed upload bypass:** Eliminate raw-text fallback on compressed non-ZIP payloads by inspecting RFC 1952 multi-member GZIP streams and POSIX ustar/PAX/GNU/v7 TAR archives with strict bomb caps (reusing existing `flate2` with zero new dependencies), failing closed on uninspectable compressed formats (`.bz2`, `.xz`, `.zst`, `.7z`, `.lz4`, `.rar`, `.lz`, `.lzma`, `.br`) by both magic bytes and filename/member extensions, and closing ZIP/APK/compiled-binary polyglot boundaries.

## Baseline & Audit Evidence
- **Baseline commit:** `22a04d5533` (`origin/goat2`, 2026-12-26).
- **Pre-fix code findings (observed now):**
  - `crates/goat2-pen-store/src/identity.rs:14-22,45-72,130-138` persists raw 32-byte Ed25519 signing seed and Noise static private key as base64url JSON fields `signSeed` and `noisePriv` in `pen/identity.json`.
  - `crates/goat2-host-secrets/src/outbound_upload_guard.rs:111-173,225-321,446-456` (at `22a04d5533`) omitted `pen`, `mesh`, `provider-homes`, `claude-home`, `forge-credentials`, `mcp-keys`, `owh-secrets`, `cache/mcp-lazy`, `client-tokens.json`, custom data-folder detection, and `signSeed`/`noisePriv` content rules; `normalized_segments` dropped `..` without popping (breaking `windows(2)` checks) and truncated Windows drive-relative paths (`C:.env`).
  - `crates/goat2-host-secrets/src/outbound_upload_guard.rs:597-604,632-681` and `crates/goat2-host-secrets/src/outbound_upload_archive.rs:689-742` (at `22a04d5533`) only inspected ZIP containers, scanning `.gz`, `.tar.gz`, `.tgz`, `.bz2`, `.xz`, `.zst`, `.7z` as raw bytes; ZIP prefix/trailing/gaps and compiled-binary gaps/trailing did not recurse into compressed/archive inspection.
  - `crates/goat2-sandbox/src/credentials.rs:31-165` (at `22a04d5533`) masked only `secrets`, `secret-files`, `auth`, `tokens`, `state`, `providers`, `keys`, `audit`, `host.json`, and `secrets/mcp-oauth.sealed`, omitting `pen`, `mesh`, `forge-credentials`, `mcp-keys`, `claude-home`, `provider-homes`, `owh-secrets`, `chrome-bridge`, `cloud`, `run`, `cache/mcp-lazy`, `client-tokens.json`, `provider-secrets.json`, `bot-api.json`, `managed-secrets.json`, `push-seal.json`, and SQLite stores.
- **Phase P read-only research (4 parallel leaves, 2026-12-26):**
  - Audited all 6 `outbound_upload_guard` caller surfaces (`goat2-host-mcp`, `slack`, `slack_native`, `channel_tools`, `discord`, `telegram`) and `packages/secret-redaction/rules.json`.
  - Confirmed `flate2 = "1"` is already a direct dependency of `crates/goat2-host-secrets/Cargo.toml` and verified the 1000-line file ratchet and zero-prod-unwrap ratchet in `scripts/ratchets.json`.
  - Confirmed ordinary sandbox workloads (`SandboxPolicy` via `crates/goat2-host-projects/src/sandbox.rs`, `workflow_sandbox.rs`, `container_mounts.rs`, `policy/ask.rs`) never execute provider CLIs and do not require `provider-homes` or `claude-home` (FullAccess provider sessions use `VaultFencePolicy`, which does not read `credentials.rs`).
- **Phase A independent plan audit (`antigravity/gemini-4-neon`, high):**
  - R1 returned `CHANGES_REQUESTED` (2 P0, 3 P1, 3 P2): multi-member GZIP split-payload & cumulative ratio bomb, polyglot depth-exhaustion / stacked-ELF DoS, TAR `ustar` prefix vs GNU `ustar ` `atime`/`ctime` + v7 UTF-8/base-256 + multi-zero EOF padding + PAX framing, `PEN_IDENTITY_KEY_RE` code FPs & JSON-escaped `\n`, and missing GOAT files / canonical `GOAT2_DATA_DIR` / consistent extension blocking.
  - R2 returned **`APPROVED`** after adopting all P0/P1/P2 fixes.
- **Phase C independent security code review (`codex/gpt-6.1-terra`, xhigh):**
  - R1–R4 caught and led to fixes for: archive-level `cache/mcp-lazy/mcp-events.jsonl` and partial-archive `pen/`/`mesh/` bypasses, APK Signing Block known-ID pair compressed smuggle (offset 0, non-zero offset, valid-first + truncated-second gzip, and corrupt-first-member CRC32), linear $O(M)$ hash-indexed archive GOAT root detection (eliminating quadratic prefix-cloning OOM and many-marker CPU DoS), custom `GOAT2_DATA_DIR`/`GOAT2_HOME` masking in `credentials.rs`, >128 MiB disk binary fail-closed limit, and managed-worktree checkout preservation (`<data_dir>/worktrees/<proj>/<wt>/...`).
  - R5 confirmed **0 remaining in-scope security P0/P1 findings** (flagging only owner sign-off on the explicit fail-closed non-worktree `pen/`/`mesh/` policy trade-off and the acknowledged out-of-scope CLI `--data-dir` host-to-policy wiring).

## Decisions
1. **Zero new third-party dependencies:** Implemented RFC 1952 multi-member GZIP inspection over existing `flate2` (`crates/goat2-host-secrets/src/outbound_upload_compressed.rs`) and a pure-Rust POSIX ustar/PAX/GNU/v7 TAR inspector (`crates/goat2-host-secrets/src/outbound_upload_tar.rs`), while failing closed (`unsupported_compressed_archive`) on bzip2, xz, zstd (standard + skippable), 7z, lz4 (standard + legacy), rar, and lzip (by both magic bytes and extensions).
2. **Modular split for 1000-line ratchet:** Split path normalization & GOAT data-folder classification into `crates/goat2-host-secrets/src/outbound_upload_path.rs` (714 lines), GZIP + embedded container scanning into `crates/goat2-host-secrets/src/outbound_upload_compressed.rs` (492 lines), TAR inspection into `crates/goat2-host-secrets/src/outbound_upload_tar.rs` (582 lines), and tests into `crates/goat2-host-secrets/src/outbound_upload_compressed_tests.rs` (606 lines).
3. **Fail-closed `pen/` and `mesh/` outside managed worktrees:** Promoted `pen` and `mesh` into `GOAT_SPECIFIC_DIRS` so partial archives or custom `--data-dir` uploads containing `pen/` or `mesh/` (even `.txt` or extensionless blobs without `store.lock`/`generation`/`host.json`) fail closed, while GOAT-managed worktrees (`<data_dir>/worktrees/<proj>/<wt>/...`) and crate paths (`crates/goat2-pen-store/`, `crates/goat2-mesh/`) remain allowed (with real Pen key content still blocked by `PEN_IDENTITY_KEY_RE`). This intentionally prioritizes fail-closed partial-archive security over allowing unanchored non-worktree `pen/`/`mesh/` asset paths.
4. **Always scan decompressed gzip output before corruption return:** `try_inspect_gzip` inspects decompressed bytes before returning `corrupt_archive` on deflate error, truncated trailer, or CRC32/ISIZE mismatch so streaming-decodable secrets cannot hide behind bad trailers inside non-zero-offset APK Signing Block pairs.
5. **Custom `data_dir` masking in `credentials.rs`:** Added `GOAT_DATA_DIR_CREDENTIAL_DIRS`, `GOAT_DATA_DIR_CREDENTIAL_FILES`, `goat_data_dir_credential_targets`, and automatic `GOAT2_DATA_DIR`/`GOAT2_HOME` inclusion in `unix_credential_targets_for_home_os` and `windows_credential_targets_for_profile` without expanding scope to other files in `crates/goat2-sandbox/` or `crates/goat2-host-projects/`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/2de85286` | VULN-2 C4 security lane | `crates/goat2-host-secrets/`, `crates/goat2-sandbox/src/credentials.rs`, devlog | `bd8957af17` (code commit, 2026-12-26) |

## Verification Proofs
All commands run fresh on `bd8957af17` (red-first tests run prior to implementation on `22a04d5533` confirmed all 4 new security regression tests failed before the fix):

- Red-first baseline (before implementation, on `22a04d5533`):
  - `cargo test -p goat2-host-secrets --lib outbound_upload_guard::tests::` -> **FAILED** (3 new tests failed: `blocks_pen_identity_mesh_provider_homes_and_goat_auth_stores`, `blocks_pen_identity_sign_seed_and_noise_priv_content_without_code_false_positives`, `blocks_non_zip_compressed_secret_uploads_and_allows_clean_gzip_and_targz`).
  - `cargo test -p goat2-sandbox --lib credentials::tests::` -> **FAILED** (`delivered_secret_files_are_hidden_in_every_data_folder`: missing `.goat2/pen`).
- Green verification (after final R4 edits, `bd8957af17`):
  - `cargo fmt --check` -> **PASS** (exit 0).
  - `cargo clippy -p goat2-host-secrets -p goat2-sandbox --all-targets -- -D warnings` -> **PASS** (exit 0, 0 warnings).
  - `cargo test -p goat2-host-secrets` -> **PASS** (lib: 333 passed, 0 failed, 1 pre-existing ignored keychain test; `tests/value_cache_zeroize.rs`: 1 passed, 0 failed).
  - `cargo test -p goat2-sandbox --lib` -> **PASS** (194 passed, 0 failed).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> **PASS** (`discipline: 0 finding(s)`).
  - Production `.unwrap()`/`.expect()` check across all touched/new `outbound_upload_*.rs` files -> **0 matches**; `.dSYM` count -> **0**; all files < 1000 lines; `Cargo.toml`/`Cargo.lock` untouched.
- **NOT RUN:**
  - `cargo test --workspace` (targeted crate suites only per lane instructions; CI handles workspace matrix).
  - `pnpm check:ratchets` (`node_modules` not installed in this isolated Rust worktree; 1000-line and zero-prod-unwrap ratchets verified directly via `wc -l` and `grep`).
  - `cargo test -p goat2-sandbox --test sandbox_exec` on final tip: `rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env` was observed failing identically on unmodified `origin/goat2` (`22a04d5533`, Seatbelt `Error reading string` on `macos_workspace.rs` caseless regex); the other 11 `sandbox_exec` tests plus `egress_broker` (6/6), `egress_mounts_hardening` (4/4), and `exec_approvals_security` (7/7) passed on an earlier build with the new `credentials.rs` catalog.
  - Cross-OS Linux/Windows runtime sandbox execution (Windows/Linux unit-level path & plan tests passed in `goat2-sandbox --lib`).

## Open Gaps
1. **P1 (Out of scope for this lane) — CLI `--data-dir` host-to-policy wiring for ordinary sandboxes:** `crates/goat2-sandbox/src/credentials.rs` now masks custom `GOAT2_DATA_DIR`/`GOAT2_HOME` roots and exposes `goat_data_dir_credential_targets(data_dir, windows)`, but when a host is launched with CLI `--data-dir` without those environment variables set, `crates/goat2-host-projects/src/sandbox.rs` (outside this lane's write scope) must also pass `goat_data_dir_credential_targets(&data_dir, cfg!(windows))` into `SandboxPolicy::masked_paths`.
2. **P2 (Owner policy confirmation on PR) — Non-worktree `pen/` and `mesh/` uploads:** Under the current fail-closed design, unanchored paths outside GOAT-managed worktrees that contain a `pen/` or `mesh/` directory segment (e.g. `assets/pen/icon.png` or `models/mesh/cube.obj`) are blocked so partial archives of a custom data folder cannot exfiltrate unlisted store files. If non-worktree `pen/`/`mesh/` assets must be allowed in the future, thread the active `data_dir` through all 6 `outbound_upload_guard` callers.
3. **Pre-existing (Unrelated to this PR):** `crates/goat2-sandbox/tests/sandbox_exec.rs::rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env` fails on unmodified `origin/goat2` (`22a04d5533`) on macOS due to `macos_workspace.rs` SBPL caseless regex generation.
