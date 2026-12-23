# client-runtime M3: shared root, goatBot and operations modules into @goat2/client

## Goal

Move every production file that the web app uses (alone or together with `apps/mobile`) out of the root,
`goatBot/`, `operations/`, `voice-input/`, `notes/`, `scheduledTasks/`, `zip/`, `computerUse/`, `mcpApps/` and
`preview/` of `packages/client-runtime/src` into `packages/goat2-client`. Files only `apps/mobile` uses stay for
the later removal of the React Native app. `apps/mobile` is not edited.

Out of scope: `errors/` (lane W1-T), and `state/`, `work-log/`, `environment/`, `device/`, `goat2/`,
`connection/`, `relay/`, `rpc/`, `platform/` and `authorization/` (lanes M1 and M2).

## Baseline & Audit Evidence

- Base `origin/goat2` `aac231cf0d6` (2026-12-23), merged with `3be45790fe` and then `bc1351a320` before the PR opened. Work class C3: package boundaries and two packages' exports.
- Observed with an import scan of `apps`, `packages`, `scripts` and `tools`, following re-exports: 81 non-shim
  files in scope. 53 are reached only from `apps/mobile`, 27 from both the web app and `apps/mobile`, 0 from the web
  app alone, and 1 (`textPaste.ts`) only from its own test.
- Overlap with open PRs 7075, 7082 and 7067: no web file changed here is in them. PR 5939 also changes
  `goatBot/sendQueue.ts`, where this branch changes only the import and re-export of one type.

## Decisions

- Moved 18 files to `packages/goat2-client/runtime/`: `handoff`, `modelTraits`, `threadPullRequestCompatibility`,
  `threadPullRequests`, `threadReference`, `userMessage`, `operations/projects`, and in `goatBot/` `activity`,
  `artifactCalls`, `availability`, `botWork`, `face`, `homeCurrentOpenableWork`, `labels`, `remoteWork`, `rows`,
  `rowsAnswerReferences`, `visibility`. Each old path is one line that re-exports the new one.
- `filePreview`, `worktreeSetup` and `goatBot/quote` were moved here too, but #7092 landed the same code first. Only
  their tests move in this branch.
- `@goat2/shared` `model`, `cloneUrl`, `toolOutput` and `goatMcpToolPresentation*` moved to `runtime/shared/`,
  agreed with lanes M1 and M2 on the thread board. The context link format and the attachment-only prompt moved out of
  `composerContextReferences.ts`, which keeps its remark parser.
- `goatBot/rows.ts` had 1073 lines, over the 1000-line limit, so its types are in `rowModel.ts`. The alias tables of
  `goatMcpToolPresentationBase.ts` (1001 lines) are in `goatMcpToolAliases.ts`.
- `residentAtomValue` and `observeResidentAtom` were part of `goatBot/activity.ts`. Only `apps/mobile` uses them and
  they need timers, which `runtime/` does not declare, so they are in `client-runtime/src/goatBot/residentAtom.ts`.
