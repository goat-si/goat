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
  change another thread's artifact, and these tests use such a caller. Fixed on the base by `82df2afbc6` (#7310).
- Code review by an independent Opus 5.6 (high) reviewer at `07d44806cd`: PASS, no P0 or P1, three P2 and one P3. Fixed
  after it, each with a test that failed before, except the first part of the third:
  1. A text deleted while the index merge ran could keep its words on disk. The dirty mark is now a count, cleared only
     when it did not move during the merge.
  2. A busy store or a disk error filed an HTML app as `other` for good, or indexed it as empty. Both now wait for the
     next sweep.
  3. The limit counts compressed text, and the setting did not say that the index comes on top. The setting and the
     design now say it, and the backfill stops at the free-space floor.
  4. One failed step ended its whole sweep stage, and a search of more than 16 words dropped some at random. The stage
     goes on, and the 16 longest words count.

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
| `goat2_artifacts_library_host` | Lane A | A1 to A4 | A1 `5d0cc0cbab`, A2 `6da3b532c5`, A3 `a0e3d06c08`, A4 `31f390a892`, review fixes `00828dd4f1` (2026-12-25) |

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
- After the review fixes, with the base merged at `bd6059e164`: tests of the contracts, host ports, store, core, MCP dispatch,
  MCP catalog, socket, peer and client core crates, and `artifacts_ws`, `remote_thread_view` and `host_json_contract` of the
  host. One failure: `force_stop_answers_when_the_engine_never_stops` in the MCP dispatch crate answered `pending` in both
  full runs and passed 5 of 5 alone. No file of it changed here. NOT RUN: that full run on the base.
- Clippy with warnings denied, fmt, discipline, TypeScript typecheck and the client and contracts tests pass.
- NOT RUN: Linux and Windows, the full workspace suite, a store above 337 MB of metadata, the timings above again after
  the review fixes (no query or index changed).

## Open Gaps
- The storage limit leaves the content index out: about twice the compressed size for Markdown, and in the review's
  extreme case (one repeated letter, 100,000 times 256 KiB) about 17 GB of index for 30 MB of counted text. Counting it
  would change what 10 GiB means, so it is a question for the owner.
- Web and native mobile do not use the frames on this branch, so `device-action-and-frame-parity` and `check:parity`
  fail until their lanes land on top.
- No Settings control for the storage limit yet; `update_settings` and the CLI settings file take it.
- Content search is outside the 10 ms gate: a word found in many texts takes about 50 ms.
- The Android app still names the old limit of 2,000 artifacts (`ArtifactsModel.kt`).
- Sweep changes publish no `artifact_updated`, so an open list shows a purpose filed by the sweep at its next read.
