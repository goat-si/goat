# Native iOS Threads tab: row meta line and pager budget scope (s3e)

Branch `goat2_nt_ios_s3e_threads_row_meta`, stacked on #6671 (`goat2_nt_ios_s3d_threads_pass9` at 5f21957922).

## Rows (red commit, then fix commit)

| row | red | fix | RN source |
|---|---|---|---|
| PR badge at the trailing edge of the meta line | 1efadb62bb | e3f0a6842b | `thread-list-v2-items.tsx:987-1262` |
| Project change asks for the base page (review P2 on #6671) | 010382b8d3 | 9d75e92f87 | `useRustShellQueries.ts:338-359` |

## Pass 10 rows (red, then fix)

| row | red | fix | RN source |
|---|---|---|---|
| P10CD-01 host-scoped GOAT Bot ids | 36d2b11ed4 | ed3081fb3d | visibility.ts:51-55,196-205 |
| P10O2-01 only hidden bot threads read as no threads | a7d4115ee3 | 6538555cdd | visibility.ts:75-88,127-158,196-226 |
| P10T2-01 a stale project key never prints an id | 102df50bd7 | bae2dba921 | folderPlacement.ts:58-71 |
| Machine label only with several machines or a remote one | 882a6d1157 | 591b72c2ed | threadMachine.ts:32-37, HomeScreen.tsx:701-706 |
| P10T2-02 PR badge as the row's VoiceOver action | a6fba13240 | e9dab55dd7 | thread-list-v2-items.tsx:588-595,1286-1297 |

P10O2-01 needs these ThreadSummary fields from the FFI for RN's record rule: launchedBy (kind, threadId,
environmentId, via, workKind; a promoted worker stays listed), botSession, botWorkKind, lineage (parentThreadId,
relationshipToParent) and sideChatOf (descendants), plus the Bots fold's running coding rows.

P10T2-02 follows RN: the row is one accessible element and the badge is its openPullRequests action, because
VoiceOver cannot focus buttons inside the accessible row. The row opens on tap and is not a Button, so the badge's
Button is no longer nested.

## Notes

- The keeper's walk on GOAT Dev iPhone (trunk be027a7443) tapped the middle of the Keychain row and opened the pull
  request: the badge followed a short origin inline, and RN's 10 pt touch target covered the row's centre. The
  origin now takes the flexible leading space, then the badge, then the machine label, as RN lays the meta line
  out; the touch target is unchanged.
- The UUID-shaped project title stays unprinted on the row (review P3 on #6671), under the never-print-an-id rule.

## Verification

- `swift test` (package, macOS host): 1718 tests, 38 skipped, 0 failures.
- NOT RUN: interactive simulator capture through Phone Use (`device_access_disabled`); a run against a live host.

## Review round 1 (codex gpt-6.1-terra xhigh, head 34ee945bdd): FAIL, fixed

- P1: a project change at the default window kept pageRequestKey while pagerScope changed, so the list sat on a
  stale page reading Loading. The key now carries the project (red baeeac1ff0, fix eb14b92000).

## Review round 2 (same reviewer, head 10929a5259): PASS

- No P0/P1. P2 fix-forward: a nil project and a literal `*` project name share one request key string.

## Verification after merging the trunk (2127a7ccce, trunk with #6671)

- `swift test -j 4` (package, macOS host): 1848 tests, 40 skipped, 0 failures.
- `swift build -Xswiftc -warnings-as-errors`: Build complete, exit 0.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
