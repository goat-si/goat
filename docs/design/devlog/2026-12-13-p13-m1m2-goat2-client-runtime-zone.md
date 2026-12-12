# P13-M1/M2: @goat2/client Zone B (`runtime/`), the first pure client-runtime batch, and oxlint in Fast CI

## Goal

Part 13 slices M1 and M2, plus the Fast CI wiring that P13-PR3 left open:

1. **M1, open Zone B.** `packages/goat2-client` gets a second zone. Zone A (`src/`, `@goat2/client/<subpath>`) keeps
   importing only `@goat2/contracts-rs` and its own files. Zone B (`runtime/`, `@goat2/client/runtime/*`) may import
   only `effect`, `@goat2/contracts`, `@goat2/contracts-rs`, `@goat2/client/<subpath>` and its own files, builds with
   `lib: ["ESNext"], types: []`, and has no barrel. A new ratchet, `goat2-client-runtime-zone-impure-imports` (max 0),
   keeps it that way.
2. **M2, move the first batch.** Pure production files of `packages/client-runtime/src` move into the zone their imports
   allow, each leaving a one-line forwarder (`export * from "@goat2/client/..."`) so no web or mobile caller changes;
   `client-runtime-nonshim-prod-files` goes down by the number moved.
3. **Fast CI.** `Fast TypeScript checks` runs the `@goat2/oxlint-plugin` tests and `pnpm lint:oxlint` (#5519).

## Baseline & Audit Evidence

- Base `origin/goat2` `7b0ec1c730` (2026-12-12; #5519 and #5513 included). Class C3: package boundaries, a shared
  package's exports, ratchet tooling and the CI workflow; no wire contract or runtime behavior changes.
- Observed (`ts.preProcessFile` over `packages/client-runtime/src`): 462 production files that are not re-export shims
  (the ratchet counts 464 with its own test pattern). Transitively over relative imports, 26 import nothing beyond
  `@goat2/contracts-rs` and `@goat2/client/*` (Zone A rules) and 124 more nothing beyond those plus `effect` and
  `@goat2/contracts` (Zone B rules); 57 of the 124 import no `effect`, even through a sibling.
- Observed: Zone A's scanner (`scripts/lib/ratchet-client-core.ts`) accepts any relative specifier (so `src/` could
  reach `../runtime/` unnoticed), ignores `/// <reference lib="dom" />`, and rejects every manifest dependency except
  `@goat2/contracts-rs`, so Zone B's `@goat2/contracts` dependency needs an explicit allowance.
- Observed (probe tsconfig over the candidates with `lib: ["ESNext"], types: []`): `@goat2/contracts` itself does not
  typecheck there. Its sources read `URL`, `URLSearchParams`, `TextEncoder`, `TextDecoder`, `atob`, `btoa` and,
  as a type in the desktop IPC bridge, `File`. Candidates read `URL` (`errors/safeLog.ts`, `notes/embeds.ts`,
  `goatBot/changeRequestLinks.ts`), `TextEncoder`/`TextDecoder` (`state/terminalOutput.ts`) and `AbortSignal`
  (`voice-input/transcription.ts`). `device/frame.ts` (`HTMLCanvasElement`) and `textPaste.ts` (`TextEncoder`,
  `KeyboardEvent`) are DOM code. A negative control (those two files) fails as expected.
- Observed: self-imports by package name already ship to web and mobile (`client-runtime/src/work-log/presentation.ts`
  imports `@goat2/client-runtime/markdown-images`; `contracts/src/auth.ts` imports `@goat2/contracts/legacyT3Names`),
  so Zone B can reach Zone A as `@goat2/client/<subpath>`. The mobile import resolvers in
  `apps/mobile/src/hermesRuntimeSafety.test.ts` and `startupModuleGraph.test.ts` already read wildcard exports.
- Observed: Metro's dev watcher regenerates the device stream script when `client-runtime/src/device/hubAccess.ts`
  changes (`apps/mobile/metro.config.js`); moving that file would need an `apps/mobile` change.
- Read: earlier cuts (#5116, #5118, #5122, #5136, #5149) moved pure v1 helpers into `src/shared/` with kebab-case
  subpaths and `export *` forwarders; this batch follows them for Zone A.

## Plan

### Zone B scaffolding

- `packages/goat2-client/runtime/tsconfig.json`: extends the base, `lib: ["ESNext"]`, `types: []`, `include: ["."]`.
- `packages/goat2-client/runtime/webGlobals.d.ts`: the WHATWG globals GOAT's client runtimes provide and Zone B (with
  the `@goat2/contracts` it imports) reads: `URL` and `URLSearchParams` (no `URL.canParse`/`parse`, which Hermes
  lacks), `TextEncoder`, `TextDecoder`, `atob`, `btoa`, and `AbortSignal` and `File` as types only. The web and
  phone programs never include it (their tsconfigs do not reach `packages/goat2-client`), so it cannot clash with
  `lib.dom`.
- `package.json`: `"./runtime/*": { "types": "./runtime/*.ts", "import": "./runtime/*.ts" }` (callers write the
  subpath without an extension, `@goat2/client/runtime/goatBot/home`); dependency `@goat2/contracts: workspace:*`;
  `typecheck` runs both tsconfigs. `effect` is allowed by the ratchet but not added until a file needs it.

### Ratchets (`scripts/lib/ratchet-client-core.ts`)

- New `goat2-client-runtime-zone-impure-imports` (max 0). A finding for: any specifier outside the allowed set (bare
  `@goat2/client` included; tests may add `vitest` and `node:`); a relative specifier that leaves `runtime/`;
  `export * from` (no barrels); a triple-slash `lib`, `types` or `path` reference; `declare global` or
  `declare module`; a `.d.ts` top-level name outside the allowlist above; a `runtime/tsconfig.json` that is missing,
  has no `lib`, has a DOM lib or non-empty `types`; a package export other than `./runtime/*` that targets
  `./runtime/`, or a `./runtime` key.
- Zone A tightened (stays 0): a relative specifier from `src/` must stay inside `src/`; triple-slash `lib`/`types`
  references are findings; the manifest may name Zone B's packages (`@goat2/contracts`, `effect`) besides
  `@goat2/contracts-rs`, and `src/` still may not import them.
- Node tests (`scripts/lib/ratchet-client-core.test.ts`): one fixture per finding kind, RED against the current
  scanner, and the real tree at 0.

### Batch (49 files)

Rule: a file moves when it is not a shim or partial forwarder (no `export *`), imports in code and in its sibling test
no `effect`, `@effect/*` beyond plain `describe`/`it`/`expect`, `@goat2/shared` or a `client-runtime` file
outside the batch, has no non-null assertion, `any` cast or suppression (the budget ratchets apply once it leaves the
frozen lifted list), uses no DOM-only global, has no export that only tests read (the unwired-seams orphan audit scans
budgeted files, and its baseline only goes down), and no tool reads it by path. Its sibling test moves with it
(`vite-plus/test` and `@effect/vitest` imports become `vitest`).

- Zone A, 14 files into `src/shared/`, explicit subpaths: `device/homeButton` (`device-home-button`),
  `errors/network` (`network-error-hints`), `errors/safeLog` (`safe-error-log`), `githubEmojiAliases` and its
  three data parts (`github-emoji-aliases`; the parts have no other importer, so they move without forwarders),
  `modelShortName` (`model-short-name`), `notes/markdown` (`note-markdown`), `state/composerDispatch`,
  `state/environmentHue`, `state/projectPaths`, `state/threadUndo`, `state/unsentQuestionAnswers` (kebab-case of
  their names). `@goat2/client/path` becomes `./path.ts`; `safeErrorLog.ts` declares the part of `URL` it reads,
  as `safeHttpUrl.ts` does.
- Zone B, 35 files into `runtime/` at their `client-runtime/src` path (subpath `@goat2/client/runtime/<path>`):
  `computerUseGrant`, `computerUseHistory`, `computerUseLinuxSetup`, `connection/hostFreeze`,
  `connection/viewedEnvironment`, `environment/knownEnvironment`, `environment/scoped`, `goat2/folderPlacement`,
  `goatBot/{botNameRowDismissal, botNotes, eventSubject, home, homeSync, requiredResults, retry, slackBindings,
  templateDraft, templateSetup}`, `memoryDeviceFlow`, `operations/startThreadBootstrap`,
  `providerUpdateRequiredModels`, `providerWorkspaceRefreshKey`, `pullRequestProjectFilter`,
  `scheduledTasks/checkInPreset`, `state/{checkpointDiff, composerPathSearch, fleetCloudAgents, remoteLaunches,
  serverResourceHistory, turnMemoryProjection, vcsRef}`, `storageMigration`, `voice-input/routing`,
  `voice-input/transcription`, `work-log/providerError`. `storageMigration.test.ts` declares the `DOMException` it
  constructs (the tests run in Node, which has it).
- Left for later batches, with the reason: DOM code (`device/frame`, `textPaste`); partial forwarders whose leftover
  helpers stay with v1 on purpose (`state/threadSort`, `state/hubLinkTraffic`, `goatBot/faceMotion`, `filePreview`,
  `goatBot/pullRequestChips`, `hubNodes`, `pullRequestQuery`); non-null assertions (`notes/line-diff`,
  `state/terminalOutput` and its dependent `state/terminalSession`, `state/usageProgress`); tests on Effect or
  `@goat2/shared` (`goatBot/rowTime`, `goatBot/botThreadHistory` and its dependents `botWorkHistory` and
  `taskSnooze`, `goatBot/taskVisibility`, `memoryPresentation`, `builtInSkillSettings`); a test that mixes in
  `threadPullRequests` (`sourceControlClients` and its dependents `changeRequestLinks`,
  `goatBot/changeRequestLinks`, `state/gitActions`); read by path (`device/hubAccess`); an unwired-seams baseline
  item (`goat2/promptSuggestions`); exports only tests read, 11 orphans the audit would add (`errors/transport`
  `sanitizeThreadErrorMessage`, `goatBot/quote` `buildGoatBotQuote`, `notes/embeds` `classifyNoteEmbed` and
  `noteFileRef`, `computerUse/readinessSteps` `COMPUTER_USE_PLATFORM_PARITY`, `goat2/phonePolicy` three PR scope
  exports, `goatBot/botColor` `GOAT_BOT_COLORS`, `goatBot/taskReadAcknowledgement`
  `resetTaskReadAcknowledgementsForTests`, `relay/errorPresentation` `relayOfflineReasonMessage`): their batch
  removes or wires those exports first.
- `scripts/lifted-v1-package-files.json`: the 16 moved tests and the three emoji parts leave the list (forwarders stay
  listed).
- `client-runtime-nonshim-prod-files` lowered to the measured count; every other ratchet the same or lower.

### Fast CI

- `.github/workflows/ci.yml` `Fast TypeScript checks`: a step after the ratchets runs
  `pnpm --filter @goat2/oxlint-plugin test` and `pnpm lint:oxlint`; the header comment and `AGENTS.md` CI policy
  name it. actionlint 1.7.11 (the version `workflow-lint.yml` pins) passes on the workflow.

## Invariants

- No production file under `apps/` changes, and every caller keeps its import path (one line of
  `apps/web/src/lib/ratchets.test.ts` names the new ratchet id).
- Moved code is the same bytes apart from import specifiers, the `URL` declaration in `src/shared/safeErrorLog.ts` and the
  `DOMException` declaration in `runtime/storageMigration.test.ts` (`git diff -B -M` shows copies and renames).
- `goat2-client-impure-imports` stays 0; no ratchet max goes up.

## Plan audit (A-Gate, on efec52fe43)

Codex `xai/grok-4.7` xhigh: FAIL; codex `anthropic/claude-opus-5-5` xhigh: FAIL. Both read the plan and the base; opus
also applied the 57-file move to a scratch copy of the base and ran the gates. Answers:

- New unwired-seams orphans (both, P1): moving a file onto the code budget brings it into the orphan audit, and 11 exports
  only tests read would have taken `ts-orphan-exports-and-stubs` from 254 to 265. The build had already met this in its
  own `check:ratchets` run: the 8 files that hold them stay behind (batch 57 -> 49); no baseline rows were added.
- `runtime/storageMigration.test.ts` constructs `DOMException` (both, P1/P2): a module-local declaration in the test;
  `DOMException` stays off the Zone B list.
- `export * as ns from "<module>"` is invisible to `ts.preProcessFile` (opus, P1): both zones also read every
  `export ... from` specifier from the AST; Zone A had no such finding today.
- Zone tsconfig and globals (both, P2): only ECMAScript libs, include/files inside the zone, no `paths`, `baseUrl`,
  `typeRoots`, `customConditions`, `jsx` or `jsxImportSource`; Zone B globals only from `runtime/webGlobals.d.ts`,
  with a pinned list of member names and no `extends`; Zone A `.d.ts` files and scripts may declare no global; Zone B production
  code may not declare a global locally or read `globalThis` (Zone A keeps its per-file `declare const URL` convention).
- `src/goldenFixtures.test.ts` reads `../fixtures/golden/*.json` (opus, P2): tests may read `fixtures/`.
- Surface parity roots (opus, P2): `packages/goat2-client/runtime/` joins `sharedCore.scanRoots`,
  `capabilities.shared`, `exhaustive.roots` and the shared member of the `wire-frames` paired domain (0 findings).
- Edge rules (opus, P3): `.`/`..` segments in package specifiers and export targets outside `./src/` and
  `./runtime/` are findings. The README and the Zone A ratchet description no longer say "only @goat2/contracts-rs".
- Rename claim (opus, P3): forwarders keep each old path, so the moves show as copies with `git diff -B -M` (or
  `-C`); plain `-M` shows adds.
- Not taken: named forwarders that spell each orphan export (grok's alternative to holding the 8 files back) would hide
  test-only exports from the audit rather than remove or wire them.
- Confirmed by both: every resolver (tsc NodeNext, Vite, Metro 0.87 self-references and `*` patterns, the mobile graph
  tests) follows the forwarders, `./runtime/*` and the self-imports; module singletons (`threadUndo`,
  `viewedEnvironment`, `templateDraft`, `storageMigration`) keep one instance; the CI step passes actionlint 1.7.11.

## Code review (C-Gate) round 1 (on b94aab46c5)

Codex `anthropic/claude-opus-5-5` xhigh: PASS (no P0/P1); codex `xai/grok-4.7` xhigh: FAIL (five P1s, all scanner holes; the
real tree measured 0 under the old scanner too). Fixed, each with a fixture that failed first:

- `export * as` / `export type * as` in Zone A, and module-local declares in Zone B (grok P1, opus P2): fixed in
  `563bc80f32` (A-Gate); Zone B production code now may not `declare` any non-exported top-level name, allowlisted
  ones included, so a narrower local `URL` cannot add `URL.canParse`.
- `runtime/webGlobals.d.ts` forms (grok P1, opus P3): classes, namespaces, enums, type aliases and functions other than
  `atob`/`btoa` are findings for an allowlisted name, so no other declaration form can add a member name.
- Inherited tsconfig options (grok P1, opus P3): each zone tsconfig goes through `ts.parseJsonConfigFileContent`
  (extends resolved); lib, types and the remapping options are checked on the effective options, a config error is a
  finding, and the leaf must set its own include.
- Export targets (grok P1): every target sits under `./src/` or `./runtime/` with no `.`/`..` segment; the
  `./runtime` match is exact (`./runtime-notes` is not Zone B).
- Production code importing a test module (grok P2) and `/// <amd-dependency>` (grok P3) are findings; a module `.d.ts`
  no longer counts as a global script (opus P3); `clientZoneSources` lets the repo test show the scan read Zone A and
  Zone B files (opus P3).
- `client-packages.yml` also runs on `packages/goat2-client/**` (opus P2): the tests that stayed in client-runtime
  reach the moved code through the forwarders.
- `CREDITS.md` and `docs/PROVENANCE.md` rows that named a moved file as its GOAT 2 location point at the new path
  (opus P3); rows citing GOAT 1 source paths at a pinned SHA stay.
- Surface parity roots (grok P2): fixed in `563bc80f32`.
- Not taken: closing `devDependencies` (grok P3; `types: []` keeps them out of the program, and tests may import only
  `vitest` and `node:`); a separate tsconfig without tests (grok P3; one program keeps the tests typechecked under the
  same no-DOM settings, and `document`, `fetch`, `process`, `Buffer` and `console` are measured absent from it).

## Verification (on the final head)

`pnpm lint:oxlint`; `pnpm --filter @goat2/oxlint-plugin test`; `pnpm check:ratchets`;
`pnpm check:frontend --changed origin/goat2`; `node scripts/check-discipline.ts origin/goat2 HEAD`;
`node scripts/check-surface-parity.ts`; `node scripts/audit-unwired-seams.ts`; `pnpm -r typecheck`;
`pnpm --filter @goat2/client test`; `pnpm --filter @goat2/client-runtime test`; the Fast CI web/mobile core parity
step; the web and mobile tests that import moved modules; `node apps/web/scripts/check-entry-bundle.mjs` on the base
and the head (entry and first-frame sizes compared); actionlint.

## Code review (C-Gate) round 2 (on c15aec7d8a)

Both reviewers continued their round-1 conversation (`continueFrom`) and probed the scanner at c15aec7d8a. Codex
`xai/grok-4.7` xhigh: PASS (all five round-1 P1s closed; P3: two `docs/PROVENANCE.md` rows named moved files inside a
brace or list, fixed in `00565a3799` together with two more such rows). Codex `anthropic/claude-opus-5-5` xhigh: PASS (no
P0/P1/P2); its P3s are fix-forward items under Open Gaps.

## Merge of origin/goat2 (before the PR)

Merged `origin/goat2` `c7b8b1fd6d` (6 commits: #5556, #5565, #5570 and three more) as `658320fb68`, no conflicts. The
Fast TypeScript step sits beside #5565's runner changes and actionlint stays clean; `ime-enter-guard-missing` (now 0)
and the oxlint baseline (9 warnings) moved upstream; `ts-orphan-exports-and-stubs` measures 253 / 254 after an upstream
change wired an export (not lowered here).

## Verification Proofs

On `658320fb68` (the merged code head; the devlog commit on top changes only this file), Linux lane machine:

- RED first: `scripts/lib/ratchet-client-core.test.ts` failed before each scanner step (missing exports, then the
  Zone B, A-Gate and C-Gate fixtures); GREEN now, 8/8.
- `pnpm check:ratchets` exit 0: `goat2-client-impure-imports` 0/0, `goat2-client-runtime-zone-impure-imports` 0/0,
  `client-runtime-nonshim-prod-files` 415/415 (was 464), unwired seams pass.
- `pnpm check:frontend --changed origin/goat2` ok (843 allowlisted, 0 new, 0 added, 0 loosened, 0 grown);
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `node scripts/check-surface-parity.ts` 0 findings.
- `pnpm -r typecheck` exit 0 (`@goat2/client` runs `tsc` for both zones).
- `@goat2/client` 224 files / 2175 tests; `@goat2/client-runtime` 425 files / 4756 tests (the tests that stayed reach the
  moved code through the forwarders).
- The Fast CI parity step and moved-module consumers: web 5 files / 58 tests (`coreParity`, `embeddedScriptTokens`,
  `composer/modelShortName`, `providerPort`, `lib/ratchets`); mobile unit 5 files / 53 tests (`coreParity`,
  `highlights.parity`, `hermesRuntimeSafety`, `startupModuleGraph`, `platformExportsCoverage`); mobile react 1 file /
  3 tests (`MobileGoatBotHomeWorker`).
- `pnpm --filter @goat2/oxlint-plugin test` 232/232; `pnpm lint:oxlint` exit 0 (9 warnings, 0 errors).
- actionlint 1.7.11 (the build `workflow-lint.yml` pins, checksum verified) exit 0.
- `node apps/web/scripts/check-entry-bundle.mjs` passes, and the base packages built the same way give identical
  numbers: entry 8,058,511 B raw / 2,442,165 B gzip, first frame identical in all five start states (before the merge:
  identical too, 9,537,479 / 2,895,147 B).
- `pnpm install --frozen-lockfile` accepts the 3-line lockfile change.
- Metro (on the package contents of `ac84857711`, unchanged since): `expo export:embed --platform android --dev false`
  exit 0; the bundle holds 46 of the 49 moved modules from their new paths (34 under `runtime/`, 12 under
  `src/shared/`), each once, behind 43 bundled forwarders.

NOT RUN: an iOS Metro bundle or simulator boot (no `apps/mobile` change; Linux machine).
NOT RUN: the scanner tests on Windows.
NOT RUN: Fast CI and the `ci:web`/`ci:mobile` opt-in jobs on GitHub (they run on the PR).

## Open Gaps

1. Later batches: the files listed under "Left for later batches"; the 8 held back for test-only exports need those
   exports removed or wired first.
2. Scanner follow-ups (C-Gate round 2, P3, fix forward): production files may import a `__tests__/` helper; `import
   defer` is not read (tsc reports it); an intersection inside a member's type in `runtime/webGlobals.d.ts` still widens
   that member, so the pin covers member names only; `globalThis` as a property name is a false positive; `rootDirs` and
   `moduleSuffixes` are not refused, string export targets are not type-checked and a JSONC tsconfig throws; `extends` is
   resolved from the scanner's repository root, not the measured one; Zone A's file-local declarations stay unrestricted
   (today `URL`, `TextEncoder`, `TextDecoder`, `setTimeout`, `clearTimeout`).
3. `scripts/unwired-seams-baseline.json` can be lowered to 253 by the lane that wired the export.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p13-m1m2-goat2-client-runtime-zone` | P13-M1/M2 lane | this slice | code head `658320fb68` (merged `origin/goat2` `c7b8b1fd6d`), PR open (2026-12-13) |

