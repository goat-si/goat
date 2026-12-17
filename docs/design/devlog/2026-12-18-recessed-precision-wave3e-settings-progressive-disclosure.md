# GOAT 2 Recessed Precision — Wave 3E: Web Settings Progressive Disclosure & Wall-of-Noise Cleanup

## Goal

Eliminate wall-of-noise clutter across GOAT 2 Web Settings without sacrificing security review clarity, keyboard/screen-reader accessibility, or existing host behavior:

1. **Primary owner fix (`Settings > Providers > Hooks`)**: Replace 10+ uncollapsed tall rounded hook cards dumping raw 140-char CLI commands with broken `break-all` wraps (`rt`/`mit`) by collapsing all-trusted `From Plugins` hooks into a single clean grouped summary row (`From Plugins · N Active`, subtle `Trusted` meta `>= 12px`, `Reload`, expand chevron) while keeping non-trusted/pending-approval/errored hooks surfaced, and rendering expanded hooks inside ONE unified grouped list of compact 1-line rows (`eventName · compactSummary` + `Details` with verbatim command + Copy + `Toggle`).
2. **Audit P1 cleanup across 6 settings lists**: Declutter MCP server rows (collapse 9 SDK badges & raw launch commands behind a `Details` disclosure while keeping status + toggle reachable), fix worktree path `break-all` wraps & badge density, collapse raw hashes/file paths in `MemoryEffectivePromptDrawer`, collapse helper binary paths in `ComputerUseSettingsPage`, replace nested boxed cards/pills with calm tonal grouping in `ToolsCard`, and reduce 3-badge/repeated-box clutter in `SecretRowCard`.

## Baseline & Audit Evidence

- **Baseline commit**: `9144f5800a1` (`origin/goat2`, 2026-12-18).
- **Preflight**: Observed now (`bash scripts/disk-preflight.sh` -> ok, kache 2.4.0 daemon active).
- **Observed code findings (pinned to `9144f5800a1`)**:
  - `packages/goat2-client/src/codexHooks.ts:195-206`: `codexHookHandlerSummary` returns full raw `hook.command`; no compact label helper exists for summary rows.
  - `apps/web/src/providers/CodexHooksSection.tsx:153-289`: Renders `From Plugins` uncollapsed as N separate rounded cards (`borderRadius: 10`), uses `text(11, ...)` on trust badges (`:202`) and `appliesNextTurn` (`:222`) violating `INV-07` (`>= 12px`), and uses `wordBreak: "break-all"` (`:216`) causing orphan `rt`/`mit` wraps.
  - `apps/web/src/providers/ProviderDetail.tsx:157,777`: `<CodexHooksSection e={e} />` lacks `key={e.instanceId}` (expanded state leaks across Codex accounts); `DetailsRow` collapsed summary (`:777`) wraps full binary path across lines via `overflowWrap: "anywhere"`.
  - `apps/web/src/codexHooks/CodexHookReviewModal.tsx:118,252-355`: Uses `backdropFilter: "blur(2px)"` (`:118`, violates `INV-06`), `fontSize: 11` (`:292,304`, violates `INV-07`), separate bordered cards per hook (`:252-260`), and `wordBreak: "break-all"` (`:317,354,378`).
  - `apps/web/src/SkillsMcpSettingsScreen.tsx:228,359-431,844-903`: Every MCP server row prints raw command/URL plus 9 outlined `<Badge variant="outline">` chips (`:389-393`); Global Skills dumps full paths inline (`:851,883`).
  - `apps/web/src/WorktreeTableSection.tsx:121-139`: Uses `break-all` (`:133`) on raw worktree paths and up to 6 boxed `<Badge>` pills (`:136`).
  - `apps/web/src/settings/memory/MemoryEffectivePromptDrawer.tsx:253-355`: Surfaces raw `l1Hash` in a top box (`:272-282`) and 4 separate bordered slot cards with inline raw file paths (`:319-352`).
  - `apps/web/src/settings/ComputerUseSettingsPage.tsx:797-867`: Dumps `Bundle ID`, `Helper path`, `Finder path`, `Install mode`, `Driver version`, and `Display server` unconditionally in the Helper card.
  - `apps/web/src/settings/bot/ToolsCard.tsx:244-386`: Nests boxed connector cards inside `<BotCard>`, borders every radio button individually, and puts resting borders on every account pill (`INV-03`).
  - `apps/web/src/settings/secrets/SecretRowCard.tsx:209-306`: Renders 3 `<StatusPill>` badges (`:229-231`), boxed `MASK_CHIP` (`:240-249`), heavy bordered row buttons, and a tall 3-column metadata footer per row.

