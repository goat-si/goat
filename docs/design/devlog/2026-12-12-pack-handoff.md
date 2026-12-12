# Cross-machine pack handoff (Part 15, P15-PR6)

## Goal

A worktree's unpushed commits and uncommitted edits (staged, unstaged, untracked files that are not
ignored) move to another machine as one git pack over the existing Pen 2 connection, and land there
in a fresh worktree or a clean checkout, without either machine running anything the repository
configures (hooks, filter drivers, fsmonitor, signing programs, transports). Everything that crosses
is bounded and every refusal is fail closed with a stable code.

This PR is the engine in `crates/goat2-host-worktree/src/worktree/carry/pack_handoff.rs` and its
submodules. Wiring it to a Pen 2 method (the frames that carry the manifest and the chunks) is the
next Part 15 slice; no client or host route reaches it yet, so there is nothing to switch off.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `de9d57ba47` (2026-12-12).
- Inferred from reading code: the fork carry (`carry/capture.rs`, `carry/materialize.rs`) runs git
  through the plain runner (`worktree/git.rs`), so a repository's clean/smudge/process filters,
  fsmonitor and hooks such as `post-index-change` run during a capture. Observed now: the hook test's
  control step runs the existing `capture_snapshot` with the plain runner and the sentinel markers
  `src-filter-clean`, `src-filter-weird-clean`, `src-filter-process` and
  `src-hook-post-index-change` appear.
- The host file policy's denylist lives in `goat2-host-assets` `files/policy.rs` (same layer as
  `goat2-host-worktree`, heavy dependencies), so the carry applies the same segment rules to
  repository-relative paths in `pack_handoff/validate.rs` (`SensitivePathPolicy`).
- Observed while building: `git cat-file -e <oid>^{commit}` exits 128 (not 1) for a missing object,
  so existence checks use `git rev-parse -q --verify` (the `no_common_ancestor` test was red on it).
- Observed while building: a failing long-running (`process`) filter stops `git add` and checkout
  with "the remote end hung up" even when the driver is not `required`.

## Decisions

- Hardening lives in the runner (`Git::hardened`, `GitHardening` in `worktree/git.rs`), so the
  existing capture and materialize code runs unchanged under it. The profile: `-c` settings in front of
  the command's own arguments, variables removed (`GIT_CONFIG_PARAMETERS`, `GIT_CONFIG`,
  `GIT_EXTERNAL_DIFF`), and environment set after the caller's (it cannot be undone at a call site).
- Fixed settings: `core.hooksPath=/dev/null` (a new empty folder on Windows), `protocol.allow=never`,
  `core.fsmonitor=false`, `core.protectHFS/NTFS=true`, blank `filter.lfs.*` with
  `required=false`, `commit.gpgSign=false`, `tag.gpgSign=false`, `log.showSignature=false`,
  `submodule.recurse=false`; `core.symlinks=false` for the validation reads. Environment:
  `GIT_CONFIG_GLOBAL/SYSTEM=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_ATTR_NOSYSTEM=1`,
  `GIT_TERMINAL_PROMPT=0`, `GIT_NO_REPLACE_OBJECTS=1`, `GIT_NO_LAZY_FETCH=1` and the
  non-interactive askpass set.
- Blanking only LFS is not enough: a carried `.gitattributes` may point any path at any driver the
  repository's own config defines. `harden` lists every `filter.<driver>.*` the config sets (read
  with the profile, so includes resolve the same way) and blanks `clean`, `smudge`, `process` and
  sets `required=false` for each, through `GIT_CONFIG_KEY_n/VALUE_n` entries (a driver name with
  `=` in it cannot be set with `-c`). A blanked driver left `required` makes git die, so `required`
  is set false.
- The destination re-hardens after it moves to the handoff branch (an `includeIf "onbranch:..."`
  may add drivers): the fresh worktree is added with `--no-checkout` and its files are written by
  `reset --hard` under the new profile; in place, `switch` runs under the old one and the snapshot is
  written under the new one.
