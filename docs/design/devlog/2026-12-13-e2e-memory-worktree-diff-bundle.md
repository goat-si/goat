# E2E fix bundle: external memory refresh, invalid UTF-8 listing, worktree removal copy, diff-read backpressure

## Goal

Four E2E reports against `goat2-v0.1.0-nightly.20261212.3` are fixed on `goat2`:

- #5758: refreshing an external memory folder that cannot be read keeps its indexed files and shows an error,
  instead of dropping every row and still saying Ready.
- #5736: one memory file with invalid UTF-8 no longer hides every memory file behind "No memory files yet".
- #5739: removing a worktree that no thread uses no longer promises "restore the worktree from its thread".
- #5672: the Diff surface no longer shows "too many diff reads in flight on this connection" when reads pile up.

#5745 and #5751 (browser URL credentials, MCP header case) were in the original bundle and are left to open
PR #5760, which already closes both and changes the same lines.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `dda50f1b05` (2026-12-13). Root causes, read on that commit:

| Issue | Root cause (inferred from code, matches the report) |
|---|---|
| #5758 | `crates/goat2-memory/src/external.rs:431`: `walk` counts a failed `read_dir` of the root as one skipped entry and returns no files; `external.rs:761` then deletes every earlier row missing from `seen`, and `external.rs:766` records the pass with no error, so status stays `ready`. A subfolder that cannot be read loses its rows the same way. |
| #5736 | `crates/goat2-memory/src/store_search.rs:227`: `build_regular_entry` reads each file with `safe_read_to_string` (`io.rs:301`), which fails with `InvalidData` on invalid UTF-8; `store_files.rs:39-48` propagates it with `?`, so `list_files` fails as a whole. `apps/web/src/settings/memory/MemoryOverviewTab.tsx:265` then shows the error above `MemoryFileTree`, which renders its empty state (`MemoryFileTree.tsx:264-325`) because it gets no files. |
| #5739 | `apps/web/src/WorktreeTableSection.tsx:131-136` picks the removal copy from `force` and `dirtyCount` only. All three strings (`settings.storage.worktrees.confirmDescription`, `confirmDirty`, `confirmDirtyCount`) promise restore from the thread. The host saves the snapshot of an unlinked worktree under the thread segment `worktree` (`crates/goat2-host-core/src/worktree/remove_host.rs:458-463`), as `refs/goat/snapshots/worktree/<time>-<id>` (`crates/goat2-host-worktree/src/worktree/snapshot.rs:570`), which no thread can restore. |
| #5672 | The host allows 4 diff reads in flight per connection and refuses more with `busy` (`crates/goat2-host-ws/src/ws/outgoing.rs:229`, `ws/connection/dispatch.rs:144-179`), and a peer host allows 4 in total (`crates/goat2-host-core/src/ws/remote_panel/mod.rs:37`). The client sends every `vcs_commits`/`vcs_diff`/`vcs_patch`/`vcs_diff_file_contents` at once (`packages/goat2-client/src/hostClient/threads.ts:141-149`) and turns the `busy` error frame into a plain `Error` (`hostClient/frames.ts:178`). Only the timeline's `backgroundDiff` and checkpoint rollback retry; the Changes surface (`apps/web/src/state/review.ts:199-209`), inline file diffs and change totals show the refusal. Closed PR #5685 added a retry in `review.ts` only. |

## Plan

1. #5758, `crates/goat2-memory/src/external.rs`: `walk` returns an error when the root folder cannot be listed and
   reports the subfolders it could not list. `index_source` records `external_source_unreadable` and returns before
   the write transaction, so rows stay and status is `error`. Rows under an unreadable subfolder are kept, not
   removed. Web: `MemoryExternalSources.tsx` maps the new code to a new message
   `settings.memory.v3.errorUnreadable` (9 locales).
2. #5736, `crates/goat2-memory`: `build_regular_entry` reads bytes and derives labels from a lossy UTF-8 decode, so
   the bad file is still listed (size and revision from its real bytes) and every other file shows. Opening that
   file still fails with its own error (`read_file` is unchanged). Web: `MemoryFileTree` takes `failed` and
   renders no empty state or "Create USER.md" while the file list failed.
