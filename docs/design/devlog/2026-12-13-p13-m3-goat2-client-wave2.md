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
files (7 to Zone A), the `scheduledTasks/index.ts` barrel and 4 `@goat2/shared` modules (`dpopCommon`,
`orchestrationV2ThreadError`, `parseUrl` to Zone B, `goatMcpToolDefinition` to Zone A); 12 new explicit Zone A
subpaths (7 for modules already in `src/` that moved files import by name).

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

Reaching 250 needs 165 files moved; this slice moves 62. Measured over the dependency graph (each lever's added files
counted with the others already applied), the levers that keep the zone contract are:

| Lever | Files it would add | What it needs |
|---|---|---|
| Delete or wire exports that only tests name (44 such exports in 30 files, 23 of them in client-runtime; `relay/connectReverification` and `goat2/phonePolicy` among them) | about 27 | an owner decision per capability (plan audit round 1) |
| Rewrite non-null assertions with identical runtime behavior | about 7 | a rewrite TypeScript accepts without `!`, `as` or a new default |
| Inject an id source and timers into `goat2/wire` (it already takes a `timers` port) | with the two above, about 30 more `goat2/*` method modules | a behavior-preserving refactor of the phone wire |
| More `@goat2/shared` modules (`toolActivity`, `preview`, `sshRuntimeProtocol`, ...) | about 20 | their test-only exports resolved first |
| Split `goat2/threadProjection` (1984 lines) and `goat2/prMethods` (1242) | about 5 | splits under 1000 lines |

All of them together reach about 126 files, still above 250 (about 289). What holds the remaining `165 is
platform-bound or npm-bound: DOM and canvas code, `@pierre/diffs`, `jszip`, `unbash`, remark/unified through
`@goat2/shared`, `jose` through `relayJwt`, and `@goat2/usage-model` (whose `v1Bridge` reads `window`).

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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/ce0a1bc2` | P13-M3 lane | this slice | base `e4d2a513d27` (2026-12-13) |
