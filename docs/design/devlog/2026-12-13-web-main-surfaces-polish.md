# Web & Desktop Main Surfaces Full Raw-Text Audit & Smooth View Polish (Polish-L7)

## Goal

Bring all owned Web & Desktop main surfaces (`bot-home`, `sidebar`, `NewThread*`, `ThreadHeaderBreadcrumb`, `inbox`, `fleet`, `pulls`, `changes`, `files`, `shell`, `usage`, `motion`) into full `$dev-design` compliance:

1. **Zero raw text**: eliminate remaining hardcoded English strings, raw error codes/slugs, and unlocalized host error surfaces across all 9 web locales (`en, de, es, fr, ja, ko, pt-BR, ru, zh`).
2. **UX-STATE-01 compliance**: replace bare text loading/empty/error placeholders with matched-geometry skeletons (`data-goat-skeleton-delay`, `aria-busy="true"`, calm neutral fills without perpetual GPU-burning pulse), actionable empty states with clear next actions, and recoverable error states with retry/navigation actions.
3. **Smooth perceived-latency view transitions**: apply subtle GPU-composited (`opacity` / `transform`, `140-150ms`, `prefers-reduced-motion: reduce` + `html[data-reduced-motion="true"]` safe) micro-transitions via `apps/web/src/motion/microMotion.css` across top-level mode switches and tab/detail switches without regressing entry bundle or first-frame budgets.
4. **Anti-slop & typography floor (`FE-TYPO-FLOOR-01`, `FE-COLOR-RESTRAINT-01`)**: enforce `>= 12px` typography floor across owned surfaces, zero one-sided accent bars, crisp Light/Dark parity.

- **Work Class**: `C3` (crosses multiple Web main-surface modules and shared 9-locale i18n catalogs; zero Rust/contract/storage/settings/popup/mobile changes).
- **Strict Owned Scope**: disjoint from parallel Polish Lanes 3 (`media-gen`, `slot-features/media-studio`), 4 (all `*Dialog*`, `*Modal*`, `*Popover*`, `*Sheet*`, `popup/`, `RailMorePopover`, `SidebarOrganizePopover`, `ProactiveDraftModal`, `SplitThreadDialog`, `ModelPricesDialog`, `AddMachineDialog`, `FleetDecommissionDialog`), 5 (`settings/`, `components/settings/`, `*Settings*.tsx`), and active `rowVisibility*` / `NO_REPLY` PRs.

## Baseline & Audit Evidence

- **Baseline commit**: `12d3a8cefa` (2026-12-13, `origin/goat2`)
- **Baseline checks (observed now)**:
  - `scripts/disk-preflight.sh`: `ok, 312 GB free`
  - `pnpm check:i18n`: `9 languages (en, de, es, fr, ja, ko, pt-BR, ru, zh), 10842 keys, 0 missing keys, 0 problems`
  - `pnpm check:ratchets`: `PASS` (all ratchets green)

### Audited Findings (`path:line` pinned to `12d3a8cefa`, observed from reading source)

#### A. Raw Text & Untranslated Strings (All 9 Locales)
1. `apps/web/src/bot-home/WorkerPanel.tsx:146-152,234,283-285,362`:
   - Hardcoded English batch headings (`Working for ${elapsed}`, `You stopped after ${elapsed}`, `Worked for ${elapsed}`, `${count} step/steps`).
   - Hardcoded English status labels (`Working`, `Failed`, `Needs you`, `Done`).
   - Raw fallback `"unknown"` and raw `result.error?.code` on stop failure; raw `view.subscriptionError` without `localizeHostError`.
2. `apps/web/src/files/fileReadError.ts:55,65,69,73,77,87,96,100,104,113,117,121,132`:
   - 12 hardcoded English file-read error messages returned directly to the Files viewer; `meta.message` fallback bypasses `localizeHostError`.
3. `apps/web/src/ThreadHeaderBreadcrumb.tsx:21,29`:
   - Hardcoded `"Parent thread"` fallback and `ariaLabel="Thread breadcrumb"`.
4. `apps/web/src/fleet/FleetScreen.tsx:310,547,550,586` & `apps/web/src/fleet/FleetRaftRecoveryBanner.tsx:180`:
   - Hardcoded `"request failed"` fallback in `errorMessageOf` (while `FleetAnalysis.tsx:133` already uses `fleet.analysis.requestFailed`).
   - Raw `props.unavailable` and `controlPlane.error` rendered without `localizeHostError`.
