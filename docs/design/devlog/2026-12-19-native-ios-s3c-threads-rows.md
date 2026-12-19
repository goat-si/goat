# Native iOS Threads tab: pass 8 rows from the first live host run (s3c)

Branch `goat2_nt_ios_s3c_threads_rows`, cut from `origin/goat2_native_ios_trunk` 49640fb07a and merged with
8822a81b55 (which carries #6632). RN reference `origin/goat2`. Coordinator ruling: the client hands over values and
the screen makes the text, as RN does.

## Rows (red commit, then fix commit)

| row | red | fix | RN source |
|---|---|---|---|
| L8-03 8-case row status, words and icons | 930db58a04 | a0ad48bacb | `thread-list-v2-row-meta.tsx:23-66`, `threadListPriority.ts:36-64,164-185` |
| L8-02 project folder label, never an id | 26cc72adab | 0ffd576ecf | `folderPlacement.ts:55-71`, `thread-list-v2-row-meta.tsx:113-126` |
| L8-06 row time from a date on a minute clock | 154865a65b | 3c5df2f919 | `lib/time.ts:13-45` |
| P6G4-12 pull request badge and its routes | a30986d1a6 | 4259dde8e3 | `thread-pr-presentation.ts:64-136`, `threadPullRequests.ts:145-308`, `use-open-thread-pull-requests.ts:13-38` |
| Preview threads in the live client's shape | abb404f4cd | 86c9b1827c | pass 8 slice L item 4 |

## Fields the client must send (`ThreadSummary`)

- `status`: `FfiThreadSummary.status` (8 cases). Test the `needsYou` value, not key presence (client half of L8-03).
- `projectID`: `FfiThreadSummary.project_id`; `projectTitle` and `projectWorkspaceRoot`: `FfiProjectRecord.title`
  and `workspace_root`, joined by environment and project id. Leave them nil when the record is missing.
- `updatedAt`: `FfiThreadSummary.updated_at_ms` as a `Date`.
- Linked pull requests: `FfiThreadSummary` has none, so the list loads each listed thread's links through
  `loadThreadLinkedPullRequests`. Missing host field: the links on the list summary (RN thread shell `pullRequests`).
- `machineName` is the joined machine record name; `previewText` has no FFI source and stays empty.

## Decisions

- `runState` is derived from `status` so other features keep compiling; callers that know only a run state map onto
  the status. `updatedRelativeLabel` is removed (only Threads read it).
- `projectName` stays for other features. Preview fills it with the joined project title, or the project id when
  the record is missing, as the live client does; Threads no longer prints it.
- The filter keys on the project id and shows the folder label; a project with only an id is not offered.
- SF Symbols has no draft or closed pull request glyph, so the badge uses `arrow.triangle.pull` and shows state by
  tint (native look deviation). The badge shows only when the navigator can open its route.
- Not ported: RN's Working and Waiting durations and the Goal label (no run start or goal data on the summary),
  the settled-row timestamp (no settled time), and chain order by link time for several open chains (native links
  carry no link time; the newest update wins).

## Review round 1 (codex gpt-6.1-terra xhigh, head a7c587edfe): FAIL, fixed

- P1 the badge read `ThreadSummary.pullRequests`, which `FfiThreadSummary` does not have, and Preview invented
  them: the field is gone, the list loads links per thread through the client's call, and Preview's call returns a
  thread's own links only (it fell back to another thread's). Red f38d274e99, fix 246096c1a1.
- P2 fixed (red 4148b3d4eb, fix b796b1a4d7): the project key is environment and project id; the row time redraws
  when its label next changes; the badge's touch target grows 10 pt into the row padding.
- P2 fix-forward: the Woke label with its dismiss tap and the queued-message icon on the row
  (`thread-list-v2-items.tsx:1095-1135`).

## Review round 2 (same reviewer, head 7e368ab82a): FAIL

- New P1 fixed (red e6be34f048): the links reloaded only when the thread ids changed. refreshRowData now reads
  lifecycle and links on a workspace update (hostRevision) and on every refresh.
- P1 "no live implementation of loadThreadLinkedPullRequests": disputed. No live client is linked on the trunk and
  every protocol call throws by default, the workspace snapshot included; the live client lane implements the call.
  A failed load shows no badge (fail closed).
- Woke and queued indicators stay fix-forward. Repository rule: at most two review rounds.

## Fix-check (same reviewer, head 87a2023937): FAIL, fixed

- The stale-badge P1 was not resolved by workspace updates alone: a link made in the thread pull request sheet
  changes only the client's links. Closing a sheet or popping a pushed screen now reloads the row data (red
  9ccd68a4c8).
- (a) Nothing outside Threads depends on the removed label or a stored runState; MachineFormFactor reads runState.
- (b) Priority matches RN; a waiting runtime no longer ranks a Request thread. RN's exclusion of remote delegated
  children is not ported: the summary has no lineage.

## Verification

- `swift test` (package, macOS host, merged head): 1618 tests, 33 skipped, 0 failures (merged with trunk 106f40ee36).
- `swift build -Xswiftc -warnings-as-errors`: exit 0.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Headless `UIHostingController` renders on the iPhone simulator, Light and Dark.
- NOT RUN: interactive simulator capture through Phone Use (`device_access_disabled`); a run against a live host.
