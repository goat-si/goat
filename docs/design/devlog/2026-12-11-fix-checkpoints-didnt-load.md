# Fix: false "Checkpoints didn't load · Retry" on subagent transcripts and busy hosts

## Goal

The timeline footer banner "Checkpoints didn't load · Retry" (`rollback.checkpoints.failed`, rendered by
`apps/web/src/v1/seam/goat2/timeline/V1ThreadTimeline.tsx`) shows only when a checkpoint list read on a rollback
surface failed for good. The banner must not show on surfaces that offer no rollback, on threads this client has no card for,
or when the host was only busy. A real load failure still fails closed with the banner and disabled Edit from here.

## Baseline & Audit Evidence

Baseline `origin/goat2` d6eb0895143 (2026-12-11).

- Reported (owner): the banner shows when viewing a running remote subagent child thread's transcript.
- Inferred from code, all pinned to d6eb0895143:
  1. `apps/web/src/agents/AgentTranscript.tsx:250` renders `V1ThreadTimeline` with the child's `cwd` and no
     `enableCheckpointRollback`. `V1ThreadTimeline.tsx:495` then defaults rollback on
     (`variant === "thread" && !stopped && cwd`), so every subagent transcript reads the child's turn list
     (`vcs_diff` scope turn). For a remote child the host forwards that read to the owning machine, and any refusal
     there (busy, timeout, workspace checks in `crates/goat2-host-ports/src/ws/remote_panel/validate.rs:53` and
     `:167`) turns into the banner inside the parent's Agents panel, a surface with no Edit from here composer.
  2. `V1ThreadTimeline.tsx:493` counted `card === null` as rollback eligible, so a timeline for a thread this
     client has no card for (a raw child id, a thread not yet created) read checkpoints. The host answers
     `thread_not_found`, and the banner stays until a run ends.
  3. A busy host: `crates/goat2-host-core/src/ws/remote_panel/mod.rs:37` allows 4 peer diff reads at once on the
     owning machine, and `crates/goat2-host-ws/src/ws/connection.rs:83` allows a fixed number per connection.
     `apps/web/src/v1/seam/goat2/timeline/backgroundDiff.ts` retries a busy read only 3 times, 100 and 200 ms apart.
     After that, `useThreadCheckpoints` (`apps/web/src/v1/seam/state/checkpointRollback.ts`) stored the error and
     showed the banner, with no automatic recovery. A running remote child, with inline file diffs and Changes totals
     reading the same machine, hits this limit.
- Already fixed on base (#4684, 9994406121): a turn list that reads `unavailable` for its latest turn
  (`crates/goat2-host-checkpoint/src/checkpoint/lists.rs:291` "This turn has no checkpoint.", `:361`/`:367`
  "could not be taken", `:380` "checkpoint before this turn is missing") still carries `turns` and `hasUndo`.
  The host sets `has_undo` on every read past the repository check (`lists.rs:155`), and the web's
  `diffListAnswered` keeps such a list without a banner. Covered by the guard test "shows no load error when the host
  answers the latest turn has no checkpoint". The Rust side needed no change.
- Unresolved folders: `serve_diff` (`crates/goat2-host-ports/src/checkpoint.rs:70`) answers `unavailable` with
  no turns when the thread's folder cannot be resolved. The thread's index was never read, so this stays a load failure
  (banner kept on purpose).
- Mobile (`apps/mobile`) has no checkpoint load banner or rollback surface; nothing to change.

## Decisions

- The subagent transcript passes `enableCheckpointRollback={false}`. Rollback for a child stays in the child
  thread's own view (`ThreadColumn`, which passes the flag explicitly).
- No card means not eligible: `cardAllowsRollback` requires a card. Once the card arrives the read starts, so a real
  thread only waits for its card.
- Busy is retryable: `useThreadCheckpoints` asks again after `CHECKPOINT_BUSY_RETRY_DELAYS_MS`
  (500, 1000, 2000, 4000, 8000 ms, about 15 s in all) before storing the error. Meanwhile the controls read as checking. A
  host that stays busy past every retry still gets the banner (fail closed). `backgroundDiff` exports
  `isBusyDiffError` so both places use one test.
- Guard test "delays pending controls and never guesses a turn after a slow failure" now waits for the card (real timers)
  before it measures the 300 ms pending delay. It relied on the card-less eligibility removed above. Its assertions are
  unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-checkpoints-didnt-load` | fix-checkpoints lane | web: transcript, timeline eligibility, busy retry | see PR (2026-12-11) |

## Verification Proofs

All runs on the branch working tree over d6eb0895143.

- RED on base sources (fix files stashed, new tests kept): `vitest run` on
  `apps/web/src/v1/seam/goat2/agents/AgentTranscript.checkpoints.test.tsx` and
  `apps/web/src/v1/seam/goat2/timeline/checkpointLoadBanner.test.tsx` -> 4 failed:
  - transcript read the turn list (1 read, expected 0)
  - card-less thread read it (1 read, expected 0)
  - the banner was present at 450 ms after 3 busy answers
  - the fail-closed test needs the exported retry schedule (absent on base)
- Independent review r1 (Codex gpt-6.1-terra, high) of d4d7d94391: P0/P1 count 0, one P2 (Open Gaps 3).
- GREEN: the same two files -> 4 passed. Also the agents folder with the banner test -> 19 files, 123 tests passed.
- Checkpoint, turn diff, background diff, timeline, agents, rollback and BotChat tests (64 files) -> 467 passed after
  the guard test change.
- `apps/web` `vitest run --project unit --project unit-compiled` -> 1050 files, 7343 passed, 1 skipped.
- `apps/web` `pnpm typecheck` (tsc + tsc-v1) -> pass. `pnpm -r typecheck` -> pass.
- `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 problems),
  `node scripts/check-discipline.ts` (0 findings), `node apps/web/scripts/check-v1-graph.mjs` (0 problems) -> pass.

NOT RUN: Rust checks for `goat2-host-checkpoint` (`cargo test`, `clippy`, `fmt`), because no Rust file changed;
`apps/web/e2e/rollback-real-host.real.spec.ts` (needs a real host build; its banner path is the plain load failure,
which still fails closed and is covered by the guard tests); a live repro against a remote machine; web browser project
tests.

## Open Gaps

1. A remote thread whose owning machine refuses its workspace for good (no workspace folder, git root outside the
   workspace) still shows the banner in that thread's own view. The client drops the error code
   (`packages/goat2-client/src/hostClient/frames.ts:155` keeps only the message), so the web cannot yet tell a
   policy refusal from a failed read. Next step: carry `code` on the rejected Error and read `not_allowed` /
   `not_available` answers as "no checkpoints here".
2. The rollback dialog's fresh safety read (`refreshThreadCheckpoints`) does not retry busy answers. Its own
   Retry button covers it; low severity.
3. P2 from review r1 (no P0/P1): in a cold subagent transcript the changed-file cards no longer get the host's
   reverted marks. `apps/web/src/v1/seam/goat2/timeline/turnDiffFromHost.ts` takes those only from the checkpoint
   list, so a child restored from another client reads unreverted until its own view loads the list. Next step: read
   the list in a quiet read-only mode (marks only, no rollback controls, no load banner), or carry the reverted mark on the
   per-turn answer; add a cold-cache test.
