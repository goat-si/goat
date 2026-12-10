# Wave C: Rust hygiene burndown in seven satellite crates

## Goal

Split every production `.rs` file over 1,000 lines in `goat2-host-ws`, `goat2-host-service`, `goat2-host-memory`,
`goat2-host-worktree`, `goat2-host-projects`, `goat2-fleet` and `goat2-host-checkpoint` into cohesive submodules
(each piece under 750 lines, zero behavior change), and remove production `unwrap()`/`expect()` panics in those
crates where the error can be handled honestly. `scripts/ratchets.json` stays untouched; the coordinator lowers the
ceiling after merge.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `bba00f340e6` (2026-12-11).
- Counting: the ratchet's own `isProductionRust` and `rustProductionMask` (`scripts/lib/ratchet-source.ts`), matching
  `.unwrap()` and `.expect(` after masking comments, strings and `#[cfg(test)]` items. As in the previous satellite
  lane, items under `#[cfg(any(test, feature = "test-support"))]` are not masked and are counted.
- Files over 1,000 lines at base (8): `goat2-host-ws` `src/ws/phone.rs` (3747), `src/ws/mod.rs` (2682),
  `src/account_http.rs` (2285), `src/files/ws.rs` (1040); `goat2-host-service` `src/service/fleet_updater.rs` (2126),
  `src/service/auto_update.rs` (1853), `src/service/runtime_install.rs` (1847),
  `src/service/runtime_install_windows.rs` (1054). The other five crates had none.
- Production sites at base: 108 (31 `unwrap`, 77 `expect`): fleet 1, checkpoint 0, memory 12, projects 24,
  service 32 (19 of them in the `test-support` module `service/fleet_updater/test_support.rs`), worktree 16, ws 23.
- Overlap: the brief excludes `goat2-host-core`, `-forge`, `-screen`, `-engines`, `goat2-engine-acp`, `-codex`,
  `goat2-host-device` and `apps/desktop`; nothing here touches them.

## Decisions

- Redaction state behind a lock (`goat2-host-worktree` preparation log and setup-script output reader) fails closed
  after a panicking holder: new lines are dropped because the carried redaction state may be torn; lines already
  kept were redacted whole and still render; the read-error notice is GOAT text and recovers the lock. This replaces
  the previous lane's "stays" decision for these sites with a design that needs no cross-crate error contract.
- `goat2-host-worktree` `storage.rs` cleanup-flight lock (5 sites) stays: its runs are driven from `goat2-host-core`
  (outside this lane), and a recovered lock could leave a dead flight that every later request joins.
- `goat2-host-projects` `clone_tracker.rs` "running clone retained" stays: only the clone's own task moves its entry
  out of `Running`, and pruning removes only non-running entries, so the invariant is structural; any fallback would
  invent a cancel/register outcome.
- Literal regexes compiled once in `LazyLock` stay (memory, projects, worktree): the only alternative is a fallback
  that skips a match (for redaction, a leak). A compile-checked construction would be a new dependency (C4).
- `goat2-host-service` `host_process.rs` `HostJsonSnapshots::close` and `group_feed.rs` `engines` keep their lock
  `expect`: both have no error channel (`close` runs at shutdown and must still mark the record closed and remove it;
  `engines` is a notification), and neither a silent skip nor a recovered torn state is safe there.
- `goat2-host-ws` keeps three sites: the OAuth fallback client (`account_oauth_handoff.rs`; built inside the account
  router constructors, which have no error channel), and the serialization of a fixed refusal frame (`frames.rs`) and
  of a `MachineRef` (`remote_thread.rs`), where any fallback would invent a frame. Its `test_listener` `unwrap` is
  test-support only.
- The ws `connection` loop's final `ClientFrame` match moved to `connection/dispatch.rs` and `dispatch_rest.rs` with
  its arm text unchanged (`#[rustfmt::skip]`, `#[expect(clippy::needless_borrow)]` with a reason): the connection
  locals arrive through `FrameCx`, and the 23 `continue`s that ended the iteration are `return`s, since the match was
  the last statement of each iteration (review round 1 checked this).
- Split files reached through `super::` paths one level deeper keep their reach: private items became `pub(super)`
  (visible in the parent and its descendants, as before) and nothing was widened across a crate boundary.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave-c-rust-hygiene` | Wave C lane | seven satellite crates | see the PR head (2026-12-11) |

## Verification Proofs

- Files over 1,000 lines in the seven crates: 8 before, 0 after; every file a split produced is under 750 lines.
  The ratchet's own count for `rust-file-lines-over-1000`: 130 at base, 122 at head (ceiling 136;
  `scripts/ratchets.json` unchanged, so the coordinator can lower it to 122).
- Production `unwrap`/`expect`: 108 before (31/77), 70 after (22/48). Without the test-support items
  (`service/fleet_updater/test_support.rs` 19, ws `test_listener` 1): 88 before, 50 after. Per crate after: fleet 0,
  checkpoint 0, memory 12, projects 22, service 24 (19 test-support), worktree 8, ws 4 (1 test-support).
- Remaining sites by reason: 39 literal regexes in `LazyLock`, 5 cleanup-flight locks, 2 service locks, 1 clone-tracker
  invariant, 3 ws sites above, 20 test-support.
- Red-first tests, each failing on the code before its fix: worktree poisoned preparation log
  (`prepare.rs:208` `PoisonError`) and setup redaction state (`setup_script/run.rs:415`); ws poisoned providers flush
  map (`feeds_status.rs:126`, both the empty-map and the registered-subscription test); service poisoned host.json owner
  update and snapshot write, poisoned group publication, and SSH token randomness failure.
- Test attributes did not drop in any crate (base to head): ws 303 to 305, service 674 to 678, worktree 230 to 232,
  projects 138 to 138, fleet 104 to 104.
- Gates on the final head (`cargo fmt --all -- --check`, `cargo clippy -p <crate> --all-targets -- -D warnings` for all
  five touched crates and `--all-features` for ws/service/worktree, `cargo test -p <crate>` for all five,
  `cargo check -p goat2-host --all-targets`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`): results in the
  PR body.
- Review round 1 (Codex `gpt-6.1-terra`, high): PASS, no P0/P1; its one P3 (the poison test proved only "no panic")
  was fixed with the registered-subscription test.

NOT RUN: Windows compile of the non-Unix `projects/clone/spawn.rs` and `service/runtime_install_windows*` changes on
this Mac (the `x86_64-pc-windows-msvc` check fails in `zstd-sys`'s C build without Windows headers; the GNU target is
not installed), full workspace `cargo test`, other-OS runs, load/flake proofs, `goat2-host-device` tests (not allowed
on this machine).

## Open Gaps

1. 39 literal-regex sites could move to a compile-checked construction if the workspace adopts one (a new
   dependency, C4).
2. The cleanup-flight lock (`goat2-host-worktree` `storage.rs`) needs a recovery design together with its driver in
   `goat2-host-core`.
3. `HostJsonSnapshots::close` and `GroupFeed::engines` need an error channel before their locks can fail closed.