- On the source the user's own `core.excludesFile` is passed through (global config is otherwise not
  read), so capture leaves out what the user's git ignores. Reading a setting runs nothing.
- Pack: `pack-objects --revs --thin` of the snapshot commit against the common ancestors
  (`merge-base --all` of the source tip and each destination commit the source has). Destination:
  `index-pack --stdin --fix-thin --strict --max-input-size=32 MiB`, then the commit shapes and the
  prerequisites are checked before any checkout.
- Secret paths are checked on every commit in the range against each parent (`diff-tree --stdin -m
  --root`), so a key committed and deleted again is refused: its blob would be in the pack.
- Symlinks of the tip and snapshot trees are resolved through the tree's other symlinks (40 hops);
  absolute, drive or UNC targets, `..` past the root and targets through a `.git` folder are refused.
- Staging is one folder per handoff id with `staging.json` and `chunk-NNNNN` files (0700/0600),
  written through a temporary file and a rename. Time is a parameter, so the 15-minute TTL is tested
  by moving the clock. A finished, refused-for-good or aborted transfer removes its folder.
- In place, a snapshot path the handoff would add that already exists (an ignored file) is refused as
  `destination_dirty` and the switch is taken back; only paths written after that check are removed.
- Error codes: `no_common_ancestor`, `pack_too_large`, `checksum_mismatch`, `symlink_escape`,
  `sensitive_path_blocked`, `destination_dirty`, plus `invalid_handoff`, `staging_expired`,
  `workspace_busy` and `failed`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p15_pr6_pack_handoff` | P15-PR6 lane | red tests + engine `60ef847575`, hardening `5505b8e1ce` | see PR (2026-12-12) |

## Verification Proofs

On `5505b8e1ce` unless noted (macOS, git 2.50.1):

- RED on `60ef847575` (engine without the profile): `cargo test -p goat2-host-worktree --lib --
  carry::pack_handoff::handoff_tests::hooks_and` -> 1 failed: capture died with "fatal: the remote
  end hung up unexpectedly" (the repository's process filter ran).
- GREEN: `cargo test -p goat2-host-worktree --lib -- carry::pack_handoff` -> 12 passed, 0 failed.
- Mutation checks (each guard switched off in the working tree, its test run, the file restored from
  git): no symlink check, no secret check, no chunk SHA-256 check, no TTL, no dirty check, no
  prerequisite check, no `core.hooksPath`, no filter-driver blanks -> each test failed (8/8).
- `cargo test -p goat2-host-worktree` -> 244 passed, 0 failed.
- `cargo clippy -p goat2-host-worktree --all-targets -- -D warnings` -> clean;
  `cargo fmt --all --check` -> clean.
- `cargo check --all-targets` of the reverse dependents (`goat2-host-forge`, `-projects`, `-ports`,
  `-core`, `-ws`, `-mcp-dispatch`, `goat2-host`) -> exit 0.
- `python3 scripts/check-layers.py --manifests` -> ok; `pnpm check:ratchets` -> exit 0;
  `node scripts/check-discipline.ts` -> 0 findings.

NOT RUN: Windows and Linux runs of the handoff tests (they are `cfg(unix)`; the Windows empty hooks
folder and `/dev/null` config paths are unexercised here). A real two-machine transfer over Pen 2
(no wiring yet). Load or flake proofs (the tests start no fake child under a deadline).

## Open Gaps

1. Pen 2 wiring (next slice): a host method that serves `PackOffer::chunk`, feeds `HandoffStaging`
   and calls `restore_pack`, with the destination picking the managed worktree path and recording it.
2. Windows: run the handoff tests there once wired (hooks folder, `GIT_CONFIG_GLOBAL=/dev/null`).
3. Crash recovery of a restore that created its worktree but crashed before finishing: today a retry
   needs a new branch name; a `handoff_receipt`-style record could make it idempotent.
