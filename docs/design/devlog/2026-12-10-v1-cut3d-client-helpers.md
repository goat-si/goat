# V1 Cut 3D: pure PR/review, scheduled task/webhook, memory and model/composer helpers into @goat2/client (2026-12-10)

Lane V1-Cut-3D (lead: Opus 5.5 high on cc-01), branch `goat2_v1-cut3d-client-helpers`, base `origin/goat2` `04932aaa81`.
Precedents: [Cut 2A](./2026-12-10-overnight-cut2a-v1-seam-reduction.md); Cut 3B (`origin/goat2_v1-cut3b-client-utils`,
open) used the same pattern. Sibling cuts own `work-log/`, `goatToolSummary` (3A), zip/media/paste/clock (3B) and
fleet/hub/remote (3C); this cut leaves them and `modelShortName.ts` (a `scripts/test-v1-lift.sh` fixture) alone.

## Goal and limits

Move the pure parts of 35 named `packages/v1/client-runtime/src` modules into `packages/goat2-client`, keep a
re-export at each v1 path (pinned with an `adapted:` line) so lifted web files stay byte-identical, and repoint
`apps/mobile` imports. `@goat2/client` may import only `@goat2/contracts-rs` and its own files, type-only imports of
`@goat/contracts` included (`goat2-client-impure-imports`, `scripts/lib/ratchet-client-core.ts`); its tsconfig has
`lib: ["ESNext"]`, `types: []`. `ts-orphan-exports-and-stubs` stands at 298 / 300, so no slice may add orphans.

## Audit (base 04932aaa81)

Imports read from each module's header; consumers from `rg` over `apps/` and `packages/`.

| Module | Lines | Blocking imports | Verdict |
|---|---|---|---|
| `pullRequestChecks` | 30 | contract types | move, structural types |
| `pullRequestEditing` | 120 | contract types | move |
| `pullRequestLinkInput` | 139 | `sourceControlClients` registry, `source-control-definitions` | stays (registry) |
| `pullRequestMarkdown` | 465 | remark/unified, registry autolinks | stays |
| `pullRequestProjectFilter` | 52 | id types | move, ids generic |
| `pullRequestQuery` | 214 | contract types | move |
| `pullRequestReactions` | 117 | contract types | move |
| `pullRequestReply` | 20 | contract type | move |
| `pullRequestReviewers` | 101 | contract types | move |
| `pullRequestSavedViews` | 33 | `effect/Schema` struct | split: limits and name check move, Schema stays |
| `changeRequestLinks` | 168 | registry | stays |
| `threadPullRequests` | 28 | `source-control-core` factory + registry | stays |
| `threadPullRequestCompatibility` | 86 | `state/models` shell, `threadPullRequests` | stays unless a structural split is clean |
| `reviewGuideTour` | 198 | `@pierre/diffs` type, `@goat/shared/gitPatchPath` | move with structural diff type if the shared leaf moves cleanly |
| `diffCount` | 2 | none | already moved (Cut 2A) |
| `diffFileOrder` | 256 | none | move |
| `scheduledTaskRun` | 39 | contract type | move |
| `scheduledTaskTimeZone` | 24 | `effect/DateTime` parse | move with `Date` parsing (same results) |
| `scheduledTaskWebhook` | 142 | contract constants + Schema | split |
| `scheduledTaskWorktree` | 17 | contract type | move |
| `webhookAddress` | 48 | `goatConnect`, `hostClassification` (3C territory) | stays unless split cleanly |
| `memoryBrowsing` | 293 | Effect Cause/Option/Schema, `AsyncResult`, rpc error | split pure helpers |
| `memoryPresentation` | 514 | two contract constants | move; constants handled without silent copies |
| `memoryImportRecovery` | 123 | Schema + branded makers | split |
| `modelSearch` | 127 | `@goat/shared/searchRanking` (pure leaf) | move with the leaf |
| `modelTraits` | 220 | `@goat/shared/model` (Effect), `state/threadExecution` | stays unless split cleanly |
| `composerCapabilityItems` | 257 | contract constants, `turnCapabilities`, work-log (3A) | stays |
| `composerModelMentions` | 112 | `modelSearch` | move after `modelSearch` |
| `composerThreadItems` | 145 | `paletteSearch` (1,240 lines), `state/models`, `threadSearch` | stays |
| `threadReference` | 73 | `composerContextReferences` (remark), `threadPullRequests` | stays |
| `userMessage` | 108 | `ScheduledTaskId.make`, `standingInstructions`, `composerContextReferences` | split if clean |
| `secretRequest` | 166 | contract runtime helpers + Schema | split pure helpers |
| `providerInstanceIds` | 29 | none | move |
| `providerSkills` | 543 | Effect atoms, contract runtime | split pure helpers |
| `providerUpdateRequiredModels` | 75 | `PROVIDER_DISPLAY_NAMES`, `@goat/shared/semver` | move with names passed in or v1 wrapper |

