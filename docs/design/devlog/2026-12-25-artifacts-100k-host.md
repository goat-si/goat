# Artifact library for 100,000 artifacts (host)

## Goal
One host keeps 100,000 artifacts and answers filtered, sorted and searched pages quickly, here and for another machine.

## Baseline & Audit Evidence
- Planned on `4fbf382b32`, rebased onto `9c54699583`.
- Observed: the planner's own index choice sorted in 248 of 504 filter combinations at 100,000 rows.
- Plan audit by an independent Opus 5.6 (high) reviewer: round 1 found 4 P1, all folded into the plan; round 2 PASS.
- Observed: `ui_artifact_version_pins_publish_and_enforce_cap` (`artifacts_ws`) and
  `remote_artifact_commands_and_feed_run_on_owner` (`remote_thread_view`) fail on `4fbf382b32` without this work, both
  with `capability_denied` from `artifact.update`. Another lane fixes them (reported by the coordinator, 2026-12-25). Inferred: since #7280 a caller without a thread card may not
  change another thread's artifact, and these tests use such a caller. Not changed here.

## Decisions
- Lane brief: 10 GiB default limit as a person's setting, 100,000 artifacts, a copy before Schema 5, `artifact_list`
  unchanged, `host_status.artifactLibrary`.
- Every query names its index. Each index carries all filter columns, because an index without them needed a table
  lookup per rejected row (158 to 220 ms on skewed data in the audit).
- `sort: updated` in `opened` and `archived` uses that view's own time.
  Approved by the coordinating lane on 2026-12-25.
- `remoteArtifactLibrary` is a flag of its own: older hosts already send `remoteArtifacts` and do not know the frames.

- Deleted words leave the content index only when its segments merge: FTS5's `secure-delete` option does not erase them in
  a contentless table (observed in the plan audit). The sweep merges with a negative page count first, then positive.
- A leftover blob file that no row names is replaced by the next writer of that text, since open no longer removes it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_library_host` | Lane A | A1 to A4 | A1 `5d0cc0cbab`, A2 `6da3b532c5`, A3 `a0e3d06c08`, A4 `31f390a892` (2026-12-25) |

## Verification Proofs
Observed on an Apple laptop under normal load, release build, 100,000 artifacts, after A4.

- First pages, 7,680 per data set: every view, sort and filter subset, with and without matches.

  | Data | p50 | p95 | p99 | slowest | facets p95 |
  |---|---|---|---|---|---|
  | even | 4.54 ms | 7.16 ms | 8.76 ms | 34.01 ms | 29.5 ms |
  | 90% in one project and thread | 0.62 ms | 6.77 ms | 8.74 ms | 13.28 ms | 27.2 ms |

- Content search, 60 words per artifact, even data:

  | Word found in | page p95 | facets p95 |
  |---|---|---|
  | every text | 50.6 ms | 108.7 ms |
  | 1 of 7 texts | 53.5 ms | 119.1 ms |
  | one text | 3.0 ms | 14.9 ms |
  | none | 4.3 ms | 5.1 ms |

- Open with 100,000 blob files: median 26 ms, slowest of seven 41 ms. The first sweep with its backfill: 45 s of work in
  4,771 steps, slowest step 95 ms.
- Guards broken on purpose, one at a time: rule write, backfill version check, merge sign, merge stage, blob
  replacement, pin revision, cursor hash and both storage checks together. Each made a test fail.
- NOT RUN: Linux and Windows, the full workspace suite, a store above 337 MB of metadata.

## Open Gaps
- Web and native mobile do not use the frames on this branch, so `device-action-and-frame-parity` and `check:parity`
  fail until their lanes land on top.
- No Settings control for the storage limit yet; `update_settings` and the CLI settings file take it.
- Content search is outside the 10 ms gate: a word found in many texts takes about 50 ms.
- The Android app still names the old limit of 2,000 artifacts (`ArtifactsModel.kt`).
- Sweep changes publish no `artifact_updated`, so an open list shows a purpose filed by the sweep at its next read.
