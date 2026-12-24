# Artifact library for 100,000 artifacts (host)

## Goal
One host keeps 100,000 artifacts and answers filtered, sorted and searched pages quickly, here and for another machine.

## Baseline & Audit Evidence
- Planned on `4fbf382b32`, rebased onto `9c54699583`.
- Observed: the planner's own index choice sorted in 248 of 504 filter combinations at 100,000 rows.
- Plan audit by an independent Opus 5.6 (high) reviewer: round 1 found 4 P1, all folded into the plan; round 2 PASS.
- Observed: `ui_artifact_version_pins_publish_and_enforce_cap` (`artifacts_ws`) and
  `remote_artifact_commands_and_feed_run_on_owner` (`remote_thread_view`) fail on `4fbf382b32` without this work, both
  with `capability_denied` from `artifact.update`. Inferred: since #7280 a caller without a thread card may not
  change another thread's artifact, and these tests use such a caller. Not changed here.

## Decisions
- Lane brief: 10 GiB default limit as a person's setting, 100,000 artifacts, a copy before Schema 5, `artifact_list`
  unchanged, `host_status.artifactLibrary`.
- Every query names its index. Each index carries all filter columns, because an index without them needed a table
  lookup per rejected row (158 to 220 ms on skewed data in the audit).
- `sort: updated` in `opened` and `archived` uses that view's own time.
- `remoteArtifactLibrary` is a flag of its own: older hosts already send `remoteArtifacts` and do not know the frames.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|

## Verification Proofs
- A1, `cargo test --release -p goat2-host-store --lib library_bench -- --ignored --nocapture`, 7,680 first pages per
  data set over 100,000 artifacts (every view, sort and filter subset, with and without matches):

  | Data | p50 | p95 | p99 | slowest | facets p95 |
  |---|---|---|---|---|---|
  | even | 4.59 ms | 6.83 ms | 7.33 ms | 9.37 ms | 31.4 ms |
  | 90% in one project and thread | 0.67 ms | 7.33 ms | 9.19 ms | 14.05 ms | 30.2 ms |

## Open Gaps
- Web and native mobile do not use the frames yet, so `device-action-and-frame-parity` and `check:parity` fail until
  their lanes land on top.
- Content search is outside the 10 ms gate.
