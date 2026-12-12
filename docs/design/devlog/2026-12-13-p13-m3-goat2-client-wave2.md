# P13-M3: @goat2/client wave 2 (the next client-runtime batch into Zone A and Zone B)

## Goal

Part 13 slice M3, the second strangler wave after P13-M1/M2 (#5577): move the next set of
`packages/client-runtime/src` production files that the zone rules allow into `@goat2/client` (Zone A `src/` or
Zone B `runtime/`), each old path keeping a one-line `export * from "@goat2/client/..."` forwarder so no web, mobile
or desktop caller changes, and lower `client-runtime-nonshim-prod-files` to the measured count. The brief's target
is 415 -> 250 or less; the measured ceiling under the zone rules is far above that (see "Why not 250"), so this slice
takes every file the rules allow plus three enablers (dead exports, non-null assertions, shared modules) and reports
the root causes that a later slice has to decide.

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
  with no `@goat2/client` home (`relayJwt` needs `jose`, `composerContextReferences` needs remark/unified,
  `terminalOutput` needs `get-east-asian-width`, ...), or `@pierre/diffs`, `jszip`, `unbash`, remark.
- Observed (probe: the 87 files left after the rules below except the orphan rule, moved to Zone B by the move tool on
  a scratch tree): `tsc -p runtime/tsconfig.json` passes for every production file (one moved test read
  `process` and stays behind); `goat2-client-runtime-zone-impure-imports` 7 (bare `@goat2/client` not yet split by
  name: fixed in the tool); `lifted-v1-package-stale-files` 34 (moved tests' entries: pruned by the tool);
  `client-runtime-nonshim-prod-files` 327; the unwired-seams audit adds 29 orphans in 21 files (exports only tests,
  or nothing, name); client-runtime tests that stay behind and `vi.mock("@goat2/shared/goatConnect")` no longer reach
  the moved `connection/*` modules (registry, supervisor, routes).
- Observed: of the 172, these cannot move under the zone rules: DOM or host globals (`device/stream`,
  `device/frame`, `textPaste`, `preview/serverBrowserStream`, `platform/storageDocument`,
  `state/attachmentUploadRegistry`, `voice-input/controller`, `projectFaviconCache`, `goat2/deviceMethods`,
  `goat2/machineIdentity`, `goat2/prMethods.writes`, `connection/hydrationScheduler`); timers or `console`
  (`device/duoControl`, `goat2/shellLive`, `mcpApps/host`, `platform/shellCacheEncoding`,
  `goat2/decisionMethod`, `goat2/shellProjection`); `goat2/wire` (`globalThis.crypto`, timers; 18 `goat2/*`
  method modules depend on it); over 1000 lines (`goat2/prMethods`, `goat2/threadProjection`); partial forwarders
  whose leftover helpers stay with v1 (`filePreview`, `hubNodes`, `hubDevices`, `pullRequestQuery`,
  `pullRequestSavedViews`, `scheduledTaskWebhook`, `goatBot/faceMotion`, `goatBot/pullRequestChips`,
  `state/hubLinkTraffic`, `state/threadSort`); test fixtures under a production name (`rpc/sessionTestFixtures`,
  `state/orchestrationV2TestFixtures`, `state/pullRequestRouting.testkit`, `goatBot/faceGeometry.testkit`); read by
  path (`device/hubAccess`, Metro); an unwired-seams baseline item (`goat2/promptSuggestions`); and every file that
  imports one of them.
- Observed: `apps/mobile` reads `crypto` through `expo-crypto`, so Hermes has no `crypto` global to add to
  `runtime/webGlobals.d.ts`; timers alone would move 5 more files, too few for a change to the zone's globals.

## Plan

### Move tool (scratch, not committed; same rules as #5577)

For each planned file the tool writes the file at its new path with only its import specifiers changed, and replaces
the old file with `export * from "@goat2/client/runtime/<path>";` (Zone B) or `export * from "@goat2/client/<subpath>";`
(Zone A). Specifiers: a moved or Zone-local target becomes a relative path inside the zone; a Zone A target from Zone B
becomes `@goat2/client/<subpath>` (adding an explicit subpath if the module has none); a forwarder, the bare
`@goat2/client` barrel or an `@goat2/shared` forwarder is split by name: each imported name is followed through its
alias chain to the first module the zone may import, and the declaration is rewritten to import it from there (type
modifiers and aliases kept). Package specifiers (`effect`, `@goat2/contracts`, `@goat2/contracts-rs`) stay. Anything
else is an error, and the file does not move.

### Which files move

A `client-runtime/src` production file moves when its whole closure resolves into the zone, it reads no global outside
the zone's list, it is not a partial forwarder, a test fixture, read by path or an unwired-seams baseline item, it has
at most 1000 lines, its move adds no orphan export, and it has no non-null assertion, `any` cast or suppression (the
budget ratchets apply once it leaves the lifted list). It goes to Zone A (`src/shared/`, explicit kebab-case subpath,
named by hand as #5577 did) when its closure needs only `@goat2/contracts-rs` and Zone A; otherwise to Zone B at its
`client-runtime/src` path. A barrel (`index.ts` of re-exports only) whose members all moved, or are already
forwarders, has its specifiers rewritten to the package paths and becomes a shim.

### Enablers (each its own commit, before the move commit)

1. **Dead exports.** For an orphan the probe found (an export no non-test file names and its own file names once), the
   export and the test cases that only exercise it are deleted when no other test or app names it. Kept, with their
   file behind: test hooks (`resetTaskReadAcknowledgementsForTests`, `resetThreadStreamDiagnosticsForTest`) and
   `GOAT_BOT_COLORS` (an `apps/mobile` test reads it).
2. **Non-null assertions.** Files whose only blocker is `!` (`notes/line-diff`, `state/terminalOutput`,
   `state/usageProgress`, `state/subagentRuntime`, `state/providerInstanceDisplay`, `worktreeSetup`,
   `connection/pullRequestRoutingPermissions`, and the others the tool reports) get the assertion replaced in place
   with a narrowing that keeps behavior for every reachable input; each file's tests run before and after.
3. **Shared modules.** `@goat2/shared` modules (L1-lifted, "shrinking into L1") whose move lets client-runtime files
   move go to Zone B at `runtime/shared/<file>` with an `@goat2/shared` forwarder at the old path, under the same
   rules; partial forwarders whose leftover helpers only v1 tests call stay.

### Tests

A moved file's sibling test moves with it when its imports fit the zone (`vite-plus/test` becomes `vitest`); a test on
`@effect/vitest`, Node globals or a client-runtime test helper stays in client-runtime and reaches the module through
the forwarder. A staying test that `vi.mock`s a module a moved file now imports from its `@goat2/client` home mocks
that home instead (the forwarder re-exports the mocked module, so unmoved callers see the same mock).

### Lists, manifests, ratchets

- `scripts/lifted-v1-package-files.json`: moved tests' old paths leave (forwarders stay listed).
- `packages/goat2-client/package.json`: `effect` (`catalog:`) joins the dependencies (the Zone B ratchet already allows
  it; the lockfile gains the 3 lines `pnpm install --frozen-lockfile` accepts); new Zone A subpaths.
- `scripts/ratchets.json`: `client-runtime-nonshim-prod-files` lowered to the measured count; no ceiling rises.
- `scripts/unwired-seams-baseline.json`: lowered by the removed items only if the audit reports them gone.
- `CREDITS.md` / `docs/PROVENANCE.md` rows naming a moved file's GOAT 2 location point at the new path.

## Invariants

- No production file under `apps/` changes; every caller keeps its import path.
- Moved code is the same bytes apart from import specifiers, except the commits of enablers 1 and 2, which change no
  reachable production behavior.
- `goat2-client-impure-imports` and `goat2-client-runtime-zone-impure-imports` stay 0; no ratchet max goes up; the
  unwired-seams audit adds no item.

## Acceptance criteria and the commands that prove them

1. Zones clean: `pnpm check:ratchets` exit 0 with both zone ratchets 0/0 and `client-runtime-nonshim-prod-files` at
   the new ceiling; `node scripts/audit-unwired-seams.ts` passes.
2. Types: `pnpm -r typecheck` exit 0 (`@goat2/client` checks both zones).
3. Behavior: `pnpm --filter @goat2/client test`, `pnpm --filter @goat2/client-runtime test`, `pnpm --filter
   @goat2/shared test` (if enabler 3 lands), the web and mobile tests that import moved modules (`coreParity`,
   `hermesRuntimeSafety`, `startupModuleGraph`, `platformExportsCoverage` and the importers the tool lists).
4. Layers and discipline: `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts
   origin/goat2 HEAD`, `node scripts/check-surface-parity.ts`, `pnpm lint:oxlint`.
5. Bundles: `node apps/web/scripts/check-entry-bundle.mjs` on base and head, same entry and first-frame sizes.
6. Lockfile: `pnpm install --frozen-lockfile`.
7. CI on the exact head: PR Fast Gate plus `ci:web` and `ci:mobile` (the moved modules ship to both).

## Why not 250

Measured on the base: reaching 250 needs 165 files moved. Under the zone rules the ceiling with all three enablers is
about 110. What holds the rest, by size:

| Blocker | Files it holds | What would release it |
|---|---|---|
| `@goat2/usage-model` through `goat2/providersConfig` and `goat2/usageMethods` | 123 (overlapping) | move usage-model into Zone B, or allow it there (a zone contract decision) |
| `goat2/wire` (`globalThis.crypto`, timers) | 18 method modules | inject the id source and timers (it already takes a `timers` port) |
| `@goat2/shared` modules with npm deps (`jose`, remark/unified, `get-east-asian-width`) | about 40 | ports or a split of those modules |
| `goat2/threadProjection` (1984 lines), `goat2/prMethods` (1242) | 7 | split under 1000 lines |
| DOM and timer code | 18 | stays with the platform |

## Plan audit (A-Gate)

(pending)

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/ce0a1bc2` | P13-M3 lane | this slice | base `e4d2a513d27` (2026-12-13) |

