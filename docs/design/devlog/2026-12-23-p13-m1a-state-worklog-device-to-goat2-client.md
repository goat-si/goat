# P13-M1-A: client-runtime state, work-log and device into @goat2/client

## Goal

First wave of lane M1 (Part 13 strangler, after P13-M3 `2026-12-13-p13-m3-goat2-client-wave2.md`): move every non-shim
production file under `packages/client-runtime/src/{state,work-log,environment,device}/` that the web reaches into
`packages/goat2-client`, point the web at the new path, and leave a one-line forwarder where `apps/mobile` still
reaches the old one. No file under `apps/mobile` changes. Files only the phone reaches stay for the bulk removal of the
React Native app.

## Baseline & Audit Evidence

- Base `origin/goat2` `aac231cf0d6` (2026-12-23). Class C3 (package boundaries). `client-runtime-nonshim-prod-files` 353.
- Observed (import graph over `apps/` and `packages/`, tests excluded): 140 non-shim production files in the four folders.
  103 are reached only by `apps/mobile`; 37 are reached by `apps/web`, one of them (`state/fleetHeat`) by the web alone.
  `environment/` has none of the 37 (`descriptor` and `endpoint` are phone-only, the rest are forwarders already).
- Coordinator rulings (reported, 2026-12-23): no edit outside the four folders in client-runtime; lane M2 moves
  `connection/{environmentLoopbackUrl,desktopLocal}`; lane M3 moves `threadPullRequests`, `handoff`, `modelTraits`,
  `mediaSource`, `goatBot/visibility` and `@goat2/shared/{model,cloneUrl,toolOutput,goatMcpToolPresentation*}`.
- #7092 (`9865f11231`) reached `goat2` during the build and was merged into the branch. It had moved
  `device/hubAccess` and made `state/hubLinkTraffic` a forwarder; its versions stand. Ceilings before this branch are
  therefore 337 and 87 instead of the 353 and 96 of the first base.
- PRs 7075, 7082 and 7067 (complete file lists from the API, 146, 52 and 113 files) touch none of the web files changed here.

## Moved (6 files, to `packages/goat2-client/runtime/` at the same relative path)

| File | Change besides import paths |
|---|---|
| `device/duoControl` | `createDuoControl` takes `timers` (Zone B has no timer globals); both `device/stream.ts` files pass theirs. The screen fields it reads are its own `DuoScreen` type |
| `state/providerInstanceDisplay` | 1 non-null assertion became a check |
| `state/subagentRuntime` | 2 non-null assertions became a type guard and a check |
| `state/terminalOutput` | 9 non-null assertions became checks; in-range byte reads use `?? 0`, as the file already did |
| `state/terminalSession` | none |
| `work-log/toolPresentation` | none |

All six are shared with the phone, so each old path is a one-line forwarder. No web-only file could move, so none was
deleted.

- `toolPresentation` needs two names of `@goat2/shared/toolActivity`. That file also exports four functions only tests
  call, which the unwired-seams audit refuses inside `@goat2/client`, so only the tool-surface part moved, to
  `runtime/shared/toolSurface.ts`; `toolActivity` re-exports it.
- Tests moved with `duoControl` (plus a new timeout case), `providerInstanceDisplay`, `terminalSession`,
  `toolPresentation` and the tool-surface case. `subagentRuntime.test.ts` stays: it also reads `subagentDisplay` and
  `threadExecution`, which wait.
- Web imports of the moved files and of `device/hubAccess` name `@goat2/client/runtime/...`; those of `state/thread-sort` name the existing
  `@goat2/client/thread-sort`.

## Not moved (29 of the 37; #7092 took the other two)

Waiting for M2 and M3 (wave M1-B, 20 files):

- `state/models` imports `threadPullRequests` and `goatBot/visibility`. Behind it: `state/{cloudTask,fleet,fleetHeat,
  itemSupport,launchFold,projectGrouping,threadExecution,threadInbox,threadListPriority,threadSearch,threadSettled,
  threadWorkflows,turnItemPresentation}`.
- `state/contextWindow` imports `handoff`; `work-log/presentation` imports `mediaSource`; `work-log/turnItemEntry`
  imports `presentation`.
- `state/subagentDisplay` needs `@goat2/shared/model`; `work-log/computerUse` and `work-log/itemDetail` need
  `@goat2/shared/toolOutput`.

Kept out by the zone rules (7 files), each needing an owner decision:

- npm packages `@goat2/client` may not depend on: `work-log/embeddedScripts` (`unbash`, `@pierre/diffs`),
  `work-log/fileChangeDiff` (`@pierre/diffs`), `work-log/userInput` (remark, through `composerContextReferences`),
  `state/commandOutput` (`get-east-asian-width`, through `terminalOutput`).
