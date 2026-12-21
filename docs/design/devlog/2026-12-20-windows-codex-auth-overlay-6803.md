# Issue #6803: Windows Codex AuthOverlay & Private Home Non-Symlink Fallback

Base: `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d` (`origin/goat2`). Branch: `fix/windows-codex-auth-overlay-no-symlink-6803`.

## Summary & 4-Layer Design
- **Core (`goat2-engine-codex/src/home_layout/{mod,overlay,overlay_ops,overlay_manifest}.rs`)**: Replaced the `#[cfg(not(unix))]` `HomeLayoutError::Unsupported` stub with a Windows-safe overlay materializer that requires neither Developer Mode nor `SeCreateSymbolicLinkPrivilege`:
  - Shared directories use NTFS directory junctions (`goat2_engine_api::windows_junction::point`) with `symlink_dir` fallback for UNC paths.
  - Shared files try `symlink_file` -> NTFS `hard_link` (same volume, atomic sibling publish with `AlreadyExists` retry) -> owner-only atomic private copy tracked in `.goat-overlay-manifest.json` (entry names and SHA-256 digests only; zero paths).
  - Enforces case-insensitive private/local/replaceable name matching on Windows so mixed-case `Auth.json`, `Models_Cache.json`, `Auth.lock`, and `Auth.json.lock` can never be linked or copied across accounts; rejects symlinked, reparse-point, or hard-linked `auth.json` (`PrivateEntrySymlink` / `PrivateEntryShared`) and tightens pre-existing plain `auth.json` via `private_fs::restrict_file`.
  - Preserves locally edited copies (`Detached`), re-links broken hard links when `shared` changes (including in-place edits followed by atomic replace), cleans up untouched stale copies and deleted hard links, skips dangling file symlinks cleanly, and refuses symlinked/reparse-point shadow homes or manifests.
- **Core (`goat2-engine-api/src/private_fs.rs`, `goat2-host-engines/src/providers/{instances,settings}.rs`, `goat2-engine-acp/src/agents/antigravity_user_files.rs`)**: Added `is_link_or_reparse_point` and `same_file_identity` (keeping both Win32 `OwnedHandle`s open simultaneously for `GetFileInformationByHandle`); hardened `prepare_home` / `prepare_custom_home` to reject Windows reparse points and enforce owner-only DACLs on Windows; added Windows junction fallback for Antigravity user skill directories.
- **UI (`apps/web/src/providers/{view.ts,ProviderDetail.tsx}`)**: Added `isNonReinstallableFailure` and updated `RepairCard` so shadow-home materialization and private-home configuration errors surface clearly without misleadingly prompting the user to reinstall the provider binary.

## Verification
- **Fail-first RED**:
  - `cargo test --locked -p goat2-engine-codex --test home_layout hard_linked_auth_json_is_refused_to_preserve_account_isolation`: FAILED before fix.
  - `pnpm --filter @goat2/web exec vitest run src/providers/ProviderDetail.lifecycle.test.tsx -t "does not suggest reinstalling"`: FAILED before fix.
- **Fresh GREEN after fix**:
  - `cargo fmt --check`: PASS.
  - `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo clippy --locked -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-acp -p goat2-host-engines --all-targets -- -D warnings`: PASS.
  - `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-acp -p goat2-host-engines`: PASS (2,111 passed, 0 failed, 7 ignored).
  - `pnpm --filter @goat2/web exec vitest run src/providers/ProviderDetail.lifecycle.test.tsx src/providers/view.test.ts`: PASS (34 passed, 0 failed).
  - Independent Neon C-Gate review (2 rounds): Round 1 caught P0 case-insensitive private-entry bypass + P1 1,000-line split + 6 P2s + 3 Nits; all resolved; Round 2 verdict: **PASS** (0 P0, 0 P1, 0 P2).
  - `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2 HEAD`: run on committed HEAD (see lane report).

## NOT RUN
- Native `x86_64-pc-windows-msvc` compilation and live Windows runtime tests (host `cc-05` is `linux/x86_64` with only `x86_64-unknown-linux-gnu` toolchain installed; Windows fallback paths were verified via `SimulatedFallbackOps`, Win32 API audit, and `#[cfg(windows)]` unit tests ready for Windows CI).
- Full workspace `cargo test` outside the 4 touched crates and full `apps/web` test suite.
