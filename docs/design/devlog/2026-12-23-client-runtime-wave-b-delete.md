# client-runtime wave B: move the last used modules and delete the package

## Goal

Delete `packages/client-runtime` (877 files, 242,219 lines). `apps/web` is its only consumer since #7118 retired the React
Native app. The modules the web still reaches move to `@goat2/client` or into `apps/web`, and code in other packages whose
last caller was client-runtime goes with it.

Out of scope: `packages/shared` modules that lose their last caller (Open Gaps), any behaviour change, any native app file.

## Baseline & Audit Evidence

- Base `origin/goat2` `3a9bd6149d` (2026-12-23), after #7104, #7106 and #7118. Work class C3: package boundaries.
- Observed with an import graph over every tracked JS and TS file (static, dynamic, `vi.mock`, and relative paths): 72 modules of
  the package are imported from outside, all from `apps/web`. `apps/desktop` and the other packages import none. Production code
  reaches 85 files: 52 forwarders and 33 with code. The two outside mentions in `scripts/` are test strings.
- `pnpm check:ratchets` fails on the base already: 10 orphaned exports in `runtime/state/{providerInstanceDisplay,
  subagentRuntime}.ts`, left when #7118 removed the callers of code #7104 had just moved. This branch removes them.
- A trial deletion that kept only the 33 files made `audit-unwired-seams` report 165 new items: 163 orphaned exports, nearly all
  in `@goat2/client`, and two wire tags whose only TypeScript reader was the package (`phone_alert`, `subscribe_fleet_summary`).
- No Rust, Swift or Kotlin build or test reads a file of the package. The mentions there are source comments.

## Decisions

### Homes

| Module | New home | Change besides imports |
|---|---|---|
| `state/{cloudTask,contextWindow,fleet,fleetHeat,itemSupport,launchFold,models,projectGrouping,subagentDisplay,threadExecution,threadListPriority,threadSettled,threadWorkflows,turnItemPresentation}` | `packages/goat2-client/runtime/state/` | none planned |
| `state/threadInbox` | `packages/goat2-client/runtime/state/` | `createInboxReturnTracker` takes `timers`, as `createDuoControl` does (Zone B has no timer globals) |
| `state/hubFleet`, `hubDevices` | `packages/goat2-client/runtime/` | `hubFleet` keeps what `hubDevices` reads |
| `mediaSource`, `work-log/{computerUse,itemDetail,presentation,turnItemEntry}` | `packages/goat2-client/runtime/` | none planned |
| `assemblyHighlighting`, `state/attachmentUploadRegistry`, `work-log/fileChangeDiff` | `apps/web/src/lib/` (their callers are in the kit layer) | none |
| `work-log/{embeddedScripts,userInput}`, `state/commandOutput` | `apps/web/src/timeline/` | none |
| `pullRequestMarkdown` | `apps/web/src/forge/` | none |
| `state/threadSearch` | `apps/web/src/threads/` | none. It needs `@goat2/shared/paletteSearch` (1260 lines), which Zone B refuses |
| `device/{stream,frame}` | none | the web already runs its own copies in `apps/web/src/device/` |
| `state/threadSort`, `errors/{index,transport}` | none | callers name `@goat2/client/thread-sort` and `@goat2/client/safe-error-log` |

Zone B refuses `@goat2/shared`, so what the moved files read there moves to `packages/goat2-client/runtime/shared/` and the old
path re-exports it, as #7106 did: `threadLaunchState`, `quotaVerdict`, `orchestrationV2PendingBackgroundWork`,
`orchestrationV2ManualContinuation`, `commandOutput`, the tool-activity readers of `toolActivity` and `formatTokens`.

### Rules

- Callers name the new path. No forwarder replaces the package.
- An export only tests call is removed with those tests. An export the deletion orphans is removed. A file with no production
  caller left is deleted with its test. The unwired-seams baseline only goes down.
- A test of code that survives moves next to that code. A test that also drives deleted code is trimmed to the surviving cases.
- The forwarder binding test keeps covering `packages/shared` from there.
- `phone_alert` and `subscribe_fleet_summary` are used by the native apps. The audit gets a list of frames only the native apps
  use, and it checks that a native source file still names each one.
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

Pending.

## Open Gaps

Pending.