5. `apps/web/src/fleet/RemoteMcpConnectBand.tsx:447` & `apps/web/src/fleet/TailscaleProxyRoutingSection.tsx:380,386`:
   - Raw client HTTP error strings (`runtime status failed (500)`, `remote mcp status failed (500)`, `malformed ...`) surface directly in `role="alert"` banners; add presentation-layer formatting/localization via `localizeHostError` + localized HTTP/malformed fallbacks (keeping low-level client error contracts intact for unit tests).
6. `apps/web/src/inbox/InboxRequestCards.tsx:230` & `apps/web/src/inbox/InboxDecisionDetail.tsx:249`:
   - `liveApproval.reason` and `item.routing.escalation.reason` can carry raw `snake_case` wire slugs; add a safe humanizer (`humanizeInboxReason`) that formats raw snake_case/wire slugs into readable copy while leaving natural prose untouched.
7. `apps/web/src/usage/RemainingView.tsx:198`, `apps/web/src/usage/V1UsageScreen.tsx:470`, `apps/web/src/bot-home/BotOverviewComputers.tsx:141,159`, `apps/web/src/bot-home/BotStallDock.tsx:106,109`, `apps/web/src/bot-home/BotModelDock.tsx:164,200,211`:
   - Pass host refusal/error strings through `localizeHostError(...)` at presentation.

#### B. UX-STATE-01 Gaps (Loading / Empty / Error)
1. `apps/web/src/inbox/InboxDecisionDetail.tsx:459-469`: bare text loading state (`t("inbox.loadingSr")`) -> matched-geometry detail card skeleton with `data-goat-skeleton-delay` + `aria-busy="true"` + sr-only text.
2. `apps/web/src/inbox/InboxSidebar.tsx:34-61,334-338`: `SidebarLoadingSkeleton` uses perpetual `animate-pulse` and lacks `aria-busy="true"` / `data-goat-skeleton-delay`; empty sidebar shows only title without description.
3. `apps/web/src/inbox/InboxRequestCards.tsx:327-337,493-503`: `HandoffCardBody` and secret `QuestionCardBody` show bare loading text instead of delayed matched-geometry skeleton bars while keeping the `Open thread` escape hatch.
4. `apps/web/src/fleet/FleetScreen.tsx:583-587`: when `view === null && props.unavailable === null`, body renders empty void -> matched-geometry Fleet skeleton (summary strip + topology graph + table rows) with `data-goat-skeleton-delay`; when `unavailable !== null`, structured recoverable error state with Retry action when `onRetryControlPlane` is provided.
5. `apps/web/src/fleet/FleetDevicesTab.tsx:55`: bare `<Suspense fallback={<div>...</div>}>` -> matched-geometry delayed skeleton.
6. `apps/web/src/fleet/RemoteMcpConnectBand.tsx:438-441`: skeleton lacks `role="status"`, `aria-busy="true"`, sr-only label, and `data-goat-skeleton-delay`.
7. `apps/web/src/usage/RemainingView.tsx:195-209`: bare text loading state (`usage.remaining.loading`) -> matched-geometry delayed quota skeleton; `providersRefused` bare text -> structured recoverable error card with Retry + `Open Providers` actions.
8. `apps/web/src/usage/V1UsageScreen.tsx:566-570`: bare text loading state (`usage.tokens.reading`) -> matched-geometry delayed Tokens & Cost skeleton; `unavailable` state gains a Retry button.
9. `apps/web/src/usage/AccountQuotaDistribution.tsx:38-66`: `FleetSkeleton` uses perpetual `animate-pulse` and lacks `role="status"` + `data-goat-skeleton-delay`.
10. `apps/web/src/bot-home/BotSidebar.tsx:330-336`: loading roster shows bare text -> matched-geometry delayed 3-row bot skeleton (`data-bot-roster-state="loading"`, `aria-busy="true"`); filtered search with 0 matches currently renders a blank list -> add clear `No matching bots` empty state with `Clear search` button.
11. `apps/web/src/bot-home/WorkerPanel.tsx:346,366`: bare loading text for missing card/activity -> matched-geometry delayed skeleton rows while preserving `data-worker-state` attributes and sr-only text.
12. `apps/web/src/bot-home/BotOverviewComputers.tsx:99`: add `data-goat-skeleton-delay` to `ComputersSkeleton`.
13. `apps/web/src/files/V1FilesSurface.tsx:547-552`: bare `<p>` empty well -> subtle monochrome `FileIcon`, clear hint, and when `!treeOpen`, an explicit `Show file tree` button so a collapsed tree is never a dead end.
14. `apps/web/src/changes/V1ChangesSurface.tsx:580`: `<Suspense fallback={null}>` flashes blank while `DiffPanel` loads -> matched-geometry delayed diff skeleton (`data-changes-loading-skeleton`, `aria-busy="true"`, `data-goat-skeleton-delay`).
15. `apps/web/src/sidebar/SidebarSearchResults.tsx:106-110`: bare text `Searching...` -> compact delayed 3-row skeleton while `isPending`.
16. `apps/web/src/pulls/PullsSidebar.tsx:340-348`: when no projects or projects unavailable and `onOpenSourceControl` is available, surface a calm next-action button.