"stays" modules get a one-line reason in Results.

## Plan

Three `gpt-6.1-terra` (high) workers in their own worktrees, one per cluster group: A = PR/diff/review,
B = scheduled tasks, webhooks and memory, C = models, composer and thread refs. Each:

1. `git mv` (or split) into `packages/goat2-client/src/shared/`, one `@goat2/client/<v1-subpath-name>` export each,
   contract types replaced by local structural types (generic where a caller needs its own type back), contract
   runtime constants never copied silently (passed in, kept in v1, or copied with a v1 test that pins equality).
2. v1 file becomes `export * from "@goat2/client/<subpath>"` plus what stays; an `adapted:` line in
   `scripts/v1-lift.d/cut3d_client.txt` for each v1 file the lifted web reaches (the others need none).
3. Tests move with the module when they need only `@goat2/client`; others stay and test through the re-export.
4. `apps/mobile` imports of moved symbols repointed (`vi.mock` paths too); `apps/web` untouched.

The lead merges the three branches, regenerates `docs/v1-lift-inventory.md`, runs the full gate, runs an
independent Terra (high) review, pushes and opens the PR.

## Results

Workers A (twice) and B stopped early on the disk margin (41-43 GB free against the 40 GB cutoff), B after two modules;
C moved four modules. The lead finished the rest in this worktree (TypeScript only, no new worktrees) and merged
`origin/goat2` twice while the cut ran (provider metadata #5121, Cut 3A #5125, forge definitions #5117): nothing
conflicted beyond `packages/goat2-client/package.json` and the generated inventory.

| Module | Result | `@goat2/client` subpath |
|---|---|---|
| `pullRequestChecks`, `pullRequestReply`, `pullRequestReactions`, `pullRequestReviewers`, `diffFileOrder` | moved; v1 re-exports | `pull-request-checks`, `-reply`, `-reactions`, `-reviewers`, `diff-file-order` |
| `pullRequestEditing`, `pullRequestQuery`, `reviewGuideTour` | moved; `canResolvePullRequestThread`, `applyPullRequestDraftFilterChange`, `stopSubline` and `excerptExpansionOldContents` stay in v1 (no GOAT 2 caller; two are used only by v1 tests), so no unwired export moves | `pull-request-editing`, `pull-request-query`, `review-guide-tour` |
| `pullRequestProjectFilter` | moved with string ids; v1 keeps a branded wrapper so the phone's `Parameters<typeof ...>` type keeps `EnvironmentId` | `pull-request-project-filter` |
| `pullRequestSavedViews` | split: limits and name check move, the Schema identity stays | `pull-request-saved-views` |
| `@goat/shared/gitPatchPath` | moved (pure, needed by `reviewGuideTour`); `TextEncoder`/`TextDecoder` declared per file | `git-patch-path` |
| `scheduledTaskRun`, `scheduledTaskWorktree` | moved (worker B) | `scheduled-task-run`, `scheduled-task-worktree` |
| `scheduledTaskTimeZone` | moved; effect `DateTime.makeUnsafe` replaced by the same rule (zone-less ISO read as UTC, invalid input throws inside the existing catch); two test cases added | `scheduled-task-time-zone` |
| `scheduledTaskWebhook` | split: draft rows and comparison move; delivery age limit and schema parse stay; v1 checks at compile time that the client's operator union equals the contract's | `scheduled-task-webhook` |
| `memoryBrowsing` | split: page wording, preview, scope label, forget limit and move outcome message move; scope, forget/move requests and the RPC move flow stay | `memory-browsing` |
| `@goat/shared/searchRanking`, `modelSearch`, `composerModelMentions`, `providerInstanceIds` | moved (worker C) | `search-ranking`, `model-search`, `composer-model-mentions`, `provider-instance-ids` |
| `@goat/shared/semver`, `providerUpdateRequiredModels` | moved; the notice takes the display-name map and v1 binds `PROVIDER_DISPLAY_NAMES` | `semver`, `provider-update-required-models` |
| `providerSkills` | split: skill and slash command lists and the source kind move (the `goat`/`builtin` scope strings are copied; a new v1 test pins them to `GOAT_SKILL_SCOPE`/`BUILTIN_SKILL_SCOPE`); snapshots, built-in skills and atoms stay | `provider-skills` |
| `pullRequestLinkInput`, `changeRequestLinks`, `threadPullRequests` | stay: source-control registry (`sourceControlClients`, `source-control-core`) | |
| `pullRequestMarkdown`, `threadReference` | stay: remark/unified (directly or through `composerContextReferences`) | |
| `threadPullRequestCompatibility`, `composerThreadItems` | stay: built on `state/models` thread shells (and `paletteSearch`, 1,240 lines) | |
| `modelTraits` | stays: `@goat/shared/model` is Effect Schema/Option | |
| `composerCapabilityItems` | stays: contract runtime constants, `turnCapabilities` and work-log icons | |
| `userMessage` | stays: `ScheduledTaskId.make` and `composerContextReferences` (remark) | |
| `secretRequest` | stays: contract card/secret helpers and Schema checks are most of it | |
| `webhookAddress` | stays: `goatConnect`/`hostClassification` belong to Cut 3C's area | |
| `memoryPresentation` | stays: 20 memory contract types passed through to callers; a structural copy would duplicate the memory wire shapes before `@goat2/contracts-rs` carries them | |
| `memoryImportRecovery` | stays: the module is its Schema codec and branded makers | |
| `diffCount` | already moved in Cut 2A | |

Tests moved with their modules where they need only `@goat2/client` (11 files); those that need contract makers,
`@pierre/diffs` or Effect stay in v1 and test through the re-export. 33 `apps/mobile/src` files import the new
subpaths (mixed imports split in two). `apps/web` source is untouched; its generated `aliases.json` and
`tsconfig.v1.paths.json` drop `@goat/shared/semver` because no lifted web file reaches it any more, and
`apps/forge-helper/tsconfig.v1.json` follows through `check-v1.ts --write-paths`.
`scripts/v1-lift.d/cut3d_client.txt` pins the seven changed v1 files the lifted web reaches; the other changed v1
files are outside the lift set and need no line.

## Verification (head before push, after merging origin/goat2 `b38b62cf7e`)

- `pnpm -r --workspace-concurrency=1 typecheck` (8 GB heap): exit 0, 29 projects including `apps/web`, `apps/mobile`,
  `apps/forge-helper` (its `check-v1.ts`: 236 aliases OK).
- `@goat2/client` vitest: 153 files, 1,614 tests passed. `packages/v1/client-runtime` full vitest: 448 files, 4,933
  passed (`memoryBrowsing.test.ts` re-run after the review fix: 11 passed). `packages/v1/shared` vitest: 208 files,
  2,664 passed, 5 skipped.
- `apps/mobile`: `vp test related --run --project unit --project react` over the 33 changed files: 156 files, 1,830
  passed, 1 skipped.
- `python3 scripts/v1-lift.py --check`: 1517 lifted, 244 bridges, 69 externals, 0 problems.
  `GOAT_V1_LIFT_SOURCE=~/Developer/goat bash scripts/test-v1-lift.sh`: `test-v1-lift: ok`.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `pnpm check:parity`: 0 findings.
  `pnpm check:i18n`: 0 problems.
- `node scripts/check-ratchets.ts`: exit 0 with `goat2-client-impure-imports` 0 / 0, `ts-orphan-exports-and-stubs`
  302 / 302 (no new unwired export from this cut), `non-null-assertions` 0, `file-lines-over-1000` 0. It ran with the
  second `zeroize = "1.9"` line removed from the root `Cargo.toml` in the working tree only: `origin/goat2` (`a167c2cf84`)
  declares `zeroize` twice (#5131 and #5132), so `scripts/check-layers.py` fails to parse the manifest on `goat2` itself.
  This branch changes no TOML file.
- Review: Codex `gpt-6.1-terra` high, two rounds. Round 1: one P1 (the v1 `memoryHiddenSelectionLabel` lost its
  branded `MemoryId`), fixed by a v1 wrapper. Round 2: compared the bodies of all 23 changed client files with
  `origin/goat2` and GOAT 1; no blocking findings, PASS.

NOT RUN: GOAT Dev iPhone simulator boot and PR screenshot for the `apps/mobile` import changes (this lane runs on Linux;
AGENTS.md section 8 requires it before landing); full cross-platform CI.
