# Shared pinned spawn in goat2-engine-api and the sandbox.rs split

## Goal

Git for a clone and git for a managed repository both start inside a folder that is already open. Each crate had its own
copy of that unsafe code, and the copies had drifted. They now share `goat2-engine-api::pinned_spawn`.
`goat2-host-projects/src/sandbox.rs` is split so that no file of it is over 1,000 lines.

## Baseline & Audit Evidence

- Baseline `52ab93e2ca` (2026-12-29). `sandbox.rs` 1,034 lines, `clone/spawn.rs` 635, `pin_spawn.rs` 886.
- Observed: `pin_spawn.rs` searched relative PATH entries. The child enters the repository before it runs git, so with
  `bin` in PATH it ran `bin/git` of that repository. The new regression test fails on the old lookup with the output of
  that program.
- Observed: with the default macOS `TMPDIR`, 84 tests of `goat2-host-projects` fail on the baseline ("A sensitive workspace
  root requires an exact host acknowledgement."). They pass with a `TMPDIR` in the home folder. One test of
  `goat2-host-worktree` (`scratch_path_validation_refuses_raw_tmp_and_accepts_cache_hierarchy`) needs the default one.

## Decisions

- The shared module does the program lookup, the file actions, the attributes, the order of the candidates and the fork
  fallback. The `posix_spawn` call itself stays in the two callers, directly inside `spawn_locked`. Two checks read the
  source: `crates/goat2-host/tests/vault_fence_starts.rs` lists starts by the file that asks the Vault fence, and the
  spawn ratchet accepts a start only inside the lock. `clone/spawn.rs` therefore needs no allowlist entry any more.
- Both callers now use the stricter lookup: absolute folders only, regular files only, the system's PATH when PATH is unset,
  and a program path with a slash is taken from the host's folder. ENOEXEC and ELOOP pass to the next candidate, and an
  EACCES seen on the way is the error at the end.
- Managed repositories still refuse to start git without the fchdir action. The fork fallback has no stdout pipe, and
  adding one would be a new behavior.
- The fork fallback holds the spawn lock for the fork and the child's branch only. Its error pipe is made under the lock
  before. Until now the parent also read that pipe under the lock. The child never leaves the closure.
- The tests of the lookup, the candidate order and the fork fallback are in `pinned_spawn.rs`, with the code they cover. The two
  callers keep only the tests of their own behavior, so the lookup and the fallback are private and neither caller takes a PATH
  parameter for a test.
- Both `Command::new` calls stay in `sandbox.rs`, because `vault_fence_starts.rs` counts them there. The split moved code
  without a change. Only imports and the visibility of two functions differ.

## Active Branches/SHAs

| Branch | Scope | SHA |
|---|---|---|
| `feat/engine-api-pinned-spawn-and-sandbox-split` | shared module, both callers, sandbox split | `bb257e44e2` |
| same | visibility fix for a Windows-only test, review round 1 | `988d1d2c6c` |
| same | merge of `goat2` at `4ce5e85045` | `fae20c39c4` |
| same | tests of the shared start moved to `pinned_spawn.rs` | `a443183e39` |

## Verification Proofs

All on `988d1d2c6c` unless another commit is named.

- macOS: `scripts/disk-preflight.sh`, `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets` with `-D warnings` and
  `cargo test --locked` for the three crates exit 0. Tests: `goat2-engine-api` 311 unit and 24 integration,
  `goat2-host-worktree` 405, `goat2-host-projects` 427 (16 ignored, `TMPDIR` in the home folder).
- `cargo test --locked -p goat2-host --test vault_fence_starts`, `pnpm check:ratchets`, `scripts/check-layers.py --manifests` and
  `scripts/check-discipline.ts origin/goat2 HEAD` pass. No `.dSYM`, no changed line in `goat2-host-core`.
- Linux (x86_64, glibc 2.39), on `bb257e44e2`: clippy exits 0, 1,185 tests pass, 12 are ignored. With
  `resolve_addfchdir_np` edited to return None, the 8 clone start tests pass through the fork fallback, and the two shared tests
  that read stdout get Unsupported, as intended.
- Windows: clippy exits 0, the `sandbox` tests of `goat2-host-projects` pass (12, 1 ignored).
- One definition each of `AddFchdirFn`, `resolve_addfchdir_np` (one per platform) and `spawn_with_fork_fchdir`. The replaced
  functions have no caller and are deleted.
- Lines without tests: the two starts and the shared module are 140 fewer together (goal of the brief: 220 to 290). With the
  new tests they are 25 more. Largest file of the sandbox split: 376 lines.
- Plan audit and review by `gemini-4-hydrogen` (high). The audit failed once on the wording about the forked child and on a
  parameter name, and passed after the correction. Review round 1 found one P1, a Windows-only test that no longer
  compiled, fixed in `988d1d2c6c`. Round 2: PASS.

### After the merge of `goat2` (2026-12-31)

- Linux (x86_64), on `a443183e39`: `cargo test --locked` for the three crates passes. Tests: `goat2-engine-api` 334 unit and 27 integration,
  `goat2-host-worktree` 405, `goat2-host-projects` 433 (12 ignored).
- With relative PATH entries let through, `candidates_are_absolute_files_only` fails. With the check for a file removed too,
  `a_program_that_cannot_run_passes_the_turn_and_eacces_wins` runs the planted program and fails.
- Against `4ce5e85045`: 39 fewer test lines, 1 fewer comment line, the same number of test files.
- NOT RUN: macOS and Windows on `a443183e39`.

## Open Gaps

- NOT RUN: a system with glibc before 2.29. The fork route was forced on glibc 2.39.
- NOT RUN: Linux on `988d1d2c6c`. It differs from `bb257e44e2` in one visibility marker and one Windows-only test.
- NOT RUN: the ignored tests, and the tests of `goat2-engine-api` and `goat2-host-worktree` on Windows.
- `vault_fence_starts.rs` does not look for `fork` or `execve`, so it does not list the fork fallback. It did not before either.
- `node scripts/check-ratchets.ts --lower` can lock in the improved ratchets. It edits a file outside this change.
