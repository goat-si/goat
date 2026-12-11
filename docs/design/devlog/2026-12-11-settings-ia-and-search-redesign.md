# Settings Redesign: Calm Consumer IA, First-Class Control Surfaces & Bilingual Search

## Goal
Redesign GOAT 2 Settings (`apps/web/src/settings/`, `settingsSearch.ts`, i18n across all 9 locales) into a calm, approachable, search-first desktop Settings experience following `DESIGN.md` (`FE-COLOR-RESTRAINT-01`, `FE-TYPO-FLOOR-01`, `KEYCAP-DEPTH-01`, `MOTION-HOVER-01`, `UX-STATE-01`), removing heavy legacy developer-panel chrome and elevating **Computer use**, **Browser**, **Phone & Devices**, and **Vault & Secrets** as first-class, immediately discoverable destinations.

## Baseline & Audit Evidence
- Baseline: `origin/goat2 @ 4501a5b370c` (2026-12-11).
- Key pain points audited in current codebase:
  1. **Scattered control surfaces**: Built-in browser preferences live halfway down `General`, agent browser access & blocked hosts (`AgentBrowserCard`) live at card #5 inside `Computer use`, Phone Use is labeled generically as `Devices` at the bottom of `System`, and Vault/Secrets is buried inside a 4-tab `Security & System` bucket.
  2. **Search blind spots**: `EXTRA_SETTINGS_SEARCH_ENTRIES` does not participate in `englishSearchFields`, Korean/English synonym queries (`비밀번호`, `볼트`, `폰유즈`, `크롬 확장`, `다크모드`, `단축키`, `알림`, `모델`, `키`) fail or miss target rows, `⌘K` inside Settings does not focus Settings search, and `.settings-search-target-pulse` only animates inside `[data-settings-page-scroll]` (skipping `SettingsPageShell` pages).
  3. **Heavy legacy visual density**: `ComputerUseSettingsPage` uses `maxWidth: 1180` instead of the canonical `720px` single-column stack; `SecretsSettingsPage` leads with a 4-tile KPI dashboard; several badges/pills sit at `11px` below the `12px` typography floor; v1 grouped cards carry legacy drop shadows (`shadow-xs/5`).

## 4-Layer Wiring Plan
1. **Core Search & Routing (`settingsSearch.ts`, `settingsSearchExtra.ts`, `SettingsMode.tsx`)**:
   - Promote `/settings/browser` (new canonical page) and `/settings/secrets` (Vault & Secrets) to first-class canonical Settings routes; preserve 100% of legacy paths & redirects and `?scopeMachine=` scoping.
   - Register all search entries (main + extra) through a unified cross-language entry spec so English and active-locale fields always match, add bilingual EN/KO synonym expansion and space-insensitive matching, and index every major control card (`Browser`, `Chrome extension`, `Blocked hosts`, `Computer use`, `Input guards`, `Allowed apps`, `Phone use`, `Vault`, `Passkeys`).
2. **Scope & Contracts (`settingsScope.tsx`, `SettingsPageLead.tsx`)**:
   - Scope `/settings/secrets` as single-environment (preserving remote vault parity via shared `RemoteSecrets`) and `/settings/browser` with machine scope for `AgentBrowserCard`.
   - Zero unbacked switches or `Planned` shells (`docs/structure/60_planned.md` & `noPlannedShells.test.ts`).
3. **Calm UI Surfaces (`SettingsNav.tsx`, `SettingsRouteContent.tsx`, `BrowserSettingsPage.tsx`, `ComputerUseSettingsPage.tsx`, `SecretsSettingsPage.tsx`, `DevicesSettingsPage.tsx`, `SecuritySystemSettingsPage.tsx`, `projects/styles.tsx`, `settingsChrome.css`, `index.css`, `lift-entry.css`)**:
   - **5-group · 15-page IA** (`App`, `Agents`, `Controls`, `Workspace`, `System`) fitting cleanly without vertical scroll on 13-inch displays.
   - Search-first `<SettingsNav>`: `/` and `⌘K`/`Ctrl+K` focus search, categorized result rows with description snippets, keyboard `↑`/`↓`/`Enter`/`Esc` with `scrollIntoView`, helpful empty state with quick-topic chips, and pure CSS `0ms`/`90ms` hover.
   - New `BrowserSettingsPage` (`/settings/browser`) unifying Agent Browser master toggle + Blocked Sites + honest Chrome Extension Native Messaging connection card + Built-in Browser Preferences.
   - Tightened `720px` `ComputerUseSettingsPage` with clear top ON/OFF + readiness summary, logical safety/permissions ordering, and direct jump to `Browser`.
   - Calmer `SecretsSettingsPage` replacing the 4-card KPI grid with a quiet inline summary bar while keeping 100% honest write-only / storage-only status and OS Passkeys section.
   - Calmer `DevicesSettingsPage` (`Phone & Devices`) with approachable header and semantic token chrome.
   - Keep `GeneralSettingsPage.tsx` modular and structurally untouched for clean sibling rebases.
