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

## Plan (as run)

1. Scaffold `packages/goat2-client/src/work-log/index.ts` and the `./work-log` export (lead).
2. Worker A (Terra, high): whole moves with migrated tests and v1 shims.
3. Worker B (Terra, high): pure splits with migrated tests and v1 shims.
4. Mobile imports of moved symbols switched to `@goat2/client/work-log` (lead or worker C).
5. `adapted:` SHAs, full verification, Terra review to 0 P0/P1.


## Change

- `@goat2/client/work-log` (`packages/goat2-client/src/work-log/index.ts`, new `./work-log` export): 2,802 production
  lines over 10 modules, all under 1,000 lines. `commandLabel.ts` (781) re-exports the shell and PowerShell parsing it
  split into `commandParsing.ts` (667); `goatToolSummary.ts` keeps its untrusted tool-output frame unwrapping.
- What moved, per v1 module:
  - whole: `commandLabel` (`commandDisplayText`, `commandHighlightLanguage`, `commandProgramName`,
    `withVisibleControlCharacters`), `powerShellOptions`, `scrollAnchor`, `providerError`, `goatToolSummary`.
  - `computerUse`: the run, app-ref and run-status types, `computerUseCatalogApp`, `computerUseAppToolIcon`,
    `computerUseAppName`, `computerUseObservedApp`, `computerUseObservedTarget`, `computerUseRunStatus`,
    `COMPUTER_USE_RUN_STATUS_LABELS`. Stay: `computerUseDisplayInput`, `hasComputerUseHistory`, `computerUseRun`,
    `computerUseResult`, `computerUseItemResult`, `computerUseNeedsResultDetail` (`toolActivity`, `toolOutputSettle`,
    the agent-surface resolver).
  - `fileChangeDiff`: everything except `extractFilePatch` (`@pierre/diffs` `processFile`).
  - `toolPresentation`: the icon and source parsers, `workEntryToolSummary`, `ExtractedToolActivityPresentation`.
    Stays: `extractToolActivityPresentation` (`dynamicToolSurface`, `COMPUTER_USE_TOOL_SOURCE`).
  - `presentation`: `WorkLogToolLifecycleStatus`, `ToolGroupAction`, `ToolGroupSummaryKind`,
    `normalizeCompactToolLabel`, `liveActivityToolStatus`, `commandVerb`, `commandlessCommandLabel`, `liveThoughtLine`.
    `formatCommandActionsLabel` stays (`formatReadToolLabel` and `formatSearchToolLabel` are `@goat/shared/toolActivity`
    runtime code), as does everything typed by `WorkLogPresentationEntry`.
- Each v1 file keeps its export names: named re-exports from `@goat2/client/work-log` plus the functions that stay. The
  v1 shims hold type-only drift checks (`Assert<...>`) against v1's contract types: mutual for the summary-action,
  lifecycle, provider-status, failure-class and tool-activity icon/source/surface unions; v1 to client for the
  provider error item, diff metadata, file_change item and commandless entry inputs; client to v1 for the computer-use
  icon. Removing one member from the client's summary-action or lifecycle union fails
  `tsc` at `goatToolSummary.ts:14` and `presentation.ts:64` (checked, then restored).
- Tests: `commandLabel`, `scrollAnchor` moved whole; `goatToolSummary` (9 of 10 cases), `computerUse` (7 cases),
  `toolPresentation` and `fileChangeDiff` split; cases that need `@goat/shared` definitions, `@pierre/diffs` parsing
  or v1-only helpers stay in v1.
- `apps/mobile/src`: 16 files import the moved symbols from `@goat2/client/work-log`; the rest keep v1 paths.
  `apps/web` is unchanged (its lifted and seam files keep the v1 paths through the shims).
- `scripts/v1-lift.d/cut3a_client.txt` records six new `adapted:` SHAs; the `goatToolSummary.ts` and
  `work-log/presentation.ts` lines in `untrusted_framing.txt` and `timeline.txt` got new SHAs;
  `docs/v1-lift-inventory.md` regenerated.

## Verification

Workers: Terra (gpt-6.1-terra, high) A did the whole moves; B did `fileChangeDiff` and stopped; B2 did the first
`computerUse`/`toolPresentation`/`presentation` splits and handed back unfinished; the lead finished the presentation
split, the shims and the mobile switch. Review round 1 (Terra, high) on `b8b5f21973`: 0 P0/P1, one P2 (provider error
input widened to any status string), fixed before push with the contract's status and failure-class unions.

- `pnpm --filter @goat2/client test`: 126 files, 1,332 tests passed.
- `packages/v1/client-runtime`: `pnpm exec vp test run`: 465 files, 5,114 tests passed.
- `apps/mobile`: `pnpm exec vitest run` over the 13 switched areas: 23 files, 175 tests passed.
- `pnpm --filter @goat/mobile typecheck` (the brief's `@goat2/mobile` filter matches no package), `@goat2/client` and
  `@goat/client-runtime` typecheck: exit 0.
- `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r typecheck`: exit 0, no TS errors.
- `node scripts/check-ratchets.ts`: `goat2-client-impure-imports` 0/0, `file-lines-over-1000` 0/0, no regression.
- `pnpm check:parity`: 0 findings. `python3 scripts/v1-lift.py --check`: 0 problems.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: the GOAT Dev iPhone (or emulator) boot and the PR simulator screenshot that AGENTS.md section 8 requires for
`apps/mobile/src` production changes: this Linux build host has no iOS Simulator (needs macOS) and no Android SDK
(`device.list`). Before the PR Evidence check can pass, a Mac lane or the coordinator boots the PR head per
`.agents/skills/test-goat-mobile/SKILL.md`, opens a thread whose work log shows command, computer-use and file-change
rows, and uploads with `scripts/pr-evidence-upload.sh <pr> <png>`.
NOT RUN: Web and Desktop Playwright/e2e (no `apps/web` file changed); the full CI suite runs batched on the goat2 tip
per CI policy.
