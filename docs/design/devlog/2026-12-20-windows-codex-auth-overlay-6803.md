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

## 2026-12-27: native Windows run, and what still locked a second account out (goat-si/goat2-releases#2)

Baseline: `06c5e249e6`. Branch: `fix/windows-codex-shadow-home`. The report is from `nightly.20261217.2`, before
#6854 (`c1a3c93b85`). `nightly.20261221.2` is the first release observed to contain #6854. The items below
are what the first native Windows run (NTFS, Developer Mode off, real `ERROR_PRIVILEGE_NOT_HELD`) found on top of it.

Findings, each reproduced on the baseline:

- SQLite databases in the shared home (`state_5.sqlite`, `-wal`, `-shm`, ...) were hard-linked one by one. SQLite keeps
  the log beside the name a database was opened by, so two names can end with two logs for one database (inferred
  from SQLite's documented rule; no corruption was provoked). Observed: a `-wal` file that Codex made in the second
  home refused the account for good (`'state_5.sqlite-wal' already exists in the instance home`).
- In new homes the second account's Codex made `.sandbox`, `.tmp`, `installation_id` and `.sandbox_migration` first.
  Once the first account had them too, the second was refused (seen with the real Codex 0.180.0).
- A shared folder that became a file refused the account.
- Where no link is possible (a network folder without the symlink right) the message gave no usable reason.
- `an_overlay_points_bundled_plugins_at_its_own_tmp` failed on Windows (path separators in the test only).

Decisions:

- Databases are neither linked nor copied on Windows. `HomeLayout::push_env` sets `CODEX_SQLITE_HOME` to the shared home
  for an overlay. Checked with Codex 0.180.0: `sqlite_home` in `config.toml` wins over it, and a `CODEX_SQLITE_HOME` the
  person set is kept. Older links go at the next setup, or at a later one while a running Codex holds the file. Older
  copies and databases a second account made itself stay on disk but are no longer opened by default.
- Conversations do not depend on those databases: Codex 0.180.0 read, listed and resumed a thread from its file in
  `sessions` with fresh databases and with databases that were already complete. Rows that are only in such a database
  (goals, for example) are not merged into the shared one.
- The folders Codex makes for itself are created in the shared home and linked. State an account already holds is kept.
  `config.toml`, `AGENTS.md` and any other entry still conflict instead of being replaced.
- Folders now try `symlink_dir` first and fall back to a junction (requested in the lane brief). Existing junctions stay.
- Unix is unchanged. A second account that starts first in a new shared home can still meet the same conflict there.

Verification on Windows x64:

- RED on the baseline: 4 of the first 10 tests in `tests/home_layout_windows.rs` failed, and the state test failed before
  its fix. The real Codex test failed on `.sandbox` before its fix.
- GREEN: `cargo test --locked -p goat2-engine-codex` 618 passed, 0 failed, 5 ignored.
- Review round 1 (`gpt-6.1-terra`, xhigh) on `0edd974815`: 0 P0, 3 P1. Fixed: an unchanged copy of a database was deleted
  although its log could hold the account's own data (test failed first). Not changed, with the evidence above: a
  database of the account's own is kept but not migrated, and a file in use does not stop the setup, because that
  would lock the second account out whenever the first one runs. GOAT's own Codex processes end with the host (job object).
- `real_codex_runs_a_second_account_on_windows` (opt-in, Codex 0.180.0, temporary homes): passed.
- A shared home on `\\localhost` and on a mapped drive: `DirectoryLinkRefused`, nothing left behind.

NOT RUN: the symbolic link path on Windows with Developer Mode on (off on this machine, and a system setting), a
completed second sign-in with real credentials, the packaged app.
