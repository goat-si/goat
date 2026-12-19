# Native iOS Threads: pass 15 read fixes

Lane S3, branch `goat2_nt_ios_s3i_threads_pass15`, stacked on #6728 (`fcff682322`) until it lands.

## Rows

| Row | Red | Fix | RN source |
|---|---|---|---|
| P15C-01 a Woke dismiss without a wake time visits nothing | 74f3831fa4 | 522d4e2afc | thread-list-v2-items.tsx:562-563 |
| A new preview client never inherits a freed client's list state | c6a81251f8 | 0b91c146a8 | (shell lane finding) |
| P15C-02 Priority reads visit at the latest wake of any shown row | 5895e76845 | 3910419a9d | thread-list-v2-priority-header.tsx:49-59 |

- P15C-01: RN's `handleAcknowledgeWoke` returns when `wokeAt` is null. Native did the same visit with `visitedAt` nil
  (now), which also read any later completion. The Woke label stays tappable, as RN's pressable does.
- `PreviewThreadListState` was keyed by `ObjectIdentifier(client)`. A freed client's address is reused, and the P15C-01
  test first failed for that reason (it saw an earlier test's visit). Entries now hold their client weakly, a mismatch
  makes a new state, and dead entries are pruned. The test presents a new client under a released client's key
  (`state(forKey:client:)`), which is what a reused address gives, and checks the state by identity: a fresh, empty
  state, and the released state freed. With the old address-only lookup it fails on every run; it has no skip. The
  first red test (c6a81251f8) looped over allocations and skipped when no address was reused; the coordinator asked
  for this deterministic form instead.
- P15C-02: the visit time is the latest wake still ahead of now over every row the Priority header shows, as RN's
  `run` loops over all `rows`, not only the marked ones.

## Verification

- Merged with trunk eff3c556a8 (#6728). `swift test -j 4` (package, macOS host): 2203 XCTest tests, 56 skipped, 0
  failures; 366 Swift Testing tests passed. `swift build -Xswiftc -warnings-as-errors`: Build complete.
  check-discipline: 0 findings.
- Evidence: headless `ThreadsTabSnapshotTests` on GOAT Dev iPhone through `apps/mobile-ios/scripts/with-sim-lock.sh`.
- NOT RUN: VoiceOver on a device; interactive simulator capture through Phone Use (`device_access_disabled`).
