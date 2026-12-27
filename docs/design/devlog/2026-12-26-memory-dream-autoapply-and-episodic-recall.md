# 2026-12-26: Dreaming auto-apply, episodic recall and remote sync wake (#7419)

Work class C4. Branch `goat/b799f755`, original head `be66bad7ee`, base `4bd4fa0f99` (includes #7522).

## Goal

- Dreaming updates `MEMORY.md` and `USER.md` without a manual step unless the person asks for review.
- A recalled daily note resolves to its shard on disk and never crosses a project, thread or bot limit.
- Daily notes synced from another machine wake Dreaming on Home.
- A pinned provider is awaited instead of being reported unavailable while its catalog loads.

## Baseline & Audit Evidence

CI on `be66bad7ee`, read from the job logs:

| Job | Cause |
|---|---|
| Fast Rust check, Fast Windows Rust check (first run) | base breakage: `quoted_message` missing in `full_access_app_tests.rs`, repaired by #7441; both passed in the second run |
| Fast TypeScript checks (both runs) | only the `host-core-src-lines` ratchet: 88132, then 88085, limit 88000 |
| PR Fast Gate (both runs) | follows the failed jobs above |
| UI screenshot (every run) | `missing_native_screenshot`: production files under `apps/mobile-ios` and `apps/mobile-android` changed |

The merge with `goat2` brings the ratchet to 87736. No baseline changed.

The merge with #7522 had no text conflict and still broke: `parse_episodic_comment_meta` sliced `&v[..10]`, so the
Korean page test of #7522 panicked in `recall/enrich.rs`. The other slices this change adds use offsets from `find` or
index vectors.

#7495 (`a7728cfef2`) added `browserCaptureRedaction` to the host settings without the shared fixtures, so two tests in
`crates/goat2-contracts/tests/roundtrip.rs` failed here. `goat2` has the same field and fixtures, so they should fail there
too (inferred, not run). The fast pull request checks do not run that target.
This branch adds the default to the six fixtures and regenerates `packages/contracts-rs/test/fixtures.gen.ts`.

## Decisions

1. **Scope limits all apply.** A matching project no longer ends the check, so `scope:thread` holds inside a project.
   The extractor writes shared project notes as `scope:project`, so those stay visible to the whole project.
2. **Approval is fenced.** Turning approval on takes the memory send fence, like turning memory off, and is refused when a
   write does not end in time. A dream that started before the change is cancelled instead of committing L1.
3. **Leadership is a snapshot.** The drain checks Home right before each write and keeps what is left when Home moved.
   Nothing can hold leadership across a write, here or in the existing dream commit. The base hash is still checked under
   the store lock.
4. **The drain waits for a running dream** and then expires proposals against the time after the wait.
5. **A session is an append that added entries.** Replayed, repeated and forgotten entries do not count. Buffered appends
   count when they are applied.

## Verification Proofs

Linux, on `5649d6d452` unless noted:

- `cargo test -p goat2-memory -p goat2-host-memory`: 640 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-contracts`: 1100 passed, 0 failed in 167 test binaries (with the fixture fix above).
- `cargo test -p goat2-host-core --lib -- memory_withdraw_tests memory dream`: 28 passed.
- `cargo clippy --all-targets -- -D warnings` on `goat2-contracts`, `goat2-memory`, `goat2-host-memory` and `goat2-host-core`: clean.
- `cargo fmt --all -- --check`, `scripts/check-discipline.ts`, `git diff --check`: clean. `pnpm check:ratchets`: 0 FAIL.
- `pnpm -r typecheck`: pass. `@goat2/client`: 4381 passed. Web memory and settings tests: 242 passed.
  After the fixture fix: typecheck of contracts-rs, client and web, the client suite again, and 247 web tests pass.
- Failed before the fix, pass after: the Korean episodic date, the same-project thread scope, and in
  `dream/drain_race_tests.rs` the lost Home, busy slot, late expiry, approval at commit and session count tests. The approval
  command test in `memory_withdraw_tests.rs` fails with the fence removed.
- Independent read-only review (`gpt-6.1-terra`, `xhigh`), four rounds. The first found 3 P1. The last: 0 P0, 0 P1, 2 P2 (see
  Open Gaps).

NOT RUN: Windows cross-check, whole-workspace clippy and tests, macOS builds.
NOT RUN: iOS and Android builds, tests and captures.
NOT RUN: a packaged app or a live host with synced machines.

## Open Gaps

- Host settings are saved in full, so a person whose settings file already holds `memoryDreamRequireL1Approval: true` keeps
  manual approval. The new default reaches new installs and files without the key. A stored default cannot be told apart
  from a choice, so nothing migrates it.
- A Home restart between two chunks of a memory snapshot loses the immediate wake. The session count is on disk, and the
  hourly scheduler evaluates it.
- A proposal that turns seven days old during a dream run can still be applied by that run, which uses its start time.
- One sync batch counts at most 32 sessions. Dreaming already starts after 5.
- The native approval toggle now starts off. That is a runtime change, so `ui-screenshot-waived` does not apply and the
  final head needs Light and Dark captures from an iOS Simulator or the Android emulator.