#### C. Smooth Perceived-Latency View Transitions (`apps/web/src/motion/microMotion.css`)
- Reuse and extend `apps/web/src/motion/microMotion.css` (compositor-only `opacity`/`transform`, `140-160ms`, zero standing `will-change`, disabled under both `@media (prefers-reduced-motion: reduce)` and `html[data-reduced-motion="true"]`):
  - Keep `[data-goat-view-enter]` (`140ms` pure opacity fade, zero shift for reading surfaces).
  - Add `[data-goat-view-reveal]` (`160ms` `opacity: 0 -> 1` + subtle `translateY(2px) -> none` for mode/tab switches).
  - Add shared calm skeleton block helper class `.goat2-skeleton-bar` in `microMotion.css` so skeletons share exact theme-aware neutral tokens across Light and Dark without repeating ad-hoc inline pulse rules.
- Wire `microMotion.css` + `data-goat-view-enter` / `data-goat-view-reveal` onto:
  - `InboxMode.tsx` (`data-inbox-main`) & `InboxDecisionDetail.tsx` (keyed detail pane)
  - `FleetMode.tsx` (`data-fleet-main`, `data-fleet-machine-details`) & `FleetScreen.tsx` (keyed tabpanels)
  - `PullsMode.tsx` (`data-pulls-main`)
  - `UsageMode.tsx` (`data-usage-main`) & `V1UsageScreen.tsx` (keyed tab view `remaining` / `tokens`)
  - `NewThreadCanvas.tsx` (`data-new-thread-canvas`)
  - `V1FilesSurface.tsx` (keyed `data-files-file`)
  - `V1ChangesSurface.tsx` (root changes container)
  - `WorkerPanel.tsx` (`data-worker-frame`)

#### D. Anti-Slop, FE-TYPO-FLOOR-01 (`>= 12px`), & Light/Dark Parity
- Confirmed 0 one-sided accent bars (`border-l-2`/`border-s-2`) and 0 user-facing T3 copy leftovers in owned scope.
- Raise sub-12px font sizes (`10px`/`11px`) to `12px` (`text-xs` / `font-size: 12px`) across owned CSS/TSX (`inbox.css`, `pulls.css`, `FleetSummaryStrip.tsx`, `FleetMachinesTable.tsx`, `FleetAnalysis.tsx`, `ThreadSidebarGroupedViews.tsx`, `V1ChangesSurface.tsx`, `ArchiveFilePreview.tsx`, `FilesRootSwitcher.tsx`, `fileMarkdownWysiwyg.css`, `UsageSidebar.tsx`, `AccountQuotaDistribution.tsx`, `RemainingView.tsx`, `TokensCostView.tsx`, `UsageDailyChart.tsx`, `UsageTokenHeatmap.tsx`, `botChatPolish.css`, `botHome.css`).

## Decisions