3. #5739, web: the confirmation picks thread-aware copy. A row without threads gets new strings that say the
   snapshot is kept as a Git ref under `refs/goat/snapshots/` in its repository and that it cannot be restored
   from a thread (`confirmDescriptionNoThread`, `confirmDirtyNoThread`, `confirmDirtyCountNoThread`, 9 locales).
4. #5672, `packages/goat2-client`: one gate per serving machine allows 4 diff reads in flight (the host's
   `VCS_READS_IN_FLIGHT`; a peer's reads are forwarded outside it and limited by that peer) and queues the rest in order. A `busy` error frame becomes a typed busy error, and
   `vcsRead` retries it a bounded number of times with backoff on the client's timers. Every other error, a closed
   connection and a timeout fail at once. All web and desktop callers (Changes surface, inline diffs, totals, timeline,
   rollback) go through `vcsRead`, so none of them sees the refusal unless a peer host stays busy through every retry.

## Verification plan

RED on `dda50f1b05`, GREEN on the fix, one test per issue:

- #5758: `cargo test -p goat2-memory --test memory_v3_external`: index a folder, `chmod 000` the root, refresh:
  error `external_source_unreadable`, state `error`, file count unchanged, search still finds the text; restore
  permissions, refresh succeeds. Same for one unreadable subfolder (its rows stay). Skips itself only when
  permissions do not apply (running as root), as `tests/forget_purge.rs:479` does.
- #5736: `cargo test -p goat2-memory --test store_core`: `USER.md` plus a page with invalid UTF-8 bytes;
  `list_files` succeeds and lists both; `read_file` of the bad page still errors. Web unit test: `MemoryFileTree`
  with `failed` and no files renders no empty state.
- #5739: `WorktreeTableSection.browser.test.tsx`: the unlinked dirty row's two confirmations name the Git ref and
  never promise thread restore; the linked dirty row keeps the thread copy.
- #5672: web unit test with a scripted transport that refuses a fifth read with `busy`: six concurrent
  `vcsDiff` calls all resolve and never more than four are in flight; a read refused `busy` once resolves on retry;
  a persistently busy read rejects after the bounded attempts.

Gates on the final head: `cargo fmt --all -- --check`, clippy on touched crates and workspace check,
`cargo test -p goat2-memory`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`,
`pnpm check:frontend --changed origin/goat2`, `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2`,
targeted `@goat2/client` and `@goat2/web` unit and browser tests.

## Decisions

- #5745 and #5751 stay with PR #5760 (coordinator decision, 2026-12-13).
- #5736 lists the bad file instead of hiding it: an omitted file would need a new warning field on the wire
  contract, and a listed file shows the person what to fix.
- #5672 is fixed in `@goat2/client`, the one path every web and desktop diff read takes; the host keeps its limits.
  Mobile reads diffs through `packages/client-runtime` (`goat2/gitMethods.ts`, `prMethods.ts`) and is not covered.
- A-gate (independent review, Codex `gpt-6.1-terra` xhigh, on the plan at `9c781311aa`): PASS, no P0/P1. P2s folded:
  the walk also keeps rows under a folder whose entries or an entry's metadata could not be read; a missing worktree
  gets its own copy (only Git's record goes, no snapshot), and the unlinked copy says files Git ignores are left out.
- C-gate (two independent reviews of `e721f0f123`, Codex `xai/grok-4.7` and `anthropic/claude-opus-5-5`, xhigh):
  both PASS, no P0/P1. Folded: one gate per serving machine (a peer's slow reads no longer hold back this host's);
  quick busy retries live in the client only (`backgroundDiff` no longer retries, checkpoint rollback keeps its
  slower outer wait); the gate test now fails without the gate (six sends, none resent) and a test pins per-machine
  gates; a listed external file that cannot be opened keeps its row; a root read failure keeps the last report; a
  damaged episodic shard no longer fails the list; a missing worktree gets missing-folder copy in both steps (its
  forced step says unheld commits are not saved), a refusal with no uncommitted change gets copy about commits no
  branch or remote holds, and the German strings were corrected.
- The gate is first come, first served. Interactive reads keep a slot because the timeline's `backgroundDiff`
  already holds run-scoped background reads to three of the four. A read waiting in the gate or in backoff while the
  connection is down fails as not connected when its turn comes; one that wakes after a reconnect is sent on the new
  connection, which is harmless for a read.
- Dream maintenance still stops on a listed file it cannot decode (`crates/goat2-host-memory/src/memory/dream/maintenance.rs:152`);
  before this change it stopped earlier, at `list_files`. Left as an open gap.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e506909d` | E2E fix bundle lane | #5758 #5736 #5739 #5672 | base `dda50f1b05`, code head `a33c99e5c6` (2026-12-13) |

