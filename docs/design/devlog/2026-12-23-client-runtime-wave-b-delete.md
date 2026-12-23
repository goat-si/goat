# client-runtime wave B: move the last used modules and delete the package

## Goal

Delete `packages/client-runtime` (877 files, 242,219 lines). `apps/web` is its only consumer since #7118 retired the React
Native app. The modules the web still reaches move to `@goat2/client` or into `apps/web`, and code in other packages whose
last caller was client-runtime goes with it.

Out of scope: any behaviour change and any native app file.

## Baseline & Audit Evidence

- Base `origin/goat2` `3a9bd6149d` (2026-12-23), after #7104, #7106 and #7118. Work class C3: package boundaries.
- Observed with an import graph over every tracked JS and TS file (static, dynamic, `vi.mock`, and relative paths): 72 modules of
  the package are imported from outside, all from `apps/web`. `apps/desktop` and the other packages import none. Production code
  reaches 85 files: 52 forwarders and 33 with code. The two outside mentions in `scripts/` are test strings.
- `pnpm check:ratchets` fails on the base already: 10 orphaned exports in `runtime/state/{providerInstanceDisplay,
  subagentRuntime}.ts`, left when #7118 removed the callers of code #7104 had just moved. #7131 removed them on `goat2`, and this branch
  picked that up in a merge.
- A trial deletion that kept only the 33 files made `audit-unwired-seams` report 165 new items: 163 orphaned exports, nearly all
  in `@goat2/client`, and two wire tags whose only TypeScript reader was the package (`phone_alert`, `subscribe_fleet_summary`).
- No Rust, Swift or Kotlin build or test reads a file of the package. The mentions there are source comments.

## Decisions

### Homes

| Module | New home | Change besides imports |
|---|---|---|
| `state/{cloudTask,contextWindow,fleet,fleetHeat,itemSupport,launchFold,models,projectGrouping,subagentDisplay,threadExecution,threadInbox,threadListPriority,threadSettled,threadWorkflows,turnItemPresentation}` | `packages/goat2-client/runtime/state/` | exports without a caller removed |
| `hubDevices` | `packages/goat2-client/runtime/` | exports without a caller removed |
| `mediaSource`, `work-log/{computerUse,itemDetail,presentation,turnItemEntry}` | `packages/goat2-client/runtime/` | exports without a caller removed |
| `assemblyHighlighting`, `state/attachmentUploadRegistry`, `work-log/fileChangeDiff` | `apps/web/src/lib/` (their callers are in the kit layer) | none |
| `work-log/{embeddedScripts,userInput}` | `apps/web/src/timeline/` | `userInput` is named `workLogUserInput` |
| `pullRequestMarkdown` | `apps/web/src/forge/` | none |
| `state/threadSearch` | `apps/web/src/threads/` | exports without a caller removed. It needs `@goat2/shared/paletteSearch` (1260 lines), which Zone B refuses |
| `goat2/testing/{hostDouble,longThreadFixture}` | `apps/web/src/perf/testing/` | none |
| `device/{stream,frame}`, `state/commandOutput` | none | the web already runs its own copies |
| `state/{threadSort,hubFleet}`, `errors/{index,transport}` | none | callers name `@goat2/client/thread-sort` and `@goat2/client/safe-error-log`; nothing reads `hubFleet` |

Non-null assertions in the moved files are rewritten with the same results (most through `entryAt`), because the exemption for
lifted files does not follow them to their new homes.

Zone B refuses `@goat2/shared`, so what the moved files read there moves to `packages/goat2-client/runtime/shared/`. The old path
re-exports `orchestrationV2PendingBackgroundWork`, `quotaVerdict`, the tool labels of `toolActivity` and `formatTokens`, as #7106
did. `orchestrationV2ManualContinuation` and `pairingCode` had no caller left and are deleted.

### Rules

- Callers name the new path. No forwarder replaces the package.
- An export only tests call is removed with those tests. An export the deletion orphans is removed. A file with no production
  caller left is deleted with its test. The unwired-seams baseline only goes down.
- A test of code that survives moves next to that code. A test that also drives deleted code is trimmed to the surviving cases.
- `createInboxReturnTracker`, `sortInboxThreadsByReturn` and `sortWorkingThreadsBySend` had no production caller and are deleted.
- Six client parity pairs from #7133 lost their TypeScript side. Four had vectors, which move unchanged to
  `crates/goat2-client-core/tests/fixtures/native-rules.json` and are replayed by `native_rules_golden.rs`. The web's own default
  branch confirmation and history page sizes are named in `counterpartElsewhere`.
- The forwarder binding test keeps covering `packages/shared` from there.
- `phone_alert` and `subscribe_fleet_summary` are used by the native apps. The audit gets a list of frames only the native apps
  use, and it checks that an iOS or Android source file still
  names each one. The shared Rust core does not count, because its tables name every frame.
