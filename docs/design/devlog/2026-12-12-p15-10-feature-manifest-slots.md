# P15-10: compile-time FeatureManifest slots and zero-core-diff feature migration

## Goal

A web or desktop feature (a panel, a page, a timeline item renderer) is added by dropping a folder under
`apps/web/src/slot-features/<name>/` with a static `manifest.ts` and regenerating `featureIndex.gen.ts`. No shell file
changes, the entry bundle gains no bytes, and when the connected host lacks what the feature needs, the slot shows a
localized "host too old" notice instead of a broken feature. Bot Inspector, Media Studio and the MCP app frame are the
first three features moved onto this path, with unchanged behavior. There is no runtime plugin system: every feature is
compiled in, and `load()` is a static `import()` the bundler splits into its own chunk.

## Baseline & Audit Evidence

Baseline: origin/goat2 at 7b0ec1c730 (2026-12-12). Merged forward (no rebase) to origin/goat2 c7b8b1fd6d (2026-12-13),
which brought P14-4b (lazy English groups, entry budget lowered to 8,118,000 / 2,460,000) and the IME Enter guard.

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
  `apps/web/src/slot-features/*/manifest.ts` with the TypeScript compiler API and never runs it. A manifest is one exported
  object of literals plus `load: () => import("./<file>")` into its own folder; anything else is refused. The codegen
  validates the data with `@goat2/features`, refuses a registration into a slot no shell file hosts, and writes
  `apps/web/src/feature-slots/featureIndex.gen.ts` with the manifests as literals and a literal `import()` of each
  feature entry. `manifest.ts` is the typechecked source (`satisfies WebFeatureManifest`); it is never bundled, so it
  cannot carry side effects. `pnpm check:ratchets` runs `--check`.
- Loading reuses `deferredSurface`: `<FeatureSlot>` in the entry is a deferred surface over
  `feature-slots/FeatureSlotHost.tsx`, which holds the index, slot selection, the gate and the notices in one lazy chunk; each
  feature entry is another deferred surface. A new feature adds no module to the entry closure; the entry's code changes
  only in the index chunk's fixed-length hashed name (raw bytes equal; gzip may move by a few bytes).
  `ENTRY_FORBIDDEN_MODULES` gains `src/slot-features/`, `FeatureSlotHost.tsx` and the index.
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
  - `core-imports-feature = 0`: no production file outside `src/slot-features/` imports a feature, except the generated
    index's `import()` of each declared feature entry.
  - `feature-imports-core-internal = 0`: no feature import outside the allowlist, and no value import into app code from
    `src/feature-sdk/`.
- Slots hosted in this slice: `thread.sidePanel` (bot chat inspector, `when: panel=bot`), `thread.stage` (rail
  destination page, `when: mode=media`), `timeline.itemRenderer` (`when: item=mcp-app`). The other four ids are
  reserved; the codegen refuses registrations there until a shell file hosts them.
- Slot features live in `apps/web/src/slot-features/<name>/`, outside the lattice's `src/features/` (see "Merge with
  P13-2" below); to the frontend layer checker they are shell code, and the two ratchets hold their boundary until Part 13
  moves the host hooks and i18n into the kit and they can become L3 units.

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

## Build notes (B, 2026-12-13)

- Moved with `git mv` (history kept): Bot Inspector and its ten inspector-only modules plus `visibleSpin.css` to
  `apps/web/src/slot-features/bot-inspector/`; Media Studio and its six studio-only modules to `slot-features/media-studio/`;
  `McpAppFrame.tsx` to `slot-features/mcp-app/`, with their tests. Each folder has `manifest.ts` and `feature.tsx`
  (the module load() resolves). Shared modules stay where they are and are listed in `scripts/lib/ratchet-features.ts`
  (36 files, each also imported by the shell; the ratchet flags a listed file only features import).
- Shell: `app/Workspace.tsx` renders `<FeatureSlot slot="thread.sidePanel">` and `<FeatureSlot slot="thread.stage">` (995 -> 989
  lines); `components/chat/TimelineAssistantRows.tsx` renders `timeline.itemRenderer` for MCP app rows with a 320px skeleton
  in the frame's own look; `surfaces.ts` adds the slot host to the idle preload list.