## Verification Proofs

RED on `dda50f1b05`, GREEN on the fix (each test run with only its fix reverted):

| Issue | Test | RED on base | GREEN |
|---|---|---|---|
| #5758 | `cargo test -p goat2-memory --test memory_v3_external unreadable_folder` | `removed: 1` after a pass with an unreadable subfolder | pass |
| #5736 | `cargo test -p goat2-memory --test store_core invalid_utf8` | `list_files` fails: `InvalidData, stream did not contain valid UTF-8` | pass |
| #5736 | `vitest --project unit MemorySettingsPage.regressions.test.tsx` (list failure) | empty state rendered under the error | pass |
| #5758 | `vitest --project unit MemoryExternalSources.test.tsx` (unreadable code) | generic message | pass |
| #5739 | `vitest --project browser WorktreeTableSection.browser.test.tsx` (light, dark) | unlinked row shows the thread-restore copy | pass |
| #5672 | `vitest --project unit src/host/client.vcsReads.test.ts` (scripted host busy limit) | two of six reads rejected busy; busy read not retried | pass |

Later regression checks, each failing with only its fix reverted: an invalid UTF-8 episodic shard in
`store_core::invalid_utf8...` fails `list_files` without the `episodic.rs` change; `client.vcsReads.test.ts` fails with a
single shared gate (the per-machine test) and with the first gate version (five attempts expected, six sent).

Gates on the final code (`cfe9ecedb4`, then `a33c99e5c6` for the one test-only change after it; the commit after that changes only this devlog):
`cargo fmt --all -- --check` exit 0; `cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0;
`cargo test --locked -p goat2-memory -p goat2-host-memory` 453 passed, 0 failed; `pnpm -r typecheck` exit 0;
`pnpm check:ratchets` exit 0 (`host-core-src-lines` 119652 / 119810, untouched); `pnpm check:i18n` 9 languages,
10413 keys, 0 missing; `pnpm check:frontend --changed origin/goat2` exit 0; `pnpm check:parity` 0 findings;
`node scripts/check-discipline.ts origin/goat2` 0 findings; `pnpm --filter @goat2/client test` 2190 passed; web unit
(`src/host src/timeline src/state src/changes src/settings/memory src/forge src/components/chat`, storage settings)
303 files, 1978 passed; web browser (`src/changes`, checkpoint rollback dialog, worktree table and settings) 32 passed.

NOT RUN: `cargo test -p goat2-host-core` (`list_files` callers there only gain the listed file; workspace clippy covers
the build). NOT RUN: packaged-app E2E on macOS or Windows.

## Open Gaps

- Dream maintenance and task archiving stop on a listed memory file that is not valid UTF-8 (they did before too,
  one step earlier); isolating that file there is a separate change.
- Rows under an external subfolder or file that stays unreadable remain searchable while the source reads Ready (its
  skipped count shows it); they go once a pass can read that path or the source is removed.
- Mobile diff reads (`packages/client-runtime/src/goat2/gitMethods.ts`, `prMethods.ts`) do not go through the new
  gate; a follow-up should give them the same busy handling.
- Removing a missing worktree runs a repository-wide `git worktree prune` (`crates/goat2-host-core/src/worktree/remove_host.rs:430`);
  the copy now says so, and per-entry removal on the host is a separate change.
- Rows beyond the external walk caps (`EXTERNAL_MAX_FILES`, `EXTERNAL_MAX_SOURCE_BYTES`) are still removed on a
  truncated pass; out of scope here.