1. **Zero new `useEffect` hooks**: `react-effect-hooks` and `react-effect-hooks-justified` ratchets are frozen; all transitions and delayed skeletons use pure CSS (`microMotion.css`) and pure render logic.
2. **Keep English copy backward-compatible where unit tests assert exact English phrases**: localize `fileReadError.ts` (all 13 hardcoded return strings) and `WorkerPanel.tsx` through `webT(...)` with matching English strings in `en/*.json` and natural translations in `de, es, fr, ja, ko, pt-BR, ru, zh`.
3. **Never touch `NewBot.tsx` (dialog), `*Dialog*`, `*Modal*`, `*Popover*`, `*Sheet*`, `settings/`, `media-gen/`, `rowVisibility*`, `NO_REPLY`, `apps/mobile/`, `crates/`, or shared `hostErrors.ts`**: strict lane disjointness.
4. **Dedicated Fleet presentation error helper (`apps/web/src/fleet/fleetErrorFormat.ts`)** (A-Gate Opus P1-1): `localizeHostError` only maps a fixed client message table; add `formatFleetErrorMessage` in `fleet/` to map HTTP status/malformed/offline Fleet Runtime, Remote MCP, control-plane, and feed-unavailable strings to localized `fleet.error.*` keys without modifying `hostErrors.ts` or breaking HTTP client unit tests.
5. **Opacity-only `[data-goat-view-enter]` and zero stateful `key` remounts** (A-Gate Opus P1-2 + Neon P1-1/P1-2): use opacity-only `[data-goat-view-enter]` (140–150ms, compositor-only, no `translateY`) so `position: fixed` descendants (`FleetDecommissionDialog`, `.bh-return`), sticky `DiffPanel` headers, and anchor popovers are never trapped or shifted; never add `key` onto `V1FilesSurface`'s `data-files-file` or above `V1UsageScreen`.
6. **Strict Offline vs. Loading separation & pinned-bot search correctness** (A-Gate Neon P1-3): gate `FleetScreen` loading skeleton strictly on `props.live === true` (calm offline view when `!props.live`); gate `BotSidebar` filtered-empty state strictly on `rows.length > 0 && isSearching && visibleRows.length === 0`; gate `WorkerPanel` loading skeletons strictly on `load !== "offline"` and preserve exact sr-only text inside `[data-worker-state][role="status"]` and `SidebarSearchResults` `[role="status"]`.
7. **Keep files under 1000 lines (`file-lines-over-1000` = 0)** (A-Gate Neon P1-4 + Opus P2): extract Fleet loading/offline/error states into `apps/web/src/fleet/FleetScreenStates.tsx` and Inbox skeleton/reason helpers into `apps/web/src/inbox/InboxStates.tsx`.
8. **Adjust chart geometry alongside 12px floor** (A-Gate Neon P1-5 + Opus P2): widen `UsageTokenHeatmap` (`LABEL_WIDTH = 36`, `paddingTop = 18`, `h-4`, `(cell - 12) / 2`) and `UsageDailyChart` (`w-14`, `pl-16.5`) alongside `12px` axis labels; raise `FleetGraphCard` (`10px`/`11px` -> `12px`) and Inbox `text-2xs` -> `text-xs`.

## Dual A-Gate Review Log