- Media Studio gets the frame insets as `layout` and opens Settings > Secrets with `openSettings(SETTINGS_SECRETS_PATH)`.
- `budget.idleTimers: 0` made true: the codegen refuses any `setInterval` identifier in a feature (read from the TypeScript AST, so
  `window.setInterval`, `(0, setInterval)(...)` and a passed reference count, comments do not); the routines poll and the gallery's
  elapsed label kept ticking while the page was hidden and now use `lib/visibleInterval.ts` (the tasks ticker already stopped
  while hidden and uses it too). `BotOverviewRoutines.test.tsx` now fires the visibilitychange a browser fires on hide; its
  counts are unchanged (2 while hidden, 3 after showing).
- The gate test found a render loop in the first `useHostHello` (a fresh subscribe and hello object each render while the feed
  replays its status on subscribe); fixed with one subscribe per client and one hello per status frame.
- Baseline fact, not this slice: `node apps/web/scripts/check-web-flat.mjs` reports Tailwind classes never generated in four untouched
  files (NewFolderField, ComposerSuggestionGhost, FleetMachineSshRecovery, ForgeListViewSwitch) on origin/goat2 7b0ec1c730 too.

### C-gate round 1 (2026-12-13)

- codex xai/grok-4.7 xhigh: PASS, no P0/P1. P2: a remount could read a stale cached hello and `load()` a gated feature before
  the live status; computed `import()` was invisible to `core-imports-feature`. P3: the `setInterval` text search, the chunk
  budget measuring only the facade chunk, and slot keys colliding for one feature registered twice in a slot.
- codex anthropic/claude-opus-5-5 xhigh: FAIL, one P1: the base was stale. origin/goat2 had moved the entry budget (P14-4b), added
  `import "../i18n/groups/bot.ts"` to BotInspector and the IME guard to MediaGallery, both in files this slice moves. P2: the
  hello ignored the feed's `error` and `reset` events (a refused subscription left a gated slot on its skeleton forever; a
  reconnect unmounted a rendered feature). P3s as in round 1 plus `InspectorTab` declared twice, an unanchored entry-isolation
  pattern, `import.meta.glob`, and a `thread.stage` with no match rendering no frame.
- Fixed (205c5d9b50 and the merge dd1bc748f0): merged origin/goat2 once; BotInspector imports `../../i18n/groups/bot.ts`;
  MediaGallery keeps `isImeComposingEvent` from `../../ui-state/ime.ts`, which joins the feature public files. `useHostHello`
  reads a refused subscription as no capability and contracts 0 (the "host too old" notice), keeps the last hello across a
  reconnect, and drops it when the last gated slot unmounts (three new FeatureSlot cases, each failing on the old hook). The ratchet
  flags computed `import()` and `import.meta.glob` (fixture cases); the idle-timer check reads the AST; slot keys include
  `when`; an empty selection keeps the slot frame; entry isolation is anchored to `apps/web`; BotInspector takes
  `InspectorTab` from the SDK.
- Left as P3: the chunk budget measures the feature's facade chunk only; MCP app rows show the 320px skeleton on the first row
  until the mcp-app chunk loads; `HostTooOldNotice` follows `DeferredLoadFailedNotice`'s inline sizes; the registration
  test runs four Vite builds inside the web unit suite.

### C-gate round 2 (2026-12-13, review head 6e7a3750f0)

- codex xai/grok-4.7 xhigh: PASS, no P0/P1. Each round-1 finding fixed; the four moved files differ from c7b8b1fd6d only by the
  slot edits and the `../` to `../../` rewrites.
- codex anthropic/claude-opus-5-5 xhigh: PASS, no P0/P1. Compared all 26 renames against c7b8b1fd6d: no import dropped.
- Open P3s for the first gated feature (fix forward): `hostHello.ts` reads every `error` event as an older host, while the
  feed also sends `error` when a current host errors a live subscription (no resubscribe until reconnect); the ratchet still
  skips `.gen.` files other than the index and does not see `new URL(..., import.meta.url)`; GOAT 1's "Server update
  available" banner names both versions and offers the update, which `HostTooOldNotice` could link to (Fleet update).

