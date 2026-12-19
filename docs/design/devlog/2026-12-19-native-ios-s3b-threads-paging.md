# Native iOS Threads tab: pass 7 paging, search and refresh (s3b)

Branch `goat2_nt_ios_s3b_threads_paging`, cut from `origin/goat2_native_ios_trunk` 362978e101 and merged with
c7e0d268dd. RN reference `origin/goat2` 17535a5d70 (PR #6443 moved the RN thread list onto the Rust card indexes).
Audit source: iOS parity pass 7, rows R7-07, R7-08, R7-09 and P7T2b-05, plus "page 1 keeps needs-you and running".

## Rows and commits (red first, one pair per row)

| row | red | green | RN source |
|---|---|---|---|
| R7-07 paging, 10-row window, footer | 0ec343196d | 181be047c4 | `usePagedThreadList.ts:204-260`, `useThreadListV2.ts:157-170`, `projectThreadWindow.ts` |
| Page 1 keeps needs-you and running | ffc4ba8a51 | 26dd3f4d59 | `rustShellQueries.ts:710-757`, `threadListV2.ts:530-553` |
| R7-08 search pages, exact title, fallback | 3c711bb8e8 | 6c513b4faf | `usePagedThreadList.ts:201-257`, `threadListV2.ts:556-568,621-670` |
| R7-09 same-scope refresh keeps the page | 5a0402d121 | 97cbb13748 | `useRustShellQueries.ts:350-363,443-450`, `useThreadListV2.ts:292-296` |
| P7T2b-05 Terminals compose without a launcher | d5933707cc | 8b36ee77af | `WorkspaceMuseDock.tsx:149-152` |

## Decisions

- Native has no on-device card index. `ThreadListPager` pages `GoatCoreClientProtocol.searchThreads` with RN's
  budget: `max(50, limit + 50)` rows, 50 more per Show more, following the cursor until the budget is met or a page
  adds nothing new. A client that cannot answer leaves the list empty with "Load failed · Retry" (fails closed).
- The first browse page adds up to 512 `.needsApproval` and 512 `.running` threads on the chosen machine. The
  host has no needs-you index, so `.needsApproval` stands in for it. Pending input and child attention are not
  in `ThreadSearchQuery`.
- Search uses the same pager with the trimmed query. One host call stands in for RN's two paths (local FTS5 titles
  and server message hits), so rows the palette scoring rejects list after the ranked rows in host order, and the
  host page stays when the scoring matches nothing. The palette ranking already puts an exact title first; the
  exact-title test is a guard, and the host's page order is the host's.
- The project filter stays local because `ThreadSearchQuery` has no project scope.
- The fleet machine selection (`workspace.fleetUI.selectedEnvironmentId`) is wired by the fleet lane, per the
  coordinator; this branch leaves `ThreadsViewModel.selectedMachineID` on the list preference.
- The New terminal launcher belongs to the terminal launcher lane. Setting `WorkspaceViewModel.newTerminalAction`
  turns on the dock pill (`WorkspaceAccountMenu.swift`) and the roster's New terminal together.

## Missing host calls (for the Rust FFI owners)

- Card-index query with RN's filter: project scope, `needsYou` and `running` flags, title-folded exact-first
  ordering (RN `queryRustShellThreadPage`, `rustShellQueries.ts:622-757`).
- Separate local title search and server message search with match provenance (RN `rustQuery.searchFiltered` and
  `matchedThreadKeys`, `threadListV2.ts:556-568`).
- `shellSummary` totals for the continuation-page active exclusion (`rustShellQueries.ts:759-777`).

## Verification

- `swift test -j 4` (package, macOS host, merged head): 1374 tests, 31 skipped, 0 failures.
- `swift build -Xswiftc -warnings-as-errors`: exit 0.
- `NativeDesignGateTests` and `DesignTokenInvariantsTests`: passed in the full run.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Headless `UIHostingController` renders on the shared iPhone simulator, Light and Dark, including search with
  Show more and Load failed · Retry.
- NOT RUN: interactive simulator capture (swipe, long-press) through Phone Use (`device_access_disabled`).

## Review round 1 (codex gpt-6.1-terra xhigh, head 78a565c3d5): FAIL, fixed

- P1 "no production host": disproved for this slice. `UnconfiguredGoatCoreClient` throws for every call, the
  workspace snapshot included (`Protocols/GoatCoreClientProtocol.swift`), so the packaged app shows no workspace
  until the FFI client is linked; the tab fails closed like every other feature.
- P1 the page did not follow workspace changes: `noteWorkspace` bumps `hostRevision` in the request key when the
  workspace's threads change (RN `storeRevision`, `useRustShellQueries.ts:360-363`).
- P2 fixed: the active union walks the cursor; a new scope shows no rows and reads Loading before its load starts;
  a cancelled response is dropped; a machine or project change resets the window; an unfinished host page counts
  as one row in Show more (the R7-07 and R7-08 count expectations written on this branch were wrong and changed
  from 70 and 20 to 51 and 1).
