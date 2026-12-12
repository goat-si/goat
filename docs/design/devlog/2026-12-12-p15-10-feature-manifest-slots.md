# P15-10: compile-time FeatureManifest slots and zero-core-diff feature migration

## Goal

A web or desktop feature (a panel, a page, a timeline item renderer) is added by dropping a folder under
`apps/web/src/features/<name>/` with a static `manifest.ts` and regenerating `featureIndex.gen.ts`. No shell file
changes, the entry bundle gains no bytes, and when the connected host lacks what the feature needs, the slot shows a
localized "host too old" notice instead of a broken feature. Bot Inspector, Media Studio and the MCP app frame are the
first three features moved onto this path, with unchanged behavior. There is no runtime plugin system: every feature is
compiled in, and `load()` is a static `import()` the bundler splits into its own chunk.

## Baseline & Audit Evidence

Baseline: origin/goat2 at 7b0ec1c730 (2026-12-12).

Observed (commands run on the baseline):

- `node apps/web/scripts/check-entry-bundle.mjs`: entry closure 9,537,479 B raw / 2,895,154 B gzip (budget 9,600,000 /
  2,915,000). The entry closure holds `app/Workspace.tsx`, `components/chat/TimelineAssistantRows.tsx` and
  `components/chat/McpAppFrame.tsx` (37,338 rendered bytes). Bot Inspector and Media Studio are already lazy chunks.
- The desktop and web wire has no hello frame. `host_status` (contracts-rs `HostFrame`) is the capability
  advertisement: about 99 optional fields, most of them boolean flags. Nothing on it names a contracts version.
- `apps/web/src/app/Workspace.tsx` is 995 lines (cap 1000, scripts/ratchets.json `file-lines-over-1000`);
  `scripts/lib/ratchets.ts` is 991.
- Import graph (inferred from reading the code): BotInspector.tsx plus ten modules only it uses (BotActivityBuckets,
  BotLibrary, BotOverviewBody, BotOverviewRoutines, BotOverviewTasks, PoolPrimaryCard, ProactiveInspectorSection,
  VisibleSpin, botSuggestions, libraryItems); MediaStudioMode.tsx plus six (MediaGallery, MediaMaskPainter,
  MediaPromptBar, MediaProvidersPanel, MediaStudioOptions, useMediaStudioController); McpAppFrame.tsx alone. Each also
  imports shared modules (host hooks, i18n, paper parts, shared bot-home and media-gen helpers). MediaStudioMode imports
  two layout constants from `shell/TopBar.tsx`.
- `scripts/frontend-layers.json` reserves L3 `features/<name>/` units, but only mobile declares them. Declaring them
  for web would forbid every feature import of web shell code (host hooks, i18n are L4 shell today).

## Decisions

- Class C3 with one C4 piece (an additive wire field). Full plan, A-gate audit, dual C-gate review.
- Package `@goat2/features` (`packages/goat2-features`, lattice L0, no dependencies, no React): `SlotId` (the seven
  ids), `FeatureManifest` in the shape the brief gives (generic over the module type and the capability name type),
  `FeatureModule`, and pure helpers: manifest validation, the `when` grammar (`key`, `!key`, `key=value`), slot
  selection (surface, `when`, `order`, then id) and the capability gate.
- Codegen `scripts/generate-feature-index.ts` (`--write`, `--check`): parses each
  `apps/web/src/features/*/manifest.ts` with the TypeScript compiler API and never runs it. A manifest is one exported
  object of literals plus `load: () => import("./<file>")` into its own folder; anything else is refused. The codegen
  validates the data with `@goat2/features`, refuses a registration into a slot no shell file hosts, and writes
  `apps/web/src/feature-slots/featureIndex.gen.ts` with the manifests as literals and a literal `import()` of each
  feature entry. `manifest.ts` is the typechecked source (`satisfies WebFeatureManifest`); it is never bundled, so it
  cannot carry side effects. `pnpm check:ratchets` runs `--check`.
- Loading reuses `deferredSurface`: `<FeatureSlot>` in the entry is a deferred surface over
  `feature-slots/FeatureSlotHost.tsx`, which holds the index, slot selection, the gate and the notices in one lazy chunk; each
  feature entry is another deferred surface. A new feature adds no module to the entry closure; the entry's code changes
  only in the index chunk's fixed-length hashed name (raw bytes equal; gzip may move by a few bytes).
  `ENTRY_FORBIDDEN_MODULES` gains `src/features/`, `FeatureSlotHost.tsx` and the index.