## Phase P Plan (4-Layer Vertical Wiring)

| Layer | Files | Concrete Change |
|---|---|---|
| **1. Core Logic (`@goat2/client`)** | `packages/goat2-client/src/codexHooks.ts` (+ `codexHooks.test.ts`) | Preserve `codexHookHandlerSummary` for verbatim Details/Copy/security review; add `codexHookCompactSummary(hook)` extracting clean human-readable 1-line labels (e.g. `provider-bridge`, `pabcd-state`, basename/plugin stem) without dumping raw 140-char node CLI paths. |
| **2. Contracts & Invariants** | `INV-01..10`, `UX-STATE-01`, `scripts/ratchets.json`, `pnpm check:i18n` | Keep `ProviderDetail.tsx`, `SkillsMcpSettingsScreen.tsx`, `ComputerUseSettingsPage.tsx` strictly `<= 1000` lines; reuse existing 9-locale `useWebT` / `gt` keys (zero edits outside write scope, zero hardcoded UI text); zero `< 12px` text, zero default `backdrop-filter`, zero `box-shadow` transitions, zero nested pill borders. |
| **3. Web Settings UI** | `CodexHooksSection.tsx`, `ProviderDetail.tsx`, `CodexHookReviewModal.tsx`, `SkillsMcpSettingsScreen.tsx`, `WorktreeTableSection.tsx`, `MemoryEffectivePromptDrawer.tsx`, `ComputerUseSettingsPage.tsx`, `ToolsCard.tsx`, `SecretRowCard.tsx` | Progressive disclosure & calm tonal grouping per item below; zero changes to host commands, security approval hashes, or keyboard/Escape focus contracts. |
| **4. Tests & Visual Proof** | Colocated unit + Chromium browser tests; Light & Dark @2x Before/After PNGs | Update/add colocated tests for collapsed-by-default disclosure, surfaced pending-approval/errored hooks, Details/Copy reveal, and unchanged security/Escape contracts; upload Before/After PNGs to PR. |

### Item-by-Item Design Decisions (`UX-STATE-01`)

1. **`CodexHooksSection.tsx` + `ProviderDetail.tsx` + `CodexHookReviewModal.tsx`**:
   - **What stays hidden & why**: Trusted/managed `From Plugins` hooks (often 10+ plugin hooks) collapse by default so the Providers page stays scannable; raw CLI launch strings and `sourcePath`/`matcher`/`timeout` stay behind `Details`.
   - **Never hidden**: Any hook with `codexHookNeedsReview(hook)` (`untrusted`/`modified`) stays surfaced immediately even inside `From Plugins` (and warnings/errors remain visible).
   - **Where it becomes available**: Single grouped summary row (`From Plugins · N Active`, muted `Trusted` meta `>= 12px`, `Reload`, expand chevron) expands into ONE unified grouped list of 1-line compact rows (`eventName · compactSummary`, `min-w-0 truncate`, zero `break-all`), each with `Details` (verbatim command + Copy + path/matcher/timeout) and `Toggle`.
   - **`CodexHookReviewModal.tsx`**: Remove `backdropFilter: "blur(2px)"` (`INV-06`), use opaque `--surface-popover`, bump `11px -> 12px` (`INV-07`), group rows into one clean list container, show `eventName · compactSummary` + clean non-`break-all` verbatim command preview (`overflowWrap: "anywhere"`, `wordBreak: "normal"`) + expandable Details with Copy so security approval scope stays 100% transparent.
   - **`ProviderDetail.tsx`**: Pass `key={e.instanceId}` to `<CodexHooksSection>` so disclosure state resets on account switch; single-line truncate `DetailsRow` collapsed summary with `title={summary}`.
2. **`SkillsMcpSettingsScreen.tsx`**:
   - Keep server name, transport + secret count, agent display name, `Switch`, `Edit`, `Remove` immediately reachable.
   - Collapse raw launch command/URL and the 9-chip SDK list behind a per-server `Details` disclosure (`aria-expanded`, collapsed by default), rendering SDK names as calm borderless tonal tags (`INV-03`, preserving `data-mcp-sdk-badges` / `data-mcp-sdk-badge`).
   - Single-line truncate Global Skills folder/skill paths with `title` tooltip.