- **Opus 5.5 (`codex / anthropic/claude-opus-5-5`)**: `GO, with conditions` — 0 P0, 2 P1 (fixed in Decisions #4 & #5), P2/P3 incorporated (exact sr-only text for `WorkerPanel`/`SidebarSearchResults`, `FleetGraphCard` 10/11px, `file-lines-over-1000`, `role="alert"` on Usage error cards, `motionCss.test.ts` static skeleton rule, GOAT 1 stale usage & breadcrumb parity).
- **Gemini 4 Neon (`antigravity / gemini-4-neon`)**: `NO-GO as written -> GO after 5 P1 adjustments` — 0 P0, 5 P1 (all 5 resolved in Decisions #5, #6, #7, #8 above), P2/P3 incorporated (core catalog conciseness for entry bundle headroom, shared Settings consumers `FleetWorkspaceContent`/`TailscaleProxyRoutingSection` prop compatibility).

## Implementation Summary (Phase B)

All Dual A-Gate P1/P2/P3 conditions were implemented strictly inside Polish-L7's disjoint owned scope (0 Rust files, 0 mobile files, 0 Lane 3/4/5 files, 0 `hostErrors.ts` edits, 0 new `useEffect` hooks):

- **Shared Motion & Skeleton Primitive**:
  - `apps/web/src/motion/microMotion.css`: added static neutral `.goat2-skeleton-bar` (zero `will-change`, `infinite`, or `transition:`); wired opacity-only `data-goat-view-enter` (`140ms`, reduced-motion safe, never trapping `position: fixed` or shifting sticky headers) onto `NewThreadCanvas`, `WorkerPanel`, `InboxMode`, `InboxDecisionDetail`, `FleetMode`, `FleetScreen` tabpanels, `PullsMode`, `UsageMode`, `V1UsageScreen`, `V1FilesSurface` (unkeyed), and `V1ChangesSurface`.
- **Zero Raw Text Across All 9 Locales (`en, de, es, fr, ja, ko, pt-BR, ru, zh`)**:
  - Added 29 concise core i18n keys across `botHome.json`, `botSidebar.json`, `thread.json`, `files.json`, and `fleet.json` (all 9 locales; 0 lazy keys leaked into entry).
  - Localized `apps/web/src/bot-home/WorkerPanel.tsx` (batch headings, pluralized step counts, status labels, stop/subscription errors), `apps/web/src/files/fileReadError.ts` (all 13 return paths), `apps/web/src/ThreadHeaderBreadcrumb.tsx`, `apps/web/src/bot-home/{BotOverviewComputers,BotStallDock,BotModelDock}.tsx`, `apps/web/src/usage/{RemainingView,V1UsageScreen}.tsx`.
  - Added `apps/web/src/fleet/fleetErrorFormat.ts` (`formatFleetErrorMessage`) to localize HTTP status, malformed response, disconnected host, and `snake_case` fleet errors across `FleetScreen`, `FleetRaftRecoveryBanner`, `RemoteMcpConnectBand`, and `TailscaleProxyRoutingSection`.
  - Added `apps/web/src/inbox/InboxStates.tsx` (`humanizeInboxReason` for wholly `snake_case` wire slugs, preserving natural prose).
- **UX-STATE-01 Compliance (Loading / Empty / Error)**:
  - Extracted sibling state modules (`apps/web/src/fleet/FleetScreenStates.tsx`, `apps/web/src/inbox/InboxStates.tsx`) keeping every file below the 1000-line ratchet.
  - Replaced bare loading placeholders with delayed matched-geometry skeletons (`data-goat-skeleton-delay`, `aria-busy="true"`, calm static bars) in `WorkerPanel` (gated on `load !== "offline"` with preserved `.bh-sr-only` text), `BotSidebar` (gated on `open`/`connecting`), `BotOverviewComputers`, `BotFacePicker`, `InboxSidebar`, `InboxDecisionDetail`, `InboxRequestCards`, `FleetScreen` (strictly gated on `props.live === true`, calm offline card when `!props.live`), `FleetDevicesTab`, `RemoteMcpConnectBand`, `RemainingView`, `V1UsageScreen` (preserving GOAT 1 stale-data parity), `AccountQuotaDistribution`, `V1ChangesSurface` diff `<Suspense>`, and `SidebarSearchResults`.
  - Added actionable empty/error states: `BotSidebar` filtered-empty state (`rows.length > 0 && isSearching && visibleRows.length === 0`) with `Clear search`, `V1FilesSurface` empty well with `Show file tree` action when collapsed, and `role="alert"` recoverable error cards with Retry in `FleetScreen`, `RemainingView`, and `V1UsageScreen`.
- **FE-TYPO-FLOOR-01 (`>= 12px`) & Chart/Filter Geometry**:
  - Raised sub-12px font sizes (`10px`/`11px`/`text-2xs`) to `12px`/`text-xs` across owned CSS/TSX, widened `UsageTokenHeatmap` (`LABEL_WIDTH = 36`, `paddingTop = 18`, `h-4`, `(cell - 12) / 2`) and `UsageDailyChart` (`w-14`, `pl-16.5`), and tightened `.goat2-inbox-filters` padding/gap so `All | Decisions | Approvals | Questions` stay on a single row in Light & Dark desktop sidebars.
- **New Unit & Chromium Browser Tests**:
  - `apps/web/src/fleet/fleetErrorFormat.test.tsx` (4 tests)
  - `apps/web/src/inbox/InboxStates.test.tsx` (3 tests)
  - `apps/web/src/bot-home/MainSurfacesPolish.browser.test.tsx` (2 Chromium tests covering `BotSidebar` skeleton/pinned-bot search/`Clear search`, localized `ThreadHeaderBreadcrumb`, `RemainingView` UX states, and reduced-motion in Light & Dark)

## Dual C-Gate Review Log

- **Opus 5.5 (`codex / anthropic/claude-opus-5-5`) on `813a3726c0`**: `GO with conditions` — **0 P0, 0 P1**, 1 P2 (`FleetScreen.tsx:587` `FleetUnavailableCard` wired `onRetryControlPlane` which refreshes control-plane state rather than `useFleetFeed` -> dropped misleading `onRetry` from `FleetUnavailableCard`), plus 2 P3 accessibility improvements applied (`FleetScreen.tsx:541` drops duplicate `role="status"` when `view === null`; `InboxStates.tsx:83` wraps only message+skeleton in `role="status" aria-busy="true"` so the `Open thread` button sits outside the live region).
- **Gemini 4 Neon (`antigravity / gemini-4-neon`)**: initial run hit quota window; re-launching on the post-Opus-fix commit.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/fd20d137` | Polish-L7 | Web & Desktop Main Surfaces polish | baseline `12d3a8cefa`, impl `813a3726c0`, C-Gate fix commit pending (2026-12-13) |

## Verification Proofs

Observed fresh on current working tree (2026-12-13):
- Focused unit suite (14 targeted files including `fleetErrorFormat.test.tsx`, `InboxStates.test.tsx`, `motionCss.test.ts`, `WorkerPanel.test.tsx`, `BotSidebar.test.tsx`, `FleetScreen.test.tsx`, `ThreadSidebarHeader.test.tsx`, `ThreadHeaderBreadcrumb.test.tsx`, `AccountQuotaDistribution.test.tsx`): **14/14 files, 120/120 tests passed**.
- Broad touched-folders unit + `unit-compiled` sweep (`src/bot-home/`, `src/fleet/`, `src/inbox/`, `src/usage/`, `src/files/`, `src/changes/`, `src/pulls/`, `src/sidebar/`, `src/motion/`, `src/ThreadHeaderBreadcrumb.test.tsx`): **146/147 files, 1046/1047 tests passed** (the single failure is `src/bot-home/BotChat.test.tsx:450` asserting `/model` in `[data-composer-trigger-menu]` inside untouched `src/app/BotChat.tsx` / `src/composer/`, unrelated to this diff).
- Chromium browser test (`pnpm --filter @goat2/web exec vitest run --project browser src/bot-home/MainSurfacesPolish.browser.test.tsx`): **1/1 file, 2/2 tests passed**.
- `pnpm -r typecheck`: **exit 0** (all packages + web + desktop + mobile).
- `pnpm lint:oxlint`: **exit 0** (`Found 0 warnings and 0 errors. Finished in 2.9s on 12311 files with 7 rules`).
- `pnpm check:i18n`: **exit 0** (`9 languages (en, de, es, fr, ja, ko, pt-BR, ru, zh), 10871 keys, 0 missing keys, 0 problems`; `0` hardcoded UI text).
- `pnpm check:ratchets`: **exit 0** (all ratchets green; `file-lines-over-1000` 0/0, `react-effect-hooks` 139/139, `react-effect-hooks-justified` 395/395).
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: **exit 0** (`entry JS: 4,832,632 B raw, 1,421,935 B gzip`, `0` lazy English keys in entry, `first-frame JS, threads with a terminal drawer: 2,933,197 B gzip < 2,960,000 B`, `entry bundle check passed`).
- Light & Dark Chromium screenshots captured and visually inspected across 5 main surfaces (10 PNGs: Bot Home, New Thread, Inbox, Fleet, Usage — Light & Dark); caught and fixed Inbox segmented filter wrapping at `12px` and recaptured clean screenshots.
- `NOT RUN:` `node scripts/check-discipline.ts origin/goat2 HEAD` (runs immediately after commit), Dual C-Gate reviews, PR evidence upload & Fast CI watch.

## Open Gaps

- Commit locally, run `node scripts/check-discipline.ts origin/goat2 HEAD`, complete Dual C-Gate reviews (`codex / anthropic/claude-opus-5-5` + `antigravity / gemini-4-neon`), open Ready PR against `goat2` (0 `ci:*` labels, DO NOT MERGE), upload Light & Dark evidence screenshots, and watch Fast CI until 100% green on exact HEAD.
