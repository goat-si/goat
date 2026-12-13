# 2026-12-13 Part 9-02 updater serial, volume guard, delta OTA

Host updates now refuse a feed serial below the per-channel floor in
`crates/goat2-host-service/src/update/serial.rs` (lock file `.feed-serial.lock`,
record `.feed-serial.json`, mode 0600, symlink refused) and refuse an
AppTranslocated or read-only prefix in `volume_guard.rs`. The macOS signed
system volume being read-only does not condemn `/Users` or `/tmp`.

Desktop format-1 binary deltas live in `apps/desktop/src/updates/deltaOta.ts`
(encoder `scripts/release/binary-delta.ts`). The patch digest and detached
signature are checked before gunzip. A missing base, a bad signature, or an
unsigned patch on an unsigned manifest falls back to the full installer.
Installs wait while the TCC guide is open, a preview prompt is pending, or a
renderer is crashed. `windowsUpdateInstaller.ts` is untouched (#5892).

A managed computer-use helper upgrade writes `.upgrade-journal.json` before the
swap. A live sibling is not recovered. A failed fresh install (no previous
generation) removes the new bundle instead of leaving it active.

Verification on this worktree, base `origin/goat2` `084ca60dfa`:

- `cargo fmt -p goat2-host-service -p goat2-host-cua -- --check`
- `cargo clippy -p goat2-host-service --all-targets -- -D warnings`
- `cargo test -p goat2-host-service` (653 passed, 1 ignored)
- `cargo test -p goat2-host-cua --lib -- helper::` (36 passed, 1 ignored)
- `node --test src/updates/*.test.ts` in `apps/desktop` (319 passed, 6 skipped)
- `pnpm --filter @goat2/desktop exec tsc -p tsconfig.json --noEmit`
- `pnpm run check:ratchets`
- `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings)

NOT RUN: workspace `cargo test`, `pnpm -r typecheck`, mobile simulator (apps/mobile untouched).