3. **`WorktreeTableSection.tsx`**:
   - Replace `break-all` path paragraph with 1-line truncated `<code>` (`title={row.path}`) + quiet Copy button placed in `children` (after `control` buttons in DOM order, preserving keyboard/test order).
   - Replace 5-6 boxed `<Badge>` pills with a calm `·`-separated `12px` metadata line (`tabular-nums`), keeping only `[data-dsym-warning]` as a high-signal warning badge.
4. **`MemoryEffectivePromptDrawer.tsx`**:
   - Render slots in ONE unified grouped container with internal dividers instead of 4 separate boxes; use opaque `--surface-popover`.
   - Collapse raw `l1Hash` and per-slot file paths under a clean `Show metadata` / `Hide metadata` disclosure (`settings.memory.history.showMeta` / `hideMeta`), while keeping human slot names, char budgets, progress bars, truncation warnings, exclusion reasons, and isolation/local-estimate notices immediately visible.
5. **`ComputerUseSettingsPage.tsx`**:
   - Keep helper status summary, health/source pills, `Check again`, `Copy path`, `Show in Finder`, and diagnostic alert banners immediately visible.
   - Collapse raw `Bundle ID`, `Helper path`, `Finder/App path`, `Install mode`, `Driver version`, and `Display server` behind a `Details` disclosure (`data-cua-helper-details-toggle=""`).
6. **`ToolsCard.tsx`**:
   - Group `installedConnectors` in ONE tonal `--surface-code-well` container with internal `1px` dividers (no nested cards inside `<BotCard>`).
   - Put the 3 access radio buttons into one calm recessed segmented track (`--surface-bevel-outer` track, active `--surface-row-active` thumb, borderless resting buttons); make allowed-account toggles borderless tonal chips (`INV-03`).
7. **`SecretRowCard.tsx`**:
   - Replace 3 `<StatusPill>` badges with calm `12px` `·`-separated metadata text (`Scope · Source · Project`, zero nested pill borders).
   - Make `MASK_CHIP` a calm flat mono mask (retaining `data-secret-mask`, copy/cut prevention), soften `Rotate`/`Revoke` to quiet inline buttons (preserving refs, Escape focus restore, and keyboard/SR access), and compact `Domain · Created · Rotated` into one tight `12px` `tabular-nums` metadata row.

## A-Gate Audit Resolutions (2026-12-18)

Parallel full-access A-Gate reviews completed by Astra (`gpt-6.3-astra`) and Opus (`anthropic/claude-opus-5-5`). All P1 blockers and P2 improvements are folded into the Phase B design before editing code:

1. **P1 Approval command transparency (Astra + Opus)**: Every needs-review hook in `CodexHooksSection.tsx` (which has immediate `Trust` / `Trust all`) and every row in `CodexHookReviewModal.tsx` renders the **full verbatim `hook.command`** (or `server.tool`) without truncation, ellipsis, line clamp, `nowrap`, or `maxHeight`/`overflow:hidden`, using `whiteSpace: "pre-wrap"`, `overflowWrap: "anywhere"`, `wordBreak: "normal"`. `codexHookCompactSummary` is a secondary label on approval surfaces and primary compact summary only on already-trusted/managed rows.
2. **P1 Error hooks never collapsed (Astra)**: Hooks whose `sourcePath` matches any `entry.errors` path (or when `entry.errors.length > 0` and path matching is uncertain) stay surfaced and never collapse; when `totalHooks === 0 && allErrors.length > 0`, do not show the normal empty state.
3. **P1 Strict `codexHookCompactSummary` parser (Astra + Opus)**: Only compacts unambiguously identified script paths (rejecting inline execution flags `-e`/`-c`/`-lc`, shell operators `|`, `&&`, `||`, `;`, `>`, `<`, `$()`, backticks, trailing `# comments`, or ambiguous multi-command strings); handles env prefixes (`KEY=VAL`), quoted paths with spaces, Windows paths, MCP `server.tool`, `prompt`/`agent`, and never returns an empty string (falls back to raw command).
4. **P1 Zero native `title=` tooltips (Opus)**: `native-title-tooltips` ratchet is `max: 0`. Use `HintTooltip` (or `LinkButton`'s `title` prop which wraps `HintTooltip`) or rely on `Copy` / `Details`; never put `title=` on lowercase JSX elements.
5. **P1 Existing 9-locale i18n keys only (Astra + Opus)**: Reuse `codexHooks.group.plugins`, `sidebar.projects.activeCount` (`{count} active`), `codexHooks.status.trusted` (only when all collapsed plugin hooks are non-managed & `trustStatus === "trusted"`), `settings.machines.detailsCopy`, `settings.machines.detailsCopied`, `settings.machines.details`, `codexHooks.modal.hideDetails`, `settings.memory.history.showMeta`/`hideMeta`, and `gt("Copy")`/`gt("Copied")`. Zero edits to `apps/web/src/i18n/**`.
6. **P1 `ToolsCard.tsx` WCAG 1.4.11 control contrast & radiogroup keyboard nav (Astra + Opus)**: Keep high-contrast neutral ink active segment (`--fg-primary` fill / `--fg-on-primary` text, `INV-01`) inside a calm `--surface-bevel-outer` track, roving `tabIndex` + arrow-key navigation on `role="radiogroup"`, and clearly marked selected account chips (check icon + tonal selected fill + `600` weight) vs visible hoverable unselected chips.
7. **P2 Cleanup**:
   - Inline styles only in non-manifest files (zero Tailwind classes outside `v1-lift-manifest.json`).
   - `SkillsMcpSettingsScreen.tsx`: Put MCP `Details` toggle in row controls and collapsible panel in `<SettingsRow>` `children` (valid HTML — never `<div>` inside `<p>`); keep `<CardPreview>` inside Details and update `CardPreviews.browser.test.tsx` + `skillsMcpSettings.test.tsx`.
   - `WorktreeTableSection.tsx`: Remove `size="sm"` from `[data-dsym-warning]` `<Badge>` (`>= 12px`, `INV-07`); keep Missing/Uncommitted/Unpushed visually strong (`font-semibold` / semantic color).
   - `ComputerUseSettingsPage.tsx`: Auto-expand helper Details when `permissions?.state` is `permission_missing` / `driver_unavailable` / `helper_unreachable` or `diagnosticReason` is set; keep Status row and diagnostic banners outside Details.
   - `MemoryEffectivePromptDrawer.tsx`: Keep bot name/id visible on the `bot` slot when raw paths/hash are collapsed under `Show metadata`.
   - `SecretRowCard.tsx`: Keep `data-secret-btn`, danger color on Revoke, explicit `Domain:` label, `data-secret-mask` copy/cut protection, and Escape focus restore.
   - `CodexHooksSection.tsx`: Use native `<button aria-expanded>` / `LinkButton` for disclosures (since Provider `Button` doesn't forward `aria-expanded`); keep plugins expanded after toggling a hook so `appliesNextTurn` stays visible; drop incorrect `ProviderDetail` remount claim (`ProvidersMode.tsx` already keys `ProviderDetail` by `instanceId`).

## C-Gate Round 1 Audit Resolutions (2026-12-18)

Parallel full-access C-Gate reviews on `c836a4216f3` reported 2 P1 blockers and P2 improvements; all are resolved:

1. **P1 Stale bot preview on switch/error (Astra)** — `MemoryEffectivePromptDrawer.tsx`: Guard preview rendering with `(preview.botId ?? null) === (selectedBotId ?? null)`, reset `showMeta`/`showRaw` on scope/open change, and add delayed-load & error-state regression tests in `MemoryEffectivePromptDrawer.test.tsx`.
2. **P1 Review modal focus reset on re-render (Opus)** — `CodexHookReviewModal.tsx`: Stabilize focus-trap ref callback via `useState(() => ...)` so toggling checkboxes/Details/Copy never detaches/reattaches `attachModalFocusTrap` or jumps focus back to Close; replace nested `<div>` inside `<label>` with phrasing `<span>` (Astra P2); add checkbox focus-retention test in `codexHooks.test.tsx`.
3. **P2 Strict runner flag allowlist & unquoted Windows paths (Astra)** — `packages/goat2-client/src/codexHooks.ts`: Only skip explicit known no-arg runner flags (rejecting `python3 -c'print(1)'`, `bash --rcfile ...`, etc. verbatim) and preserve unquoted Windows backslashes (`node C:\Hooks\demo.mjs` -> `demo`); add regression tests in `codexHooks.test.ts`.
4. **P2 Plugin summary localization, error-forced toggle, clipboard error handling, Computer Use re-open, ProviderDetail key, ToolsCard unselected contrast (Astra + Opus)**:
   - `CodexHooksSection.tsx`: Use `codexHooks.source.pluginsCount` (`8 from plugins` / `플러그인 8개`) + optional off count instead of `sidebar.projects.activeCount`; disable toggle and hide chevron while forced open by error; handle clipboard rejections and clean timers via ref cleanup.
   - `ProviderDetail.tsx`: Pass unique `key={\`hooks:${e.instanceId}\`}` to `<CodexHooksSection>`.
   - `ComputerUseSettingsPage.tsx`: Deduplicate `autoOpen` computation and reset `helperDetailsOverride` when `autoOpen` transitions to `true`.
   - `ToolsCard.tsx`: Add crisp `1px solid var(--border-subtle)` rim on unselected account chips for clear Light/Dark affordance.
   - `WorktreeTableSection.tsx` & `CodexHookReviewModal.tsx`: Handle clipboard promise rejections and clean timers via ref cleanup.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c5a83286` | Wave 3E lane | Web Settings Progressive Disclosure & Wall-of-Noise Cleanup | `c836a4216f3` -> `c449c50dfd9` (C-Gate Round 2 PASS: Astra 0 P0 / 0 P1, Opus 0 P0 / 0 P1) -> polish commit (2026-12-18) |

## Verification Proofs

Observed now on branch `goat/c5a83286` (`c449c50dfd9` + WorktreeTableSection divider/copy-error polish, 2026-12-18):

- **C-Gate Round 2 (Full-Access Parallel Sign-Off on `c449c50dfd9`)**:
  - Astra (`gpt-6.3-astra`, high, `thr_ff2d1bd1192b655a079fc97de0907da9`): **C-GATE PASS** (0 P0, 0 P1, 4 P2 fix-forward).
  - Opus (`anthropic/claude-opus-5-5`, high, `thr_610d72f7f2867c840d65295ab093c82d`): **C-GATE PASS** (0 P0, 0 P1, 3 P2 fix-forward; visual P2 `<span hidden>` inside `GroupedCard` + Astra P2 copy-error reset fixed directly in final polish commit).
- `bash scripts/disk-preflight.sh` -> exit 0 (kache 2.4.0 daemon ok)
- `pnpm --filter @goat2/client typecheck` -> exit 0
- `pnpm --filter @goat2/web typecheck` -> exit 0
- `pnpm --filter @goat2/web build` -> exit 0
- `pnpm --filter @goat2/client exec vitest run src/codexHooks.test.ts` -> 1 file, 8/8 tests passed
- `pnpm --filter @goat2/web exec vitest run --project unit --project unit-compiled src/codexHooks/codexHooks.test.tsx src/settings/memory/MemoryEffectivePromptDrawer.test.tsx src/settings/ComputerUseSettingsPage.test.tsx src/settings/bot/ToolsCard.test.tsx src/settings/secrets/SecretPanelsEscape.test.tsx src/settings/SecretsSettingsPage.test.tsx src/skillsMcpSettings.test.tsx src/providers/ProviderDetail.lifecycle.test.tsx` -> 9 files, 89/89 tests passed (zero duplicate-key warnings)
- `pnpm --filter @goat2/web exec vitest run --project browser src/WorktreeTableSection.browser.test.tsx src/CardPreviews.browser.test.tsx src/settings/secrets/SecretPanelsEscape.browser.test.tsx` -> 3 files, 24/24 Chromium browser tests passed
- `node apps/web/scripts/check-web-flat.mjs` -> exit 0 (0 problems, Tailwind covers every class)
- `pnpm check:i18n` -> exit 0 (9 languages, 11,614 keys, 0 missing, 0 new hard-coded UI text)
- `pnpm check:ratchets` -> exit 0 (`file-lines-over-1000: 0/0`, `non-null-assertions: 0/0`, `native-title-tooltips: 0/0`, `loop-string-concat: 0/0`, `react-effect-hooks-justified: 394/395`, `frontend-layer-violations: 0/0`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`
- Playwright `@2x` Light & Dark visual capture verified: `Settings > Providers > Hooks` (Before vs After collapsed `8 from plugins · Trusted` + expanded compact grouped list) and `Settings > Skills & MCP` (Before vs After).
- `NOT RUN:` Full Rust workspace tests (zero `crates/**` touched), mobile Simulator E2E (zero `apps/mobile/**` touched), full Playwright `e2e/` matrix (handled by `ci:web` after PR opens).

## Open Gaps

- Fix-forward P2 items logged by C-Gate Round 2 (non-blocking, tracked for follow-up):
  1. Case-sensitive non-PowerShell runner flags and versioned interpreter basenames (e.g. `python3.12`) in `codexHookCompactSummary`.
  2. Dedicated command-copy error translation key & counted disabled-hooks ICU key (deferred until an i18n-scoped PR).
  3. Tracking failure-reason transitions (not only `false -> true`) in `ComputerUseSettingsPage` helper details disclosure.