- `goatBot/sendQueue.ts` stays: it needs timers too, and after the split only `apps/mobile` reaches it.
- Ten exports without a production caller were removed: `goatBotRefusalStep`, `resolveGoatBotRemoval`,
  `workRowCollapsed`, `COLLAPSED_FINISHED`, `formatGoatBotStamp`, `goatBotOpenQuestionPlaceholder`,
  `buildGoatBotQuote`, `getModelSelectionBooleanOptionValue`, `resolvePromptInjectedEffort` and
  `findRecordedWorktreeSetup` (#7092 removed the quote and worktree ones too). The tests of `resolveGoatBotRemoval` went
  with it. Seven more that only tests call stay in `packages/shared/src` `cloneUrl.ts`, `model.ts` and `toolOutput.ts`.
- `resolveThreadCurrentPullRequest` returned a stack with an undefined top when a closed link shared its identity with
  every open one. It returns the closed link now.
- Non-null assertions became `entryAt()`, which throws on a missing entry.
- `REASONING_EFFORT_OPTION_IDS` is declared in `runtime/modelTraits.ts` and still in `state/threadExecution.ts`, which
  M1 owns. `reasoningEffortOptionIds.test.ts` compares the two until M1 imports the moved one.
- The sort and card-scan performance guards did not read `packages/goat2-client/runtime/`, so a moved file left their
  coverage. They read it now. The sorts in `goatBot/botWork.ts` and `scheduledTasks/botRoutines.ts` parse their dates
  before sorting, which removed two allowlist entries.

## Not moved, though the web app uses them

| File | Reason |
|---|---|
| `assemblyHighlighting.ts` | imports `@pierre/diffs`, which the `@goat2/client` import rules refuse |
| `pullRequestMarkdown.ts` | imports `unified`, `remark-parse` and `remark-gfm`, refused by the same rules |
| `mediaSource.ts` | needs `connection/environmentLoopbackUrl.ts`, which M2 moved in #7097. The coordinator placed it in the next wave |
| `hubDevices.ts` | its public types use `HubDevice` and `HubSnapshot` from `state/hubFleet.ts`, which M1 owns |
| `goatBot/sendQueue.ts` | see Decisions |

`textPaste.ts` has no importer besides its test, but `scripts/surface-parity.json` names it as the phone's side of the
large-paste policy, so it stays.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/migrate-client-runtime-m3-root-bot` | M3 lane | this slice | open (2026-12-23) |

## Verification Proofs

All on the merged commit `474dfbec98` (base `bc1351a320`), Node.js 26.12.1:

- `pnpm check:ratchets` exit 0. `client-runtime-nonshim-prod-files` 317 / 317 (334 on the base) and
  `v1-seam-pkg-v1-imports` 74 / 74 (86 on the base). The 18 files moved here less the new `residentAtom.ts` make the
  17. Other limits that `--lower` would drop come from earlier work and are unchanged.
- Typecheck exit 0 for `@goat2/client`, `@goat2/shared`, `@goat2/client-runtime`, `apps/web` and `apps/mobile`.
- Tests: `@goat2/client` 313 files / 3138 tests, `@goat2/shared` 120 / 1736, `@goat2/client-runtime` 412 / 4952.
- `pnpm check:frontend --changed origin/goat2`, `pnpm check:parity`, `pnpm lint:oxlint` exit 0.
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- `check-entry-bundle.mjs` passes on the base and the head. Entry JS 4,689,609 -> 4,665,388 B raw, 1,395,800 ->
  1,388,450 B gzip. First-frame JS, with one more route chunk in each state:

  | Start state | Raw change (B) | Gzip change (B) |
  |---|---|---|
  | bots | -46 | +146 |
  | bots with a split thread | -40 | +187 |
  | bots with a worker panel | -46 | +165 |
  | threads | +40 | -5 |
  | threads with a terminal drawer | +28 | -9 |

On `40df7a3bc6` or its parent, before #7097 was merged in: 63 web unit test files (530 tests) and 83 mobile test files
(1121 tests), chosen because they import or sit beside a changed module, all passed.

Review: two rounds on `anthropic/claude-opus-5-6` (high). Round 1 failed on six non-null assertions in `cloneUrl.ts`. Round 2,
on `0c86539ed1`, passed with no P0 or P1.

NOT RUN: the full web and mobile suites and the web browser tests locally (`ci:web` runs the web ones on the PR head).
NOT RUN: a Metro bundle or a simulator (no file under `apps/mobile` changes).
NOT RUN: `cargo` (no Rust change).

### After merging `b21d0672ec` (#7098, #7101, #7105, #7107)

PR #7106. On the merge commit `eb03e4fe40`: only two import lines of `apps/web/src/face/useBotFace.ts` conflicted, and
both changes are kept. `pnpm check:ratchets` (still 317 and 74), `pnpm check:frontend --changed origin/goat2`,
`pnpm -r typecheck` and `check-entry-bundle.mjs` exit 0, discipline 0 findings, and 69 web unit test files (563 tests) that
import or sit beside a changed module pass. The merge changed nothing under `packages/`.

NOT RUN: the package suites and mobile tests again after this merge, and the full web suite (`ci:web` was taken off the PR).

## Open Gaps

1. `mediaSource.ts`, which can move now that #7097 landed, and `hubDevices.ts` after M1 moves `state/hubFleet.ts`.
2. M1 imports `REASONING_EFFORT_OPTION_IDS` from `@goat2/client/runtime/modelTraits` in `state/threadExecution.ts` and
   deletes `reasoningEffortOptionIds.test.ts`.
3. `assemblyHighlighting.ts` and `pullRequestMarkdown.ts` need a home outside `@goat2/client`, or go with the
   React Native app if the web app takes its own copy.