### Merge with P13-2 (#5547): slot features move to src/slot-features/ (2026-12-13)

PR #5581 conflicted with origin/goat2 81a7d7b4f5 (P13-2), merged in once at eeb447aa51 (the only text conflict:
`apps/web/v1-lift-manifest.json`, both lists kept). P13-2 moved the phone viewer to `apps/web/src/features/phone/` and
declared `"features": "src/features/"` for the web app in `scripts/frontend-layers.json`, so every `src/features/<name>/`
is now an L3 unit that may import only L0-L2 kit code and is reached through its `index.ts`. On the merge:

- `pnpm check:frontend --changed origin/goat2` failed with 23 new L3 -> L4 violations, one per file of the three slot
  features (they import i18n, host hooks, paper and the shared bot-home and media-gen modules, all shell today);
- the codegen refused `apps/web/src/features/phone: no manifest.ts`.

The layer checker fails on a grown allowlist or a loosened config, and the slot features cannot be L3 until i18n and the
host hooks are kit code, so the three slot features moved with `git mv` to `apps/web/src/slot-features/` and the codegen,
the two ratchets (including the template check for computed `import()`), entry isolation, the entry-bundle feature report,
the registration test, the e2e module paths, `v1-lift-manifest.json` (sorted) and PROVENANCE follow the new folder.
`src/features/` stays the lattice's (today only `phone`). Ratchet ids, limits and rules are unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p15_10_feature_slots | P15-10 lane | this slice, PR #5581 | origin/goat2 merged in at dd1bc748f0 (c7b8b1fd6d), eeb447aa51 (81a7d7b4f5, P13-2) and ca6a0114e8 (a99696f0cc, sharded opt-in CI) (2026-12-13) |

## Verification Proofs

On ca6a0114e8 (origin/goat2 a99696f0cc merged in, slot features in src/slot-features/, 2026-12-13):

- `node apps/web/scripts/check-entry-bundle.mjs`: entry JS 8,041,256 B raw / 2,437,217 B gzip; the same command on origin/goat2
  a99696f0cc gives 8,059,638 / 2,442,268 (delta -18,382 raw, -5,051 gzip; budget 8,118,000 / 2,460,000). First frame (threads)
  9,402,443 vs 9,420,902 raw. Feature chunks (gzip / budget): bot-inspector 23,317 / 26,000, mcp-app 7,589 / 8,500, media-studio
  16,686 / 18,500. Passed.
- `pnpm check:ratchets` exit 0 (core-imports-feature 0/0, feature-imports-core-internal 0/0, codegen ok with 3 features);
  `pnpm check:frontend --changed origin/goat2` ok, 0 new, 0 added to the allowlist, 0 config loosenings;
  `node scripts/check-discipline.ts` 0; `node scripts/check-surface-parity.ts` 0; `pnpm check:i18n` 9 languages, 0 missing;
  `pnpm --filter @goat2/features test` 13/13; node --test codegen, ratchet and check-entry-bundle suites 22/22.
- `pnpm -r --workspace-concurrency 4 typecheck` exit 0 (apps/mobile included); `pnpm --filter @goat2/web build` exit 0;
  `cargo fmt --all --check` and `cargo check --workspace --all-targets --locked` exit 0.
- Web unit suite (`vitest run --project unit` in apps/web): 1,106 files, 7,462 passed, 1 skipped (not added by this slice).
- Evidence: `e2e/feature-slots.spec.ts` 4/4 and `McpAppSlot.browser.test.tsx` 2/2 (Chromium, light and dark), uploaded to the PR.

On dd1bc748f0 (origin/goat2 c7b8b1fd6d merged in, 2026-12-13):

