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

C-gate round 1 (Codex `xai/grok-4.7`, Antigravity quota exhausted) found five P1s, all fixed:

- A host feed without a serial is refused once its channel has a floor (`admit_feed_serial`), and the floor is
  keyed by the channel of the verified tag, so a feed signed before serials cannot be replayed past one.
- A crashed helper upgrade never keeps the unprobed build: a fresh install is removed, a swapped upgrade gets the
  previous generation back.
- The delta body is capped while it streams, and the digest, signature and gunzip read the same buffer; the
  container's target size must equal the installer size before anything is allocated.
- The reconstructed installer goes to a new scratch file, so a leftover resumable `.part` survives, and any delta
  error falls back to the full installer.
- A not-ready install re-arms itself (automatic restarts through the idle timer, the person's installs on a retry
  timer); only the explicit Force mode skips the gate, `when-work-finishes` does not.

Verification on this worktree, base `origin/goat2` `084ca60dfa`:

- `cargo fmt -p goat2-host-service -p goat2-host-cua -- --check`
- `cargo clippy -p goat2-host-service -p goat2-host-cua --all-targets -- -D warnings`
- `cargo test -p goat2-host-service` (654 passed, 1 ignored)
- `cargo test -p goat2-host-cua --lib -- helper::` (37 passed, 1 ignored)
- `node --test 'src/updates/*.test.ts' 'src/permissions/*.test.ts'` in `apps/desktop` (366 passed, 5 skipped); the readiness tests fail on the round-1 `DesktopUpdates.ts`
- `pnpm --filter @goat2/desktop exec tsc -p tsconfig.json --noEmit`
- `pnpm run check:ratchets`
- `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings)

NOT RUN: workspace `cargo test`, `pnpm -r typecheck`, mobile simulator (apps/mobile untouched).
