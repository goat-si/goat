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
  `sensitive_path_blocked`, `destination_dirty`, plus `filtered_content`, `invalid_handoff`,
  `staging_expired`, `workspace_busy` and `failed`.

### Review round 1 (2026-12-12, A-gate and C-gate on `7ed14fa546`, both BLOCK)

Reported by the two reviewers, each reproduced by them; all fixed in `cfb9124e60`:

- P1 (C): blanking the source's filter drivers carried encryption-filtered files as plaintext
  (and LFS files as full content). Now the source refuses with `filtered_content` when a carried
  path's `filter` attribute names a driver the user's git runs, read through a `user` runner that
  keeps the `-c` protections but sees the user's whole configuration (it runs nothing).
- P1 (C): `x -> D/UP/..` passed the escape check while `d/up -> ..` made it leave the worktree on
  a case-insensitive disk. Now no symlink target may pass through another symlink, compared with
  case and NTFS folding, a non-ASCII or 8.3-looking segment counting as an alias of anything.
  Symlinks added anywhere in the carried range are checked too (A, P2).
- P1 (C): the in-place rollback switched back with carried files still on disk (git refused) and
  then deleted the branch HEAD still named. Now it removes only the files it wrote, switches back,
  and deletes the branch only after HEAD left it.
- P1 (A): the rollback switch ran with the profile read before the switch, so a driver defined
  only for the handoff branch (`includeIf "onbranch:"`) ran. Now the rollback re-hardens under
  the current state and does not run without a profile. Includes that resolve inside the checkout
  being written (a tracked file the carried work could rewrite) are refused up front.
- P1 (A) / P2 (C): `index-pack` kept a refused pack's objects, and objects outside the checked
  range survived a successful restore. Now the pack is indexed and checked in a quarantine object
  folder (the repository store as an alternate, `GIT_QUARANTINE_PATH` set) and only a thin
  re-pack of `snapshot --not prerequisites` enters the repository.
- P2 (C): the user's `core.autocrlf` and other content settings live in global or system config;
  they are passed through now (line endings, attribute and ignore files).
- P3: a failed `worktree add -b` no longer leaves its branch; a worktree that could not be removed
  keeps its branch; an ignored file on the way to an added path is refused; materialize's status
  ignores submodules; staging expiry is symmetric for a clock stepped back; the sweep skips
  folders removed meanwhile; the secret policy also checks a name before stream stripping.

### Review round 2 (2026-12-12, both reviewers on `c413c83bb8`, final round per the review rules)

Both confirmed every round-1 fix held under their repros and each found one new P1, fixed in
`53d2d2a3b6` (no third round; the fixes have red-first tests):

- P1 (A) / P2 (C): `filtered_content` did not see a driver named `lfs`, because the read-only
  `user` runner carried the profile's blank `filter.lfs.*` values and the last value wins. The
  `user` runner no longer carries filter settings (it only reads settings and attributes).
- P1 (C): a backslash in a link's name (`y -> e/a\b/..` with `e/a\b -> ..`) escaped on macOS and
  Linux, where `\` is part of a name. Targets holding `\` are refused and link-name segments with
  one fold to an alias.
- Fixed forward from the same round: the filtered-content check runs before the capture over the
  index and untracked files, so no unconverted blob is written on the source (C, P3); target
  segments that trim to nothing (`...`, `.. `) count as escapes (C, P3); links deleted on the way
  through the range still count when judging later links (A, P2); the admitted re-pack is capped at
  twice the handoff cap (A, P3); quarantine folders a crashed restore left are swept after the
  staging TTL (C, P3).
- Noted (C, P3): `--ignore-submodules=all` in `materialize_commit` also applies to the fork carry's
  `materialize_snapshot`; a populated submodule's own changes no longer refuse there. Intended: the
  fork capture refuses gitlinks, and the flag keeps git from recursing into submodules.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p15_pr6_pack_handoff` | P15-PR6 lane | red tests + engine `60ef847575`, hardening `5505b8e1ce` | see PR (2026-12-12) |

## Verification Proofs

Round 2 fixes, on `53d2d2a3b6` (macOS, git 2.50.1):

- `cargo test -p goat2-host-worktree --lib -- carry::pack_handoff` -> 19 passed, 0 failed.
- Red first: with the production files of `c413c83bb8` under the new tests, the filtered-content,
  symlink-rule, deleted-link, backslash and quarantine-sweep tests failed; with the profile's
  filter blanks put back on the `user` runner, the LFS capture was accepted (test failed).

Round 1 fixes, on `cfb9124e60`:

- `cargo test -p goat2-host-worktree --lib -- carry::pack_handoff` -> 17 passed, 0 failed.
- Mutation checks, each fix switched off in turn: no filtered-content check, no case folding,
  switch back before removing written files, rollback with the pre-switch profile (the
  handoff-branch filter ran: "a filter ran on rollback"), no quarantine (extra and refused blobs
  found in the destination store), no include check, no leading-folder check (the ignored file
  `dir.log` was replaced by a folder), no skew expiry -> each test failed (9/9).

Before review, on `5505b8e1ce` unless noted:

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
   With `core.symlinks=false` (the Git for Windows default) a changed symlink fails materialize's
   check, so such a restore is refused and taken back (C, P2).
3. Crash recovery of a restore that created its worktree but crashed before finishing: today a retry
   needs a new branch name; a `handoff_receipt`-style record could make it idempotent.
4. Repositories that use LFS or an encryption filter are refused (`filtered_content`); carrying
   them needs the filter on both machines, which this slice does not run.
5. Expansion on checkout is bounded only by the 32 MiB compressed pack (C, P3).
