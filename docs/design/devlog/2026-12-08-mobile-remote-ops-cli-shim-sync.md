# Mobile remote thread ops and CLI shim sync (lane FIX-MOBILE-REMOTE-OPS-AND-SHIM-SYNC)

## Goal
Fix two findings of the same-Pen unified UX audit. P1-3: the phone refused remote thread actions that the paired
host already forwards over Pen 2. P1-6: the desktop app never repaired `~/.local/bin/{goat2,goat2-host,goat2-pen}`,
so after moving from GOAT 2 (Dev) to GOAT 2 (Nightly) the CLI kept running the Dev app's binaries.

## Baseline & Audit Evidence
- Baseline `origin/goat2` f98ed2aaa4 (2026-12-08).
- Inferred from code: the audit named `packages/goat2-client/src/wire.ts` and `apps/mobile/src/lib/goat2/commandMethod.ts`; the
  cited lines are in `packages/v1/client-runtime/src/goat2/wire.ts` and `commandMethod.ts` (the phone's wire).
- Inferred: the phone wire kept no `remoteSideChatFork`, `remoteMoreThreadCommands` or `remoteComputerUse` from
  `host_status`, so `scopeRemoteThreadCommand` (every `wire.command`) refused fork, held-turn stop, goal control,
  pinned reorder and computer-use apps on a remote thread. `dispatchGoat2Command` passed a shorter flag set again and
  did not forward `thread.pin.reorder`; `stopGoat2HeldTurn` refused every remote thread.
- Inferred: `controlGoat2Goal` pre-decoded the remote id and set `machine` itself, which skipped the gate: an older
  host got `goal_control` with a machine it ignores, for a thread id it may also have locally.
- Inferred: web keeps the full set (`apps/web/src/host/client.ts` remoteThreadCapabilities) and maps a remote fork's
  answer to the machine-scoped id (`apps/web/src/v1/seam/goat2/forkOperation.ts`).
- Inferred: `syncCliShims` (`apps/desktop/src/cliShim.ts`) had no production caller; `main.ts` only inspected and logged.

## Decisions
- One capability record (`remoteHostCapabilities` in the phone wire) feeds both the wire gate and the dispatch gate.
- Remote ops are not hard refused any more; `REMOTE_THREAD_OPS` decides, so an older host gets the shared refusal text
  and nothing is sent. `goal_control` now goes through the same gate.
- A remote fork answers `goat2-remote:<node>:<fork id>`, as web does. The response fork button and `/fork` show for a
  remote thread only when the paired host sends `remoteSideChatFork` (kept per environment like `remotePanels`).
- The phone sends `list_desktop_apps` (host level) and a path-only `remove_worktree`; no phone UI sends the
  thread-scoped computer-use frames yet. Their remote forwarding is fixed and tested at the wire.
- CLI shims, channel order Dev < Nightly < Release: a stale link is replaced when it dangles or points into a GOAT 2
  app of the same or a lower channel (an older path of the same channel included). A live link into a higher channel's
  app, or outside any GOAT 2 app (a hand build, another install), is kept with a log line. Regular files and a running
  service host stay untouched (unchanged guards).
- Review round 1 (P1): inspecting every link and then renaming over it let two apps starting together (or a file
  installed meanwhile) be overwritten. Each sync now holds a lock file in the bin folder (exclusive create, taken over
  after 2 minutes) from inspection to its last write. A missing link is created without replacing anything that
  appeared since, and a stale link is replaced only while it still has the text inspection read.
- The startup sync runs once per run on host ready, only for a packaged macOS app outside App Translocation. Linux
  only logs; Windows and unpackaged runs do nothing. Dev bundles no goat2-pen, so it never links that one.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_mobile_remote_ops_and_shim_sync` | lane FIX-MOBILE-REMOTE-OPS-AND-SHIM-SYNC | client-runtime wire, mobile fork, desktop CLI shims | see the PR head (2026-12-08) |

## Verification Proofs
On the branch head (2026-12-08):
- New client-runtime tests (`commandMethod.test.ts`, "remote ops behind ...") failed 6/6 before the change and pass after.
- New mobile test (`threadForkChoices.test.ts`) failed 3/3 without `remoteThreadForkAllowed` and passes after.
- Round 1 fix: the three concurrency tests in `cliShim.test.ts` fail 3/3 on the round 1 code and pass after.
- New desktop tests (`cliShim.test.ts`) fail against the old `cliShim.ts` and pass 16/16 after (with the concurrency tests).
- `pnpm exec vp test run src/features/threads/threadForkChoices.test.ts src/colorClassCoverage.test.ts src/reactCompilerCoverage.test.ts` (apps/mobile): 3 files, 1675 tests passed.
- `tsc --noEmit` in apps/mobile and packages/v1/client-runtime, `tsc -p tsconfig.json` in apps/desktop: exit 0.
- NOT RUN: a live phone against a host with the new flags, and a packaged Nightly launch on macOS (lane VM is Linux).
