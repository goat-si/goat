# P13-M3: @goat2/client wave 2 (the next client-runtime batch into Zone A and Zone B)

## Goal

Part 13 slice M3, the second strangler wave after P13-M1/M2 (#5577): move the next set of
`packages/client-runtime/src` production files that the zone rules allow into `@goat2/client` (Zone A `src/` or
Zone B `runtime/`), each old path keeping a one-line `export * from "@goat2/client/..."` forwarder so no web, mobile
or desktop caller changes, and lower `client-runtime-nonshim-prod-files` to the measured count.

The brief asked for 415 -> 250 or less (165 files). Measured on the base, the zone rules with no change to the zone
contract and no deleted code allow 62; "Why not 250" lists what holds the rest and what each lever would add.

Constraints from the brief: `goat2-client-impure-imports` and `goat2-client-runtime-zone-impure-imports` stay 0,
unwired seams do not rise, the web entry bundle stays the same, no file of `apps/web/src/v1/runtime-overrides` or
`apps/mobile` production code changes.

## Baseline & Audit Evidence

- Base `origin/goat2` `e4d2a513d27` (2026-12-13; includes #5577 `4433615feaa` and #5582 `a99696f0cce`).
  Class C3: package boundaries, two packages' exports, ratchet lists and a 3-line lockfile change; no wire contract.
- Observed (`scripts/lib/ratchet-lattice.ts` over the base): 415 non-shim production files, 414 under
  `packages/client-runtime/src` plus `vite.config.ts`.
- Observed (a TypeScript program over `packages/client-runtime` resolving every imported name to its declaring file,
  through forwarders, `@goat2/shared` forwarders and the bare `@goat2/client` barrel): 172 of the 414 reach nothing
  beyond Zone B's set (`effect`, `@goat2/contracts`, `@goat2/contracts-rs`, `@goat2/client`). The other 242 reach
  `@goat2/usage-model` (123, through `goat2/providersConfig` and `goat2/usageMethods`), an `@goat2/shared` module
  with no `@goat2/client` home (`relayJwt` needs `jose`, `composerContextReferences` remark/unified,
  `terminalOutput` `get-east-asian-width`, ...), or `@pierre/diffs`, `jszip`, `unbash`, remark.
- Observed, of the 172: DOM or host globals (`device/stream`, `device/frame`, `textPaste`,
  `preview/serverBrowserStream`, `platform/storageDocument`, `state/attachmentUploadRegistry`,
  `voice-input/controller`, `projectFaviconCache`, `goat2/deviceMethods`, `goat2/machineIdentity`,
  `goat2/prMethods.writes`, `connection/hydrationScheduler`); timers or `console` (`device/duoControl`,
  `goat2/shellLive`, `mcpApps/host`, `platform/shellCacheEncoding`, `goat2/decisionMethod`, `goat2/shellProjection`);
  `goat2/wire` (`globalThis.crypto` and timers; the `goat2/*` method modules import it); over 1000 lines
  (`goat2/prMethods`, `goat2/threadProjection`); partial forwarders whose leftover helpers stay with v1 (`filePreview`,
  `hubNodes`, `hubDevices`, `pullRequestQuery`, `pullRequestSavedViews`, `scheduledTaskWebhook`,
  `goatBot/faceMotion`, `goatBot/pullRequestChips`, `state/hubLinkTraffic`, `state/threadSort`); fixtures under a
  production name (`rpc/sessionTestFixtures`, `state/orchestrationV2TestFixtures`, `state/pullRequestRouting.testkit`,
  `goatBot/faceGeometry.testkit`); read by path (`device/hubAccess`, Metro); an unwired-seams baseline item
  (`goat2/promptSuggestions`); non-null assertions (`notes/line-diff`, `state/terminalOutput`, `state/usageProgress`,
  `state/subagentRuntime`, `state/providerInstanceDisplay`, `worktreeSetup`,
  `connection/pullRequestRoutingPermissions`, `goat2/threadProjectionDetails`, `goat2/threadStreamCache`,
  `goat2/threadRegistry`); and exports that only tests (or nothing) name, which become orphans once the file is
  budgeted: 29 in 21 files (`connection/desktopLocal`, `connection/reconnectBackoff`, `connection/wakeups`,
  `errors/orchestration`, `errors/transport`, `goat2/phonePolicy`, `goatBot/availability`, `goatBot/avatar`,
  `goatBot/botColor`, `goatBot/botRoster`, `goatBot/newBots`, `goatBot/quote`, `goatBot/taskReadAcknowledgement`,
  `goatBot/taskVisibility`, `memoryPresentation`, `notes/embeds`, `platform/orchestrationCache`,
  `relay/connectReverification`, `relay/errorPresentation`, `state/hubFleet`, `state/threadStreamDiagnostics`) plus
  `computerUse/readinessSteps` and `state/threadHistoryMerge`. Every file that imports one of them stays too.
- Observed: `apps/mobile` reads `crypto` through `expo-crypto`, so Hermes has no `crypto` global for
  `runtime/webGlobals.d.ts`; timers alone would move 5 more files.

## Plan (revised after plan audit round 1)

### Move tool (scratch, not committed; same rules as #5577)

For each planned file the tool writes the file at its new path with only its import specifiers changed and replaces
the old file with `export * from "@goat2/client/runtime/<path>";` (Zone B) or `export * from "@goat2/client/<subpath>";`
(Zone A). A moved or zone-local target becomes a relative path inside the zone; a Zone A target from Zone B becomes
`@goat2/client/<subpath>`; a forwarder, the bare `@goat2/client` barrel or an `@goat2/shared` forwarder is split by
name, each name followed through its alias chain to its declaring module (never a sub-barrel under `src/exports/` or an
`index.ts`), with `type` modifiers and aliases kept; a declaring Zone A module without a subpath gets an explicit
kebab-case one. Package specifiers (`effect`, `@goat2/contracts`, `@goat2/contracts-rs`) stay. It fails closed: an
unresolved or disallowed specifier, a whole-module import of a module that stays, a default export (`export *` does
not forward it), a dynamic `import()`, `import type` or `vi.mock` target it cannot place, or a Zone A file importing
Zone B stops the file.

### Which files move

A `client-runtime/src` production file moves when its whole closure resolves into the zone, it has no default export,
it is not a partial forwarder, a fixture, read by path or an unwired-seams baseline item, it has at most 1000 lines and
no non-null assertion, `any` cast or suppression, its move adds no orphan export, and the zone's `tsc` accepts it (no
global outside `runtime/webGlobals.d.ts`). It goes to Zone A (`src/shared/`, a hand-picked kebab-case subpath, as #5577
did) when its closure needs only `@goat2/contracts-rs` and Zone A and it reads no `URL`; otherwise to Zone B at its
`client-runtime/src` path. `@goat2/shared` modules (L1-lifted, `scripts/frontend-layers.json` lets them import L1)
move under the same rules, to Zone A `src/shared/` or Zone B `runtime/shared/`, only when a moving client-runtime file
needs them. A barrel whose members all moved becomes a shim of package specifiers. Measured result: 61 client-runtime
files (56 to Zone B, 5 to Zone A), the `scheduledTasks/index.ts` barrel and 4 `@goat2/shared` modules (`dpopCommon`,
`orchestrationV2ThreadError`, `parseUrl` to Zone B, `goatMcpToolDefinition` to Zone A); 12 new explicit Zone A
subpaths (6 for the moved Zone A files, 6 for modules already in `src/` that moved files import by name).

Not taken (plan audit round 1): deleting test-only exports and their tests, and rewriting non-null assertions. Those
files stay in client-runtime.

### Tests

A moved file's sibling test moves with it when its imports fit the zone (`vite-plus/test` becomes `vitest`) and it
reads no global outside the zone; a test on `@effect/vitest`, a Node, timer, `console` or DOM global, or a
client-runtime test helper stays in client-runtime and reaches the module through the forwarder. A staying test whose
`vi.mock` no longer reaches a moved module's dependency mocks the module that dependency resolves to; the test's own
assertions (which failed without the mock) prove the mock intercepts. A new client-runtime test imports every one-line
forwarder in `client-runtime/src` and `shared/src` next to its target and asserts the same export names and identical
bindings (one module instance under Vite's resolver).

### Lists, manifests, ratchets

- `scripts/lifted-v1-package-files.json`: moved tests' old paths leave (forwarders stay listed).
- `packages/goat2-client/package.json`: `effect` (`catalog:`, 4.1.3 like every other workspace package) joins the
  dependencies (the Zone B ratchet already allows it; the lockfile gains 3 lines); the new Zone A subpaths.
- `scripts/ratchets.json`: `client-runtime-nonshim-prod-files` lowered to the measured count; no ceiling rises.
- `CREDITS.md` / `docs/PROVENANCE.md` rows naming a moved file's GOAT 2 location point at the new path.

## Invariants

- No production file under `apps/` changes; every caller keeps its import path.
- Moved code is the same bytes apart from import specifiers (`git diff -C` shows copies); each forwarder's TypeScript
  export surface (names, value/type) equals the moved module's surface on the base.
- `goat2-client-impure-imports` and `goat2-client-runtime-zone-impure-imports` stay 0; no ratchet max goes up; the
  unwired-seams audit adds no item.

## Acceptance criteria and the commands that prove them

1. Zones clean: `pnpm check:ratchets` exit 0 with both zone ratchets 0/0 and `client-runtime-nonshim-prod-files` at
   the new ceiling; `node scripts/audit-unwired-seams.ts` adds no item.
2. Surface: the tool's export-surface comparison (base vs head, every moved path) reports no difference; the forwarder
   identity test passes.
3. Types: `pnpm -r typecheck` exit 0 (`@goat2/client` checks both zones; web, mobile and desktop included).
4. Behavior: `@goat2/client`, `@goat2/client-runtime` and `@goat2/shared` suites; the web and mobile tests that import
   moved modules (`coreParity`, `hermesRuntimeSafety`, `startupModuleGraph`, `platformExportsCoverage` and the
   importers of the moved paths).
5. Layers and discipline: `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts
   origin/goat2 HEAD`, `node scripts/check-surface-parity.ts`, `pnpm lint:oxlint`.
6. Bundles: the web production build on base and head, content compared with hashes normalized
   (`node apps/web/scripts/check-entry-bundle.mjs` sizes too); an Android Metro production bundle
   (`expo export:embed --platform android --dev false`) holds each moved module once, at its new path.
7. Lockfile: `pnpm install --frozen-lockfile`.
8. CI on the exact head: PR Fast Gate plus `ci:web` and `ci:mobile` (the moved modules ship to both).

## Why not 250

Reaching 250 needs 165 files moved; this slice moves 62. Measured over the dependency graph (TypeScript-resolved
imports, the same rules), each lever added on top of the ones above it:

| Lever | Files moved (cumulative) | Ceiling | What it needs |
|---|---|---|---|
| This slice's rules | 62 | 353 | (this PR) |
| Exports that only tests name, wired or removed (44 in 30 files; `relay/connectReverification` and `goat2/phonePolicy` among them) | 112 (+50) | 303 | an owner decision per capability (plan audit round 1) |
| Non-null assertions rewritten (`notes/line-diff`, `state/terminalOutput`, `goat2/threadRegistry`, ...) | 127 (+15) | 288 | a rewrite TypeScript accepts without `!`, a cast or a new default |
| `goat2/wire` takes its id source and timers by injection (it already takes a `timers` port), timers in Zone B | 158 (+31) | 257 | a behavior-preserving refactor of the phone wire and a Zone B globals decision |
| `goat2/threadProjection` (1984 lines) and `goat2/prMethods` (1242) split | 161 (+3) | 254 | splits under 1000 lines |
| `@goat2/usage-model` movable (its `v1Bridge` reads `window`) | 163 (+2) | 252 | a usage-model slice |

So 250 is within reach only with every lever and a few DOM separations besides; the largest single step is the first
one. The rest of client-runtime is platform-bound or npm-bound: DOM and canvas code, `@pierre/diffs`, `jszip`,
`unbash`, remark/unified through `@goat2/shared`, `jose` through `relayJwt`.

## Plan audit (A-Gate)

### Round 1 (on a8f81969224): codex `gpt-6.1-terra` xhigh, FAIL

- P1, enabler 1 deleted test-only exports and the tests asserting them (PR authorization scope parity in
  `goat2/phonePolicy`, reauthentication in `relay/connectReverification`): dropped; those files stay.
- P1, the scratch tool did not parse and proved no export or identity parity: fixed (it parses, runs, fails closed);
  an export-surface comparison against the base and a runtime identity test were added to the plan.
- P1, acceptance lacked Metro, module identity, desktop and bundle content checks: added (criteria 2, 3, 6).
- P2, staying tests' mocks: retargeted to the resolved dependency, proven by the tests' own assertions.
- P2, non-null assertions: no rewrite keeps the erased runtime behavior without a cast or default; dropped.
- P2, shared moves: only the 4 modules moving files need, with consumer, layer and shared-suite checks.
- Zone A for true A-eligible closures (as #5577), Zone B for the rest: kept; files reading `URL` go to Zone B.
- `effect` pinned by the catalog: frozen lockfile and Metro single instance checked (criteria 6, 7).
- "Why not 250" remeasured with each lever's count instead of a single estimate.

### Round 2 (on 685c18f9381 and an uncommitted probe of the move): same reviewer (continued), PASS

No P0/P1; it reran the export-surface comparison itself (66/66, 0 program errors) and checked the barrel splits. P2s,
taken: the comparison script exits non-zero on a program diagnostic or an empty surface and resolves the repository path
to an absolute one (a relative path had produced false mismatches); the identity test covers all 65 forwarders of this
slice (checked against the move list); the Metro check counts `effect` instances, not only moved modules; every
comparison is pinned to `e4d2a513d27`.

## Build

On the base, as commits on top of the plan (each verified before the next):

- `2b665788968` the move: the tool run over the measured list, the 3 lockfile lines, the 20 pruned lifted-list
  entries and the 7 retargeted mocks.
- `a2ece4c2574` `packages/client-runtime/src/forwarders.test.ts`: imports every one-line forwarder in client-runtime and
  shared beside its target and asserts the same export names and identical bindings. RED first: with
  `export default 1;` appended to `runtime/connection/model.ts` it failed (1 of 163, the forwarder lost the default);
  GREEN after removing it (163/163). All 65 forwarders of this slice are among the 162 it checks.
- `582e2c0aff9` `client-runtime-nonshim-prod-files` 415 -> 353; `CREDITS.md` (2 rows) and `docs/PROVENANCE.md` (2
  rows) name the new paths; the `@goat2/client` README says `@goat2/shared` modules move the same way.

## Verification Proofs (on `582e2c0aff9`, base `e4d2a513d27`)

- Export surface: the tool's TypeScript comparison, recorded on the base and checked on the head, 66/66 paths (65
  forwarders and the barrel) with the same names and value/type kinds, 0 program errors.
- `pnpm check:ratchets` exit 0: `goat2-client-impure-imports` 0/0, `goat2-client-runtime-zone-impure-imports` 0/0,
  `client-runtime-nonshim-prod-files` 353/353, `lifted-v1-package-stale-files` 0/0, unwired seams add no item
  (`ts-orphan-exports-and-stubs` 253/254, the improvement is upstream).
- `node scripts/check-discipline.ts e4d2a513d27 HEAD` 0 findings; `node scripts/check-surface-parity.ts` 0 findings;
  `pnpm check:frontend --changed e4d2a513d27` ok (843 allowlisted, 0 new, 0 added, 0 loosened); `pnpm lint:oxlint`
  exit 0, no warning in the three packages.
- `pnpm -r typecheck` exit 0, 20 packages (web, mobile and desktop included).
- Tests: `@goat2/client` 244 files / 2356 tests; `@goat2/client-runtime` 407 / 4744 (the forwarder test and every
  test that stayed); `@goat2/shared` 115 / 1773; mobile unit and react 43 files / 568 passed, 1 skipped (the 13 tests
  that import a moved path, the 25 tests beside production files that do, and `coreParity`, `highlights.parity`,
  `hermesRuntimeSafety`, `startupModuleGraph`, `platformExportsCoverage`); web unit 17 files / 129 tests (the 10
  tests beside importers of moved paths, `clipboardPath`, `lib/ratchets`, `coreParity`, `providerPort`,
  `embeddedScriptTokens`, `modelShortName`).
- Web bundle: `node apps/web/scripts/check-entry-bundle.mjs --report` on the base and the head, both passing with the
  same sizes (entry 8,050,796 B raw / 2,439,296 B gzip; each first frame equal), and the 884 written files are
  byte-identical, file names and content hashes included, while the head's module graph holds the new
  `runtime/` and `src/shared/` paths (11 head-only modules).
- Metro: `expo export:embed --platform android --dev false` exit 0 on the head; the source map holds 64 of the 65
  moved modules, each once, at the new path (`connection/establishmentProgress` is not reachable from the app), 61
  old forwarder paths, and one `effect` (one package root, one `Effect` module; no path through
  `packages/goat2-client/node_modules`).
- `pnpm install --frozen-lockfile` accepts the lockfile.

NOT RUN: an iOS Metro bundle or a simulator boot (no `apps/mobile` production change; the Android Metro bundle above
covers the resolver).
NOT RUN: the full web and mobile suites locally (the `ci:web` and `ci:mobile` jobs run them on the PR head).
NOT RUN: the desktop main-process tests (`apps/desktop` resolves no moved path; `pnpm -r typecheck` covers its types).

## Code review (C-Gate) round 1 (on `582e2c0aff9`)

Codex `xai/grok-4.7` xhigh: PASS (no P0/P1); codex `anthropic/claude-opus-5-5` xhigh: PASS (no P0/P1). Both rechecked
the bytes (every changed line of the 85 copies is an import or export line), the bindings (each import resolves to the
same declaring symbol at the old and new path), the forwarders, the zones, the lists, the lockfile and the Metro and web
artifacts. Fixed forward on top:

- Eight more client-runtime tests mocked `@goat2/shared/goatConnect` (grok P3, opus P3); the moved `connection/routes`
  and `webhookAddress` read `@goat2/client/goat-connect`, so the route-enabled checks ran with GOAT Connect off where the
  base ran them on (no assertion depended on it, 81/81 either way). They now mock `@goat2/client/goat-connect` like the
  first seven; the `@goat2/shared` path forwards to it, so unmoved callers see the same mock.
- "Why not 250" (opus P2): the lever rows are now cumulative measurements (above).
- This devlog's Zone A counts, `CREDITS.md` (`scheduledTasks/index.ts` and `scheduleLabel.ts` are **adapted** now, their
  specifiers changed) and two `@goat2/client` comments that still named the old `threadProjectionSubagents` path
  (opus P3).

## Merge of origin/goat2 and the final local gate (owner CI policy 2026-12-13)

Merged `origin/goat2` `84b11b74adc` (11 commits, #5636 P13-3 among them) as `d08f3a3e3e2`, no conflicts; no upstream
commit touched a moved file. The owner's policy of 2026-12-13 asks for every gate to run locally and the PR to open
with Fast CI only (no `ci:*` label). On `d08f3a3e3e2` (this Mac at load 25-80 while other lanes built):

- `pnpm check:ratchets` exit 0 (zones 0/0, `client-runtime-nonshim-prod-files` 353/353, lifted stale 0/0, unwired
  seams add no item, `ts-orphan-exports-and-stubs` 252/254 from upstream); `node scripts/check-discipline.ts
  origin/goat2 HEAD` 0 findings; `node scripts/check-surface-parity.ts` 0 findings; `pnpm check:frontend --changed
  origin/goat2` ok; `pnpm check:i18n` 9 languages, 0 missing, 0 problems; `pnpm lint:oxlint` exit 0.
- `pnpm -r typecheck` exit 0, 20 packages.
- `@goat2/client` 244 files / 2356 tests; `@goat2/client-runtime` 407 / 4744; `@goat2/shared` 115 / 1773.
- Mobile (`vp test run --project unit --project react`): 1055 files / 9757 passed, 1 skipped, exit 0.
- Web unit (`vitest run --project unit --project unit-compiled`): 1159 of 1177 files passed in the full run at load
  about 80. The 18 that failed (sidebar, settings, shortcuts, bot chat tabs: timeouts and late renders) pass on the
  head when rerun at load 23 (20 project entries, 134/134); at load 50, 8 of them failed on `origin/goat2`
  `84b11b74adc` without this change too.
- Web browser (`vitest run --project browser`, Chromium): 190 of 194 files passed; the 4 that failed (three forge
  click or poll timeouts and a compositor measure in `perf/threadsScreenSurfaces`) pass on rerun (98/98).
- Desktop (`node --test`): 1786 tests, 1780 passed, 6 skipped, 0 failed, run with `MallocNanoZone`,
  `MallocSpaceEfficient` and `GOAT2_HOST_MALLOC_ENV` unset. With them inherited from the GOAT host this shell runs in,
  `hostSupervisor.test.ts` "only the spawned host gets the macOS allocator settings" fails (the test reads the
  ambient environment); under load six timing tests (`ScreenTab*`, `PdfTextBounds`, the login-shell probe) also
  failed and pass at load 22. No `apps/desktop` file imports a moved path.

NOT RUN: `cargo` (no Rust change); an iOS bundle or simulator boot (no `apps/mobile` production file changed).

## Open Gaps

1. The levers in "Why not 250", each its own slice: the exports only tests name (owner decision per capability), the
   non-null rewrites, `goat2/wire` injection, the two large-file splits, `@goat2/usage-model`.
2. `src/mediaPath.ts` and the moved `src/shared/markdownImages.ts` both define `markdownImageSourceFragment`;
   `src/appState/notifications.ts` and `src/quietHours.ts` both define `DEFAULT_HOST_NOTIFICATION_SETTINGS` (found by
   an identity probe; the duplicates predate this slice and now sit in one package).
3. Scanner follow-ups listed by #5577 stay open.
4. `apps/desktop/src/hostSupervisor.test.ts` fails inside a GOAT host that already sets `MallocNanoZone`; it should build
   its expectation from a scrubbed environment (`cleanHostTestEnv`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/ce0a1bc2` | P13-M3 lane | this slice | code head `d08f3a3e3e2` (merged `origin/goat2` `84b11b74adc`; slice on base `e4d2a513d27`), PR open (2026-12-13) |
