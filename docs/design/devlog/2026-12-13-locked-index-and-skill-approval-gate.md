# Locked-file staging preservation and the skill change approval gate

PRD Part 6-02 §2.2: [P1 B3] keep previously staged hunks when a selected commit, Commit & push or a
hunk stage fails on a locked file, and [P0 H4-#7] a fail-closed approval card for agent changes to skill
files with a first-reply-wins compare-and-swap.

## Plan and audit

- Base: the #5812 fix already staged a selected commit through a private copy of the index while holding
  Git's index lock, but it published that index before `git commit` ran. A commit that failed afterwards
  (hook refusal, locked file in `commit --only`) left the real index reset to HEAD plus the selection, and
  the stacked action marked itself `mutated` before staging began.
- A-Gate (two rounds) asked for: the index lock held from snapshot through publish, split index disabled
  on every command against the private index, a recovery error when HEAD moved but publish failed, lock
  errors classified separately from patch conflicts, server-side binding of the proposed bytes to the
  card, symlink and no-clobber safety on every skill write, a case-insensitive classifier that fails
  closed, and token hashes compared in constant time.

## Build

- `crates/goat2-host-forge/src/forge/git_actions/partial_commit.rs`: `AtomicIndexSession` holds
  `index.lock`, copies the index into a private `GIT_INDEX_FILE`, passes
  `-c core.splitIndex=false -c splitIndex.sharedIndexExpire=never` to every command, records a
  best-effort `write-tree` of the staged state, and publishes with a short Windows retry and a restat
  cache reset. `classify_locked_file_error` turns sharing violations, busy files and index lock
  contention into `GitActionError::LockedFile` (path plus retry guidance); a plain POSIX permission
  error is not a lock.
- `stacked/commit.rs`: staging, the staged check and `git commit` (including `--only`) all run on the
  private index; the real index is published only after HEAD moves, and `mutated` is set only then.
  A publish failure after the commit names the commit and how to resync the index.
- `apply_patch.rs`: `--cached` stage and unstage run in the session, so the Changes panel's hunk
  actions keep earlier staged hunks when a patch or a lock fails. File, section and hunk helpers
  (`apply_file_action`, `apply_section_action`, `apply_hunk_action`) build on the same path; file revert
  never deletes an untracked file and partial slices of a new or deleted file are refused.
  `branch_changes.rs` reports per-file hunk counts and whether the index is locked without taking the lock.
- `crates/goat2-contracts/src/skill_approval.rs`: proposal, reply, tombstone and outcome types. The
  decision enum has only `approve_once` and `reject`; `alwaysAllowForbidden` is `true` on the wire,
  in JSON Schema (`const: true`) and in TypeScript; replies refuse unknown fields; the token is
  redacted from `Debug` and never in a tombstone.
- `crates/goat2-host-skills/src/skills/skill_approval.rs` (with `diff.rs`, `fs_ops.rs`): the classifier
  (`SKILL.md` anywhere; `scripts`, `references`, `assets` below `skills`; skill folders for delete
  and rename; ASCII and Unicode simple case; `/` and `\`; `..`, NTFS streams, control characters,
  trailing dots or spaces and 8.3 names fail closed; symlink aliases and folders holding skills checked on
  disk), `auto_allow_permitted` (false for every protected path), and `SkillApprovalGate`: `propose`
  hashes the file it reads and computes the hunks itself; `reply` resolves once per proposal under one
  lock, a wrong token or base never consumes it, and an approval re-reads the file and aborts on drift.
  Writes walk from the canonical scope root refusing links, open with `O_NOFOLLOW|O_NONBLOCK` (reparse
  points refused on Windows), use a temp file in the same folder, keep the file mode, and create or
  rename only where nothing exists.

## Check

- RED: `partial_commit_preserves_prestaged_hunks_when_commit_fails` (staged tree changed) and
  `commit_all_locked_file_preserves_staged_hunks_with_retry_guidance` (`mutated` was true) failed on
  the base; both pass now. The gate tests were written before the first compile; removing the drift check
  or the folder confinement makes `approval_aborts_without_writing_when_the_file_drifted` and
  `symlinked_folders_are_refused_at_propose_and_at_apply` fail.
- GREEN:
  - `cargo test -p goat2-contracts`: full suite + post-fix `generated` (6/6), `skill_approval` (2/2), `roundtrip` (45/45), `golden_fixtures` (2/2) all passed (`0 failed`).
  - `cargo test -p goat2-host-skills`: `71 passed; 0 failed`.
  - `cargo test -p goat2-host-forge`: `895 passed; 0 failed; 2 ignored` (pre-review) and fresh post-fix `cargo test -p goat2-host-forge git_actions -- --test-threads=4`: `168 passed; 0 failed; 2 ignored`.
  - `cargo clippy -p goat2-contracts -p goat2-host-skills -p goat2-host-forge --all-targets -- -D warnings`: `0` warnings/errors.
  - `cargo fmt --check -p goat2-contracts -p goat2-host-skills -p goat2-host-forge`: clean.
  - `pnpm --filter @goat2/contracts-rs typecheck`, `pnpm --filter @goat2/contracts-rs test`, `oxlint` on generated TS contracts (`0 warnings, 0 errors`), and `node scripts/check-ratchets.ts`: all passed.
  - `.dSYM` count in `target/debug/deps`: `0`.
  - `crates/goat2-host-core/src/` net lines: `0`; `apps/mobile/`: untouched.
- Dual C-Gate Round 1 (`4f77aab13d`) surfaced 1 P0 + 9 P1 findings (all fixed with regression tests):
  - `skill_approval/fs_ops.rs` & `skill_approval.rs`: ancestor-walking symlink/reparse-point alias resolution (covering nested & dangling symlinked ancestors, relative paths, and link loops), `under_skills` resource-dir scanning on nested folders under `skills/`, and directory-alias scanning on Delete/Rename.
  - `goat2-contracts/src/skill_approval.rs` & schemas: `deny_unknown_fields` on `SkillModificationProposal` and `SkillApprovalReply` (`"additionalProperties": false` regenerated in JSON Schemas).
  - `git_actions/apply_patch.rs`: direction-aware hunk line-start recomputation for `build_section_patch`/`build_hunk_patch`, verbatim CRLF preservation in hunk bodies, partial-slice refusal on renamed/copied files, and mode-header stripping on partial slices of mode-changed files.
  - `git_actions/partial_commit.rs`, `stacked/commit.rs`, `branch_changes.rs`: unborn-repo no-op publish handling (`had_real_index`), Windows `ERROR_SHARING_VIOLATION` (32) / `ERROR_LOCK_VIOLATION` (33) & `ResourceBusy` publish retries + `LockedFile` mapping, tightened lock error classifiers & Windows unlink/write patterns, publish before `rev-parse HEAD` with path-scoped `--only` recovery advice, and `--no-color --no-ext-diff --no-textconv -U3` in `read_file_diff_tier_summary`.
- Not wired yet: no engine approval path calls `auto_allow_permitted` or the gate, and no UI renders the
  card. The section and file helpers have no host command; the Changes panel's hunk actions use the
  existing `git_apply_patch`, which now runs in the atomic session.
- NOT RUN: Windows run of the locked-file paths (the classifier and persist retry are covered by unit
  tests only on this Mac).
