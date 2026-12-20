# Native iOS Threads tab: pass 9 follow-up and live-run rows (s3d)

Branch `goat2_nt_ios_s3d_threads_pass9`, stacked on #6659 and merged with trunk e0c1aa5567 (which carries #6659).
RN reference `origin/goat2`.

## Rows (red commit, then fix commit)

| row | red | fix | RN source |
|---|---|---|---|
| P9T1-02 Machines sheet pick resets the window | 31682cf5d7 | 92de21beba | `usePagedThreadList.ts:79-83` |
| P9T1-03 view model starts on the shared pick | 873b7733d9 | 8f3054028f | `home-list-options.ts:61-94` |
| Row origin prints the folder before a renamed title | 8feceb4d27 | 2c4ebdd563 | `thread-list-v2-row-meta.tsx:119`, `homeThreadList.ts:170-180` |
| GOAT Bot threads hidden unless shown | 2da63fbafc | d7aa47f971 | `goatBotThreadVisibility.ts:17-24`, `visibility.ts:51-55,75-88,196-205`, `threadListV2.ts:490-495` |
| Row leads with the provider, not a GOAT glyph | 046597281d | df4a54caef | `thread-list-v2-items.tsx:1045-1081` |

## Decisions

- The page window keeps the machine and project scope it grew in (RN `budget`); a window from another scope reads as
  10, and the tab syncs it when the scope changes, so every route that changes the scope resets it.
- GOAT Bot threads are hidden by id (conversation and worker prefixes) while not searching, unless the device's
  `showGoatBotThreads` is on. RN's record-based rule needs `botSession`, `botWorkKind`, `launchedBy` and lineage,
  which `ThreadSummary` lacks.
- The live run's "jun · Demo Mac" subtitle is the row origin: the folder label of the bot thread's project workspace
  root (the host home folder, `FfiProjectRecord.workspace_root` joined into `projectWorkspaceRoot`) and the machine
  name. RN prints the same folder for such a project; hiding GOAT Bot threads removes it from the default list.
- The row's leading mark is the provider glyph (`ThreadSummary.providerID`) or nothing. `FfiThreadSummary` has no
  provider, so Preview leaves it empty and rows show no mark until the client sends one.

## Missing client fields

- `providerID`: the thread's provider driver (RN `runtime.providerInstanceId ?? modelSelection.instanceId` resolved
  to its driver).
- Bot ownership: `botSession`, `botWorkKind`, `launchedBy` and lineage (parent thread, relationship, side chat of).

## Verification

- `swift test -j 4` (package, macOS host, merged head bf122bab27): 1709 tests, 38 skipped, 0 failures.
- NOT RUN: interactive simulator capture through Phone Use (`device_access_disabled`); a run against a live host.
