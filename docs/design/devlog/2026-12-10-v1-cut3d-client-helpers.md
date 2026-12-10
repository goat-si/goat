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
2. v1 file becomes `export * from "@goat2/client/<subpath>"` plus what stays; `adapted:` lines in
   `scripts/v1-lift.d/cut3d_<a|b|c>.txt` (old plain-lift pins removed).
3. Tests move with the module when they need only `@goat2/client`; others stay and test through the re-export.
4. `apps/mobile` imports of moved symbols repointed (`vi.mock` paths too); `apps/web` untouched.

The lead merges the three branches, regenerates `docs/v1-lift-inventory.md`, runs the full gate, runs an
independent Terra (high) review, pushes and opens the PR.

## Results

(filled in as slices land)


### Worker B partial lift

Moved scheduled task run and worktree presentation helpers to `packages/goat2-client/src/shared/`, with v1 re-exports and mobile imports updated. Base `8836d13031`. Structural parameters preserve v1 contract callers; no runtime contract constants copied. Disk preflight warned at 43 GB free (kache reported 40.6 GiB) after installation, close to its recovery reserve, so remaining modules and checks are handed back unfinished.

Checks: `pnpm --filter @goat/client-runtime typecheck` passed after an exact optional property fix; `pnpm --filter @goat2/client test` passed 122 files / 1240 tests; `python3 scripts/v1-lift.py --check` reported 0 problems. Baseline ratchet: 298 orphans, 0 impure imports.

NOT RUN: final client typecheck, v1 touched tests, mobile typecheck and related tests, final ratchets, v1-lift harness, discipline check, simulator proof.