- The `rpc-protocol-racefirst-pull` perf guard scanned one file of the package and goes with it.
- `client-runtime-nonshim-prod-files` stays as a guard with ceiling 0, so a file added at the old path fails.
- Comments and docs that point to the package as current code are corrected. Dated records (devlogs, lane reports, provenance rows,
  native source comments naming where a port came from) keep the historical path.
- `TurnThreadCards.tsx` gets one import path change. `TimelineUserMessageRow.tsx`, `composerUnifiedMentions.ts` and
  `botChatRows.ts` are not touched.

### Wiring

| Moved slice | Logic | Host | Client | App |
|---|---|---|---|---|
| Thread models, settling, inbox, launch fold, list priority | `runtime/state/*` and their tests | unchanged | `apps/web/src/{sidebar,components/sidebar,state}` | sidebar unit tests, bundle check |
| Execution, context window, cloud task, workflows | `runtime/state/*` and their tests | unchanged | `session-logic.ts`, `composer/`, `lib/contextWindow.ts`, timeline | composer and timeline unit tests |
| Work log | `runtime/work-log/*` and their tests | unchanged | `session-logic.ts`, `components/chat/`, `timeline/` | timeline unit tests |
| Fleet and heat, hub devices | `runtime/state/fleet*`, `runtime/hubDevices` and their tests | unchanged | `fleet/fleetAdapter.ts`, `components/fleet/` | fleet unit tests |
| Web-only modules | `apps/web/src/{lib,timeline,forge,threads}` and their tests | unchanged | same folders | web unit tests, bundle check |
| Native-only frames | none | `goat2-host-ws`, unchanged | `apps/mobile-ios`, `apps/mobile-android`, unchanged | audit list |

### Work phases

1. Move the shared leaves and the 22 Zone B modules with their tests, then the web-only modules, then repoint every caller.
2. Delete the package and its entries in manifests, lockfile, workflows, scripts, lint rules and allowlists.
3. Remove what the deletion orphaned, until the audit reports nothing new.
4. Verify on the final head, review, deliver.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/delete-client-runtime-wave-b` | wave B lane | this slice | open (2026-12-23) |

## Verification Proofs

Run on 2026-12-23 at `7411c803c6` (base `b1ce71ef16`) with Node 26.12.1 on Linux, unless a row names another commit. The commit after it
changes only this file.

| Check | Result |
|---|---|
| `pnpm check:ratchets` | exit 0. `client-runtime-nonshim-prod-files` 0 / 0 (was 311), `v1-seam-pkg-v1-imports` 31 / 31 (was 68), no ceiling raised |
| `pnpm check:frontend --changed origin/goat2`, `check:i18n`, `check:parity`, `lint:oxlint` | exit 0 each |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| `pnpm -r typecheck` | every package passed except `apps/web`, which the kernel killed for memory. `pnpm --filter @goat2/web typecheck` alone then exited 0 |
| `@goat2/client` tests | 302 files, 3708 tests passed |
| `@goat2/shared` tests | 120 files, 1733 tests passed |
| `@goat2/desktop` tests | 2259 passed, 8 skipped, 0 failed, with `NODE_DISABLE_COMPILE_CACHE` unset. The compile cache tests fail when a shell sets it |
| `@goat2/web` unit tests, at `486cd4521d` | 10211 passed, 3 skipped, 1 failed: a 5 s timeout in `BotChatFind.test.tsx`, which passed 3 of 3 runs alone. The next commit changes one `@goat2/client` test |
| `check-entry-bundle.mjs` after a fresh build | passed. Entry JS 1,385,959 B gzip against the 1,500,000 B target |
| `checkDraft` of `check-release-upgrade.mjs` | passed for the four release tags the script samples |
| `cargo test -p goat2-client-core` for `native_rules_golden`, `client_rules_golden`, `runtime_rules_golden`, `indexes_parity` | passed before the first merge commit. Only a comment in `native_rules_golden.rs` changed after |
| Independent review (Opus 5.6, high) | 0 P0, 0 P1 in two rounds. Seven P2 in round 1 and one in round 2, all fixed |

- NOT RUN: the host half of `check-release-upgrade.mjs`. It needs a built `goat2-host`, and no host code changes here.
- NOT RUN: `cargo test --workspace` and Clippy. The machine has no kache, so `scripts/disk-preflight.sh` refuses heavy builds.
- NOT RUN: browser and Playwright suites.

## Open Gaps

- Native bug recorded by #7133, not fixed here. A child row on the phone is not told when only `persistencePausedRunId` changes,
  because `view_equal` in `crates/goat2-client-core/src/indexes/card.rs` does not compare it. The fix adds the field to `ChildCard`
  and to its UniFFI record in `goat2-client-ffi`, and changes the generated Swift and Kotlin bindings.
- `card-indexes.json` was written by the deleted TypeScript registry. It is now a frozen fixture that only the Rust test reads.
- `isSidebarThreadWorking` in `apps/web/src/components/Sidebar.logic.ts` has no caller outside tests, as on the base.
