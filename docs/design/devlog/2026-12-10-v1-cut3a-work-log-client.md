# V1 Cut 3A: work-log and goatToolSummary pure domain moved to @goat2/client (2026-12-10)

Lead session (Opus 5.5), GOAT-managed worktree from `origin/goat2` `e7efde8e56`. Precedents: Cut 1
([2026-12-10-p3-client-convergence-cut1.md](./2026-12-10-p3-client-convergence-cut1.md)) and Cut 2A
([2026-12-10-overnight-cut2a-v1-seam-reduction.md](./2026-12-10-overnight-cut2a-v1-seam-reduction.md)).

## Goal and limits

Move the pure part of `packages/v1/client-runtime/src/work-log/**` and `goatToolSummary.ts` into
`packages/goat2-client/src/work-log/`, published as `@goat2/client/work-log`. The v1 files keep their export names as
thin re-exports (or keep their impure functions over the moved helpers), so lifted web files and `apps/web/src/v1/seam/**`
(Cut 2B, lane cc-03) see no change. `apps/mobile/src/**` imports the moved symbols from `@goat2/client/work-log`.
Not touched: `apps/web/src/v1/seam/**`, `scripts/ratchets.json`, Rust crates, `packages/v1/shared`.

Outside the file list in the brief, two things are required by the gates: each rewritten v1 file needs its `adapted:`
SHA-256 in `scripts/v1-lift.d` (`python3 scripts/v1-lift.py --check` refuses a lifted in-place file that differs from
v1 otherwise), recorded in a new `scripts/v1-lift.d/cut3a_client.txt` or as a one-line SHA update where a file already
had an `adapted:` line; and this devlog.

## Audit

`@goat2/client` may import only `@goat2/contracts-rs` and its own files (`goat2-client-impure-imports` = 0), and no
file in it may pass 1,000 lines (`file-lines-over-1000`). A function moves only when everything it reaches at runtime
is already in `@goat2/client` or moves with it. A type-only import from `@goat/contracts` or `@goat/shared` is replaced
by a local structural type, and the v1 shim keeps a compile-time check that the v1 type still fits it.

| v1 module | lines | imports that matter | decision |
|---|---|---|---|
| `work-log/commandLabel.ts` + `powerShellOptions.ts` | 1,473 | relative only | move whole, split under 1,000 lines per file |
| `work-log/scrollAnchor.ts` | 33 | none | move whole |
| `work-log/providerError.ts` | 38 | type `OrchestrationV2TurnItem` | move whole, structural error item type |
| `goatToolSummary.ts` | 624 | type `GoatMcpToolSummaryAction` | move whole, local action union checked against v1's |
| `work-log/lineCounts.ts` | 2 | already `@goat2/client/line-counts` (Cut 2A) | barrel re-export only |
| `work-log/computerUse.ts` | 420 | `toolActivity`, `toolOutput`, `goatMcpToolPresentation`, agent-surface resolver | pure split: types, app refs, observed target, run status labels |
| `work-log/fileChangeDiff.ts` | 105 | `@pierre/diffs` `processFile` (runtime) and `FileDiffMetadata` (type) | pure split: everything except `extractFilePatch`, structural diff-file type |
| `work-log/toolPresentation.ts` | 149 | `dynamicToolSurface`, `COMPUTER_USE_TOOL_SOURCE` (`toolActivity`) | pure split: source and icon parsing, `workEntryToolSummary` |
| `work-log/presentation.ts` | 995 | `goatMcpToolPresentation`, `toolActivity`, `toolOutput`, `usageFormat`, media and source-control runtime | pure split: label helpers that reach none of them |
| `work-log/itemDetail.ts` | 402 | `effect/DateTime`, `toolOutput`, `commandOutput`, `mcpApp` | stays: every export reaches Effect or `toolOutput` |
| `work-log/turnItemEntry.ts` | 211 | `effect/DateTime`, `toolActivity`, contracts | stays |
| `work-log/userInput.ts` | 56 | `composerContextReferences` (remark), contracts `describeUserInputResponder` | stays |
| `work-log/embeddedScripts.ts` | 528 | `unbash`, `@pierre/diffs` | stays (its pure merge already moved in Cut 1) |

## Plan

1. Scaffold `packages/goat2-client/src/work-log/index.ts` and the `./work-log` export (lead).
2. Worker A (Terra, high): whole moves with migrated tests and v1 shims.
3. Worker B (Terra, high): pure splits with migrated tests and v1 shims.
4. Mobile imports of moved symbols switched to `@goat2/client/work-log` (lead or worker C).
5. `adapted:` SHAs, full verification, Terra review to 0 P0/P1.