- Per slot instance: `pending` (the bot panel skeleton, the stage frame with the route fallback, a 320px skeleton for
  MCP app rows, which render synchronously today), `failure` (`notice`: the existing `DeferredLoadFailedNotice`
  with retry; `throw`: to the route's `LazyRouteBoundary`, which reloads once), `frame` around notices, and a `loaded`
  marker rendered only once the feature rendered (`LazyRouteLoaded` must not clear the reload guard early).
- Gate: a feature that requires nothing renders without waiting for the host. One that requires something stays pending
  until the first `host_status`, then gets its flags that are `true` and `contractsVersion` (absent on a real status = 0,
  an older host). No status is never read as 0. The gate runs before `load()`.
- `contractsMin` needs a host number: `host_status.contractsVersion` (optional u32, omitted when 0,
  `HOST_CONTRACTS_VERSION = 1` in goat2-contracts). phone_hello and the mesh protocol versions are different signals and stay
  as they are. The three migrated features need no capability and `contractsMin: 0`, so an older host keeps working.
- Boundary (allowlist, A-gate r1): a feature file may import packages by name, its own folder, `src/feature-sdk/`, the
  kit (`src/lib/`, `src/hooks/`, `src/components/ui/`), the shared prefixes and files listed in
  `scripts/lib/ratchet-features.ts` (host, i18n, paper, solar icons, assets and the bot-home, media-gen, artifacts,
  settings and fleet modules the three features share with the shell), and from `src/surfaces.ts` (the sanctioned v1
  barrel) only the five names they use. Never `src/app/`, `src/shell/`, `src/feature-slots/`, `main.tsx`,
  `App.tsx` or another feature. `src/feature-sdk/` imports app code only as types. Shell context reaches a feature
  only as slot props (Media Studio's rail width and title bar inset come in `layout`).
  - `core-imports-feature = 0`: no production file outside `src/features/` imports a feature, except the generated
    index's `import()` of each declared feature entry.
  - `feature-imports-core-internal = 0`: no feature import outside the allowlist, and no value import into app code from
    `src/feature-sdk/`.
- Slots hosted in this slice: `thread.sidePanel` (bot chat inspector, `when: panel=bot`), `thread.stage` (rail
  destination page, `when: mode=media`), `timeline.itemRenderer` (`when: item=mcp-app`). The other four ids are
  reserved; the codegen refuses registrations there until a shell file hosts them.
- Web features are not declared as lattice L3 units yet (see the audit line above); the two ratchets hold the boundary
  until Part 13 moves the host hooks and i18n into the kit.

## Acceptance criteria and proofs

| # | Criterion | Proof |
|---|---|---|
| 1 | `@goat2/features` contract and helpers | `pnpm --filter @goat2/features test`, typecheck |
| 2 | Codegen in sync, drift and bad manifests refused | `node scripts/generate-feature-index.ts --check`; scripts/lib tests |
| 3 | Slot host gate, stub (9 locales), pending, failure | web unit tests; `pnpm check:i18n` |
| 4 | Two ratchets at 0, each proven to catch a violation | `pnpm check:ratchets`; fixture tests |
| 5 | Three surfaces render through slots, behavior unchanged | moved tests pass; Chromium Light/Dark captures |
| 6 | RED to GREEN: a sample manifest registers with no shell diff, 0 entry bytes, and is stubbed without its capability | registration test, red run recorded |
| 7 | `host_status.contractsVersion` on the wire | goat2-contracts generated test, host-ws test |
| 8 | Entry delta <= 0 | `node apps/web/scripts/check-entry-bundle.mjs` |
| 9 | Gates | check:i18n, check:ratchets, check:frontend --changed origin/goat2, check-discipline, check-surface-parity, pnpm -r typecheck, web build |

### A-gate round 1 (xai/grok-4.7 xhigh, FAIL, 2026-12-13)

Five P1s, all taken into the decisions above: an allowlist instead of a denylist (the denylist missed
`src/surfaces.ts`); no status is never contracts 0 and the gate runs before `load()`; parse manifests with the
TypeScript API and emit literals; reuse `deferredSurface` and `LazyRouteBoundary` with a 320px MCP skeleton; update
`apps/web/v1-lift-manifest.json` when McpAppFrame moves. Also noted: the entry check is an absolute budget, so the
delta is computed against the baseline above.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/7dac7f5b | P15-10 lane | this slice | not pushed yet |

## Verification Proofs

NOT RUN: everything (plan phase).

## Open Gaps

- Slots `composer.chip`, `settings.section`, `palette.command` and `sidebar.section` have no shell host yet.

