# 2026-12-10 swap_exchange second-pass integrity and umask 0002

Branch `goat2_fix-swap-exchange-integrity`, base `199bc56269b`.

## Problem

Two `goat2-host-kit` tests in `crates/goat2-host-kit/src/swap_exchange.rs` failed 20/20 on a Linux VM with umask 0002 and ext timestamps.

- Both failed at `walk_manifest_dirfd`: `create_dir_all`/`fs::write` make 0775 dirs and 0664 files under umask 0002, and the walk refuses group-writable entries on purpose.
- Under umask 022 the reverify test still failed 4/5: the second pass before the atomic exchange compared only stat fields. An in-place, same-length rewrite keeps dev/ino/size, and on coarse-timestamp filesystems lands in the same mtime/ctime tick. This was a real integrity gap. The Python (Linux) and Perl (macOS) fallbacks in `apps/desktop/src/updates/swapHelperScript.ts` had the same gap, and all three skipped content on a single-file root (AppImage).
- Production: the Linux tarball path in `apps/desktop/src/updates/prepareInPlaceUpdate.ts` extracts with `tar --no-same-permissions`, so on Ubuntu the staged tree was group-writable and every verifier refused the swap.

## Decisions

- The second pass re-opens each regular file with `O_NOFOLLOW` and compares both stamp and SHA-256 (Rust, Python, Perl; single-file root included). Verifier strictness is unchanged.
- After extracting the tarball, `clearGroupOtherWrite` strips group/other write bits (symlinks skipped). The tree lives inside the 0700 staging dir.
- Tests set explicit modes instead of relying on umask (umask is process-global, so changing it in tests would race).

## Verification

- `cargo test -p goat2-host-kit swap_exchange`: 10/10 under umask 0002 and 10/10 under umask 022 (5 tests); `cargo test -p goat2-host-kit --locked`: 200 passed.
- With the digest comparison removed, both reverify tests fail (RED proof).
- `cargo fmt --all -- --check`, `cargo clippy -p goat2-host-kit --all-targets --locked -- -D warnings`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- `node --test src/updates/applyVerifiedUpdate.test.ts src/updates/sliceU1.test.ts` under umask 022: 58/58 (new tarball-mode test included).
- Extracted Python verifier run directly: intact 0, tampered 13, group-writable 7, single-file root 0. Perl block: `perl -c` OK.
- Review: Codex gpt-6.1-terra xhigh, one round. Only finding: a same-user process can still change a file between the re-hash and the exchange. This was already true before the change and cannot be closed by verification (the same user owns the installed app), so it is recorded as residual risk.

## Open

- Six helper-script tests in `applyVerifiedUpdate.test.ts` already fail on the base under umask 0002 (fixture dirs group-writable -> helper exit 7); they pass under umask 022. Follow-up: explicit modes in those fixtures.
- NOT RUN: macOS (Rust renameatx_np path, Perl fallback runtime), `pnpm -r typecheck` (no node_modules on this VM; pnpm install not run at 42 GB free).