- `node apps/web/scripts/check-entry-bundle.mjs`: entry JS 8,040,131 B raw / 2,436,648 B gzip; the same command on origin/goat2
  c7b8b1fd6d gives 8,058,511 / 2,442,165 (delta -18,380 raw, -5,517 gzip; budget 8,118,000 / 2,460,000). First frame (threads)
  9,401,365 vs 9,419,727 raw. Feature chunks (gzip / budget): bot-inspector 23,321 / 26,000, mcp-app 7,595 / 8,500, media-studio
  16,685 / 18,500. Passed. `node --test apps/web/scripts/check-entry-bundle.test.mjs` 12/12.
- `pnpm check:ratchets` exit 0 (core-imports-feature 0/0, feature-imports-core-internal 0/0, ime-enter-guard-missing 0/0, codegen
  --check); `node --test scripts/lib/feature-index-codegen.test.ts scripts/lib/ratchet-features.test.ts` 10/10;
  `pnpm check:frontend --changed origin/goat2` exit 0; `node scripts/check-discipline.ts` 0 findings;
  `node scripts/check-surface-parity.ts` 0 findings; `pnpm check:i18n` 9 languages, 10,261 keys, 0 missing, 0 new hard-coded;
  `pnpm --filter @goat2/features test` 13/13.
- `pnpm -r --workspace-concurrency 4 typecheck` exit 0; `pnpm --filter @goat2/web build` exit 0.
- `cargo fmt --all --check` and `cargo check --workspace --all-targets --locked` exit 0; `cargo test -p goat2-contracts` all
  binaries ok; host-ws `feeds_status` and `host_status_sends_a_lan_connections_change_on_its_own_watch` ok.
- Web unit suite (`vitest run --project unit` in apps/web): 1,105 files, 7,454 passed, 1 skipped (not added by this slice).
- Evidence: `apps/web/e2e/feature-slots.spec.ts` 4/4 and `src/feature-slots/McpAppSlot.browser.test.tsx` 2/2 (Chromium,
  light and dark), captures uploaded to the PR, not committed.

Before the merge, on the working tree after 82ea431179:

- RED -> GREEN (`apps/web/src/feature-slots/`): with the gate bypassed in FeatureSlotHost, 4 of 8 FeatureSlot.test.tsx cases
  failed (pending, missing capability, older host, follow host); with a static index import added to FeatureSlot.tsx, the
  registration test failed (an index module in the entry closure). Restored: 10/10 pass. The registration test measures the
  entry closure without and with a sample feature at 1,463,980 / 1,463,980 B raw (gzip 411,977 / 411,979: the index chunk's
  hashed name) and with a static index import 1,464,915 -> 1,465,212 B.
- `pnpm check:ratchets` exit 0 (core-imports-feature 0/0, feature-imports-core-internal 0/0, scripts/lib tests, codegen
  --check); `pnpm check:frontend --changed origin/goat2` exit 0; `node scripts/check-discipline.ts` 0 findings;
  `node scripts/check-surface-parity.ts` 0 findings; `pnpm check:i18n` 9 languages, 0 missing, 0 new hard-coded.
- `pnpm --filter @goat2/web typecheck` exit 0; `pnpm --filter @goat2/features test` 13/13; vitest unit + unit-compiled on
  src/features, bot-home, media-gen, feature-slots: 366/366.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` 6/6; `cargo test -p goat2-contracts`, host-ws
  feeds_status and `host_status_sends_a_lan_connections_change_on_its_own_watch` (contractsVersion), host admission: pass.
- Evidence: `apps/web/e2e/feature-slots.spec.ts` 4/4 (bot inspector and Media Studio, light and dark, fetched through the slot host
  and each feature's module); `McpAppSlot.browser.test.tsx` 2/2 (MCP app through the slot, light and dark).

NOT RUN locally: the full web browser suite (only the slot browser test above), cargo clippy and cargo test --workspace (the PR's
ci:rust-test, ci:rust-full and ci:web jobs cover them), and the mobile suites (no apps/mobile file changes; ci:mobile was dropped
at the coordinator's request; apps/mobile typechecks against the changed @goat2/client and contracts-rs types).

## Open Gaps

- Slots `composer.chip`, `settings.section`, `palette.command` and `sidebar.section` have no shell host yet.