4. **i18n & Verification**:
   - Synchronize all 9 locales (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).
   - Run targeted Settings unit tests, `noPlannedShells.test.ts`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD`, Playwright before/after Light + Dark captures, and independent review.

## Decisions
- **Keep `/settings/devices` path with label `Phone & Devices` (`폰 · 디바이스`)**: Preserves every existing deep link and host scope rule while immediately signaling Phone Use in the sidebar.
- **Keep `GeneralBrowserSection` mounted on `General` as well as `Browser`**: Prevents breaking `GeneralSettingsPage.test.tsx` and keeps sibling `GeneralSettingsPage` merges conflict-free while giving `Browser` a complete unified surface.
- **Honest Chrome Extension card**: Reflects the merged host-side Native Messaging bridge (`goat2-host chrome-bridge status` from `#5271`), clearly states that agents currently browse in the isolated built-in browser until a companion extension connects, and keeps blocked-site claims strictly scoped to the desktop and headless engines.

## Review Rounds
- **Round 1 (`codex / gpt-6.1-terra`, high)**: `P0: 0, P1: 2, P2: 2, P3: 1`.
  - Resolved P1 #1 & P2 #2 by merging latest `origin/goat2` (`cee40305205`, including `#5271` E2 Chrome bridge, `#5272` Usage ledger, and `#5273` `upload_guard.rs`) cleanly with 0 conflicts.
  - Resolved P1 #2 by tightening Chrome extension card copy across all 9 locales so every statement matches shipped host capabilities (`E2` CLI bridge present; blocked-site enforcement stated accurately for desktop & headless engines).
  - Resolved P2 #1 by passing `currentSearch` into `SettingsNav` and preserving `?scopeMachine=` in `setV1Location` on search jump.
  - Resolved P3 by removing hardcoded hex fallbacks in `BrowserSettingsPage.tsx` and `ComputerUseSettingsPage.tsx`.
- **Round 2 (`codex / gpt-6.1-terra`, high)**: `P0: 0, P1: 0, P2: 1, P3: 1`.
  - Addressed the remaining P2 copy precision (`chrome-bridge status` vs `chrome-bridge install` across all 9 locales) and added explicit `useLocation()` assertion in `SettingsNav.test.tsx` proving `scopeMachine` preservation in the V1 location bridge.

## Verification Proofs
- `pnpm -r typecheck` -> 16/16 workspace packages passed (exit 0).
- `pnpm check:i18n` -> 9 languages (`en, de, es, fr, ja, ko, pt-BR, ru, zh`), 9,337 keys, 0 missing keys, 0 problems, 0 new hard-coded UI text.
- `pnpm check:ratchets` -> all ratchets passed (`file-lines-over-1000: 0 / 0`, `unwired-stub-placeholders: 35 / 35`, `react-compiler-bailouts: 0 / 0`, `ts-orphan-exports-and-stubs: 260 / 260`).
- `pnpm --filter @goat2/web exec vitest run --project unit src/settings/ src/ui-state/noPlannedShells.test.ts src/device/devicesSettingsPage.test.tsx` -> 91/91 files, 634/634 tests passed (with `MemorySettingsPage.test.tsx` 11/11 verified clean in isolation after an initial concurrent-typecheck timeout, and final 5-file search/IA/Browser/noPlannedShells rerun 28/28 passed after synonym polish).
- Playwright E2E (`agent-browser-settings.spec.ts` + `device-settings-agent-access.spec.ts` + before/after Light & Dark visual captures) -> all 6 specs passed; rendered Light & Dark screenshots inspected for sidebar fit (zero scroll at 1280×820), 720px Computer Use layout, Browser & Chrome Extension disclosure, Vault & Passkeys calm layout, and EN/KO search precision.
- `NOT RUN:` Full Rust workspace tests (`cargo test --workspace`), non-Settings web unit suites, and cross-platform desktop packaging / mobile simulator suites (out of scope for targeted `apps/web` Settings UI + search + i18n change).