- Globals Zone B does not have: `state/attachmentUploadRegistry` (`AbortController`), `device/stream` and `device/frame`
  (DOM; the web runs its own copies, so only the phone's WebView runs these).

Exports only tests call (2 files), which would become orphans: `state/hubFleet` (`hubDeviceSeverity`,
`hubRelayWarnings`) and `state/threadSort` (`planPinnedMove`, called by an `apps/mobile` test).

## Verification Proofs

On `277f91049e` (the branch with `goat2` `9865f11231` merged), Node 26.12.1:

- `node scripts/check-ratchets.ts` exit 0: `client-runtime-nonshim-prod-files` 337 -> 331, `v1-seam-pkg-v1-imports`
  87 -> 82, both zone ratchets 0/0, `non-null-assertions` 0/0, no new unwired item. Only these two ceilings are lowered;
  the others that `--lower` offers have slack this slice did not make. No `frontend-layer-allowlist.json` entry
  went away.
- `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `pnpm check:frontend --changed origin/goat2` 0 new;
  `node scripts/check-surface-parity.ts` 0 findings; `pnpm lint:oxlint` exit 0.
- `pnpm -r typecheck` exit 0 (web, phone and desktop included).
- `@goat2/client` 294 files / 2822 tests; `@goat2/client-runtime` 425 / 5129 (its forwarder test compares every
  forwarder's bindings with its target's); `@goat2/shared` 122 / 1859.
- Web unit, the folders with changed files: 349 files, 2477 of 2481 tests passed. The other four
  (`SidebarOrganizePopover`, `sidebarPartitionCache`, `sidebarShowMoreReset`, `checkpointRollback`) timed out in the
  loaded run and pass when run alone (4 files, 31 tests). `rowsFilter` and `timelineWorkEntryRowAdaptation` pin two lifted
  files to GOAT 1's bytes; the changed import paths joined their lists of renamed specifiers, the pinned hashes did not
  change.
- Phone, the 57 test files that reach a moved path: 57 files / 633 tests with
  `NODE_OPTIONS=--max-old-space-size=8192`. With the default heap `hermesRuntimeSafety.test.ts` runs out of memory on
  this machine, on the base `aac231cf0d6` as well.
- `node apps/web/scripts/check-entry-bundle.mjs`, base and branch, both within budget:

  | First-frame JS, bytes | Raw, base | Raw, branch | Gzip, base | Gzip, branch |
  |---|---|---|---|---|
  | bots | 8,238,310 | 8,238,274 (-36) | 2,559,513 | 2,559,581 (+68) |
  | bots, split thread | 8,549,273 | 8,549,237 (-36) | 2,671,225 | 2,671,290 (+65) |
  | bots, worker panel | 8,270,974 | 8,270,938 (-36) | 2,570,213 | 2,570,284 (+71) |
  | threads | 9,172,385 | 9,172,349 (-36) | 2,877,881 | 2,877,928 (+47) |
  | threads, terminal drawer | 9,289,663 | 9,289,627 (-36) | 2,917,012 | 2,917,058 (+46) |

  The gzip growth (at most 0.003%) is probably the minifier renaming in the entry chunk (inferred, not isolated).

NOT RUN: the full web and phone suites and the web browser tests locally (`ci:web` covers the web on the PR head).
NOT RUN: an independent review, a Metro bundle, a simulator boot (no `apps/mobile` file changed).
NOT RUN: `cargo` (no Rust change).

### After lane M2 landed (#7097)

`goat2` `bc1351a320` merged into the branch as `a1eb47cb33`; the only conflict was the two ceilings in
`scripts/ratchets.json`. On that merge: `client-runtime-nonshim-prod-files` 334 -> 328 and `v1-seam-pkg-v1-imports`
86 -> 81 (`pnpm check:ratchets` exit 0), `pnpm check:frontend --changed origin/goat2` and `pnpm lint:oxlint` exit 0,
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings, `pnpm -r typecheck` exit 0, `@goat2/client` 2829,
`@goat2/client-runtime` 5125 and `@goat2/shared` 1859 tests, 110 web unit files / 886 tests (device, terminal, state,
fleet and the two pinned lifted files). First-frame JS differs from the new base by the same bytes as in the table above;
the coordinator accepted the gzip difference (reported). NOT RUN on this merge: the phone tests and the other web folders.

### After lane M3 landed (#7106)

`goat2` `2bbf04d3eb` merged into the branch as `542260e3d2`. Conflicts: neighbouring import lines in `deviceFold.ts` and
`deriveRows.ts` (both sides kept) and the two ceilings. On that merge:

- `client-runtime-nonshim-prod-files` 317 -> 311, `v1-seam-pkg-v1-imports` 74 -> 68.
- `pnpm check:ratchets` exits 1 on one ratchet this branch does not touch: `rust-production-unwrap-expect` 1612 / 1610.
  `goat2` `2bbf04d3eb` measures 1612 by itself. `8b555728e2` (#7099) added two `unwrap()` calls in
  `crates/goat2-host-screen/src/screen/relay/tab_relay.rs` after #7098 had lowered the ceiling. The branch has no Rust
  change. Every other ratchet passes.
- `pnpm check:frontend --changed origin/goat2`, `pnpm lint:oxlint` and `pnpm -r typecheck` exit 0; discipline 0 findings.
- `@goat2/client` 3200, `@goat2/client-runtime` 4898, `@goat2/shared` 1735 tests. Web unit, the folders with changed files:
  2483 of 2487 passed; the other four (`DeviceSettingsScreen`, two in `projectSettingsMenu`, `checkpointRollback`) failed in
  the loaded run and pass three times in a row when their files run alone (24 tests).
- First-frame JS is smaller than the base in every start state, 37 B raw and 69 to 101 B gzip.

NOT RUN on this merge: the phone tests.

## Open Gaps

1. Wave M1-B, the 20 files above, once M2 and M3 are in `goat2`. `work-log/presentation` and `turnItemEntry` also need
   `mediaSource`, which M3 leaves for its own second wave (reported). `threadSearch` then still needs
   `@goat2/shared/paletteSearch` (over 1000 lines, 12 non-null assertions) and `threadInbox` reads timers.
2. The phone's Metro dev server rebuilds its WebView stream script when `device/hubAccess.ts` changes, but watches the
   old folder (`apps/mobile/metro.config.js:118`), so an edit at the new path needs a restart. Builds are not affected.
