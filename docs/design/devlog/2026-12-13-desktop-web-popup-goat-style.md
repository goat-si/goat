# Desktop & Web Popups, Dialogs, Modals, Popovers & Sheets — GOAT 2 House Style

## Goal

Eliminate stock T3 Code styling, raw unstyled fixed-div modals, `< 12px` typography floor violations, chromatic primary/toggle accents, frosted backdrop transition jank, and unlocalized technical copy across every non-settings popup, dialog, alert-dialog, popover, sheet, command palette, and onboarding overlay in `apps/web/src/` — unifying all of them under GOAT 2's Recessed Precision / Layered Neutral house style (`DESIGN.md`).

- **Class:** C3 (shared UI primitives + 28 dialogs/modals/popovers + 9-locale i18n keys).
- **Strict Owned Scope:** `apps/web/src/popup/**`, `apps/web/src/components/ui/{dialog,alert-dialog,popover,sheet,alert}.tsx`, owned non-settings dialogs/modals/popovers/sheets, and non-`settings`/`mediaGen` namespaces in `apps/web/src/i18n/translations/*`. Zero edits to `apps/web/src/settings/**`, `apps/web/src/media-gen/**`, `apps/web/src/timeline/rowVisibility*`, `apps/web/src/lift-entry.css`, `apps/mobile/`, or `crates/`.

## Baseline & Audit Evidence

- **Baseline commit:** `12d3a8cefa` (`origin/goat2`, 2026-12-13).
- **Disk & machine preflight (observed now):** `scripts/disk-preflight.sh` -> exit 0 (`309 GB free`, `kache 2.4.0`).

### Audit Inventory (inferred from reading all 34 owned files at `12d3a8cefa`)

#### A. Core Popup Primitives & CSS Cascade
1. **`apps/web/src/popup/popupPolish.css:5-59`**: Preserves commit `fb8783cac0` Light (`#FFFFFF`) & Dark (`#202023` / `#1B1B1E` / `#27272B`) overlay tokens tested by `apps/web/src/popupPolish.browser.test.tsx`, but:
   - Missing `--goat2-scrim` token (referenced without fallback in `ProactiveDraftModal.tsx:173` and with raw fallback in `FleetDecommissionDialog.tsx:132`).
   - Lacks shared GOAT 2 modal surface/header/body/footer/input/focus/motion classes for standalone portals (`ProactiveDraftModal`, `SplitThreadDialog`, `HelpDocsDialog`, `ReportProblemDialog`, `FleetDecommissionDialog`, `AddMachineDialog`, `ContinueOnMachineDialog`).
   - Lacks `:focus-visible` styling for `[data-rail-more-popover] input`.
   - Dialog/sheet backdrops (`dialog-styles.ts:2`, `sheet.tsx:22`, `lift-entry.css:782-783`) still animate `transition-all` across `backdrop-filter: blur(...)`.
2. **`apps/web/src/components/ui/dialog.tsx:171-242` & `alert-dialog.tsx:90-145`**: Stock T3 `text-xl` (20px) dialog titles, generous stock `p-6` header/panel proportions, `transition-all` backdrop animation, and `DialogPopup` doesn't import `popupPolish.css` directly.
3. **`apps/web/src/components/ui/popover.tsx:90-98`**: Retains stock T3 `before:shadow-[0_1px_...]` / `dark:before:shadow-[0_-1px_...]` inner bevel pseudo-elements and heavy `shadow-[0_16px_40px_-18px_rgb(0_0_0/55%)]`.
4. **`apps/web/src/components/ui/sheet.tsx:22,93,101,116,145`**: Frosted `backdrop-blur-xs` + `transition-all` backdrop, stock `before:shadow` bevels, square side edges (no `14px` left-arc sheet rounding on `side="right"`), hardcoded English `aria-label="Close"` (missing `useGT()`), and stock `text-xl` `SheetTitle`.
5. **`apps/web/src/components/ui/alert.tsx:20`**: `sidebar` variant uses `text-[11px]` (`FE-TYPO-FLOOR-01` violation `< 12px`).

#### B. Raw Unstyled / Custom Fixed-Div Modals (8 files)
1. **`apps/web/src/bot-home/ProactiveDraftModal.tsx:70-79,166-203,288-309,364-391`**: Undefined `var(--goat2-scrim)` produces a transparent backdrop; uses L2 `var(--composer-float)` instead of L3 dialog shadow; missing `maxHeight`/`overflowY: auto` scroll containment; Esc lacks `isImeComposingEvent`; no focus trap/restore; raw textarea & Send button lack `:focus-visible` and `:hover`.
2. **`apps/web/src/bot-home/SplitThreadDialog.tsx:22-39`**: Not portaled; hardcoded `rgba(0,0,0,.3)`; `borderRadius: 12`; raw `"×"` glyph instead of `XIcon` SVG; Esc bound only to inner div; static `id="split-dialog-title"`.
3. **`apps/web/src/fleet/FleetDecommissionDialog.tsx:87-89,121-244`**: Not portaled; undefined `--goat2-scrim` + hardcoded hex/rgba literals (`#FFFFFF`, `#ECECEC`, `rgba(0,0,0,0.35)`, `#b42318`); unstyled native `<select>`/`<input>` break Dark-mode contrast; chromatic native checkbox; Esc lacks IME guard + `preventDefault`; `<code>` paths render in sans-serif `"SF Pro"`.
4. **`apps/web/src/fleet/AddMachineDialog.tsx:411-425,470,505-541`**: Not portaled; uses legacy Paper `Button` / `--goat2-shadow-dialog`; 2-tab view leaves empty 3rd grid column; `onTabKeyDown` missing IME guard; CTA fallback can surface raw `nodeId`.
5. **`apps/web/src/help/HelpDocsDialog.tsx:212-352,475-566`**: Not portaled (`zIndex: 55`); hardcoded `rgba(0,0,0,0.36)` & `0 20px 60px rgba(0,0,0,0.24)` & `borderRadius: 16`; broken Esc (inner div only, no initial focus/trap/restore); search input has `outline: "none"` with no focus indicator; zero `:hover`/`:focus-visible` across buttons; uses `aria-label` instead of `aria-labelledby`.
6. **`apps/web/src/help/ReportProblemDialog.tsx:79,218-375,411-689`**: Same raw backdrop/shadow/radius/portal/focus/Esc/hover issues as `HelpDocsDialog`; `radiogroup` lacks Arrow key navigation; textarea uses JS state outline hack; Dark-mode checkbox contrast risk.
7. **`apps/web/src/orchestration/ContinueOnMachineDialog.tsx:48-115`**: Nested Settings `CARD_STYLE` with hardcoded hex fallbacks; missing Esc/close/focus-visible/hover; disabled buttons omit visual disabled state; static select `id`.
8. **`apps/web/src/components/chat/ExpandedImageDialog.tsx:453-532,675-687`**: Raw fixed div with frosted `backdrop-blur-xs`, `z-50`, heavy `shadow-2xl`, `bg-background`; three `< 12px` typography violations (`text-2xs`, `text-3xs`); raw Unicode `−`/`+` glyphs instead of `MinusIcon`/`PlusIcon`; no focus containment; symmetric `transition-opacity`.

#### C. Canonical Dialog / AlertDialog / Popover / Sheet Users with T3 Stock or Compliance Gaps (19 files)
1. **`apps/web/src/KeyboardShortcutsDialog.tsx:95,197,214`**: `text-[11px]` (`< 12px`) on `row.when`; `bg-background/50` + `hover:bg-muted/45` instead of `--surface-code-well` / `--goat2-overlay-item-hover`.
2. **`apps/web/src/RailAccountMenu.tsx:366`**: `text-[11px]` (`< 12px`) on avatar initial.
3. **`apps/web/src/onboarding/WelcomePopup.tsx:154`**: Unstyled native retry `<button>` on error state; lacks overlay border/motion hook.
4. **`apps/web/src/components/CommandPaletteDialogFrame.tsx:14-19`**, **`apps/web/src/palette/command-palette/OpenCommandPaletteDialog.tsx:141-143,220-227,263-274`**, **`paletteGroups.tsx:348-451`**, **`paletteFolderPicker.tsx:137-138`**: Hardcoded English strings (aria-labels, `"Enter"`, 8 clone/project labels, raw `"WSL backend"` toast jargon); unstyled submenu Back button missing `:focus-visible`/hover/padding; error banners rendered in `text-muted-foreground`; missing `aria-hidden="true"` on decorative icons.
5. **`apps/web/src/components/search/ProjectContentSearchDialog.tsx:101,262,330,352,378,387,407,425-436`**: React `onMouseEnter` state mutation (`MOTION-HOVER-01` violation); hardcoded `amber-500/*` literals; symmetric `transition-colors`; missing `focus-visible` rings & `tabular-nums`; raw footer instead of `<Kbd>` pills.
6. **`apps/web/src/components/PullRequestThreadDialog.tsx:9`**: Single-line minified JSX; 10+ hardcoded English strings; stock `bg-muted/24` box; missing `tabular-nums`; clickable close `X` while `pending`; `text-destructive` instead of `--signal-danger-text`.
7. **`apps/web/src/components/CustomSnoozeDialog.tsx:133,231-253`**: Uneven grid label gap (`gap-1.5` vs `gap-2`); unstyled error text size/tone; inconsistent footer button size.
8. **`apps/web/src/components/RightPanelSheet.tsx:28,31`**: Hardcoded English `"Workspace panel"`; arbitrary `max-[760px]` pixel breakpoint.
9. **`apps/web/src/components/chat/HtmlRenderDialog.tsx:30-32,198,238`** & **`LiveVisualFullscreenDialog.tsx:276,331-391`**: Heavy `shadow-2xl` + `rounded-lg` + `ring-1`; inconsistent bottom zoom toolbars (hardcoded `text-white/80` + muted `variant="overlay"` in `LiveVisualFullscreenDialog`); missing `tabular-nums`, `role="alert"`, `aria-hidden`, and i18n on fetch errors.
10. **`apps/web/src/components/pullRequest/LinkPullRequestDialog.tsx:171-208`**: Missing input `<Label>`/`aria-label`; deprecated `keyCode === 229`; missing `tabular-nums` and `role="alert"`; close `X` active while `pending`.
11. **`apps/web/src/sidebar/RailMorePopover.tsx:183-569`**: Chromatic blue `var(--goat2-accent-blue)` on `"Reset to defaults"` and `role="switch"` (`FE-COLOR-RESTRAINT-01`); 10 `< 12px` font-size violations; 6 hand-rolled SVGs with mismatched stroke widths; missing `:focus-visible` on search input; missing `tabular-nums` on badge count.
12. **`apps/web/src/sidebar/SidebarOrganizePopover.tsx:282-579`**: 10 `< 12px` font-size violations; double-nested inset containers (`DESIGN.md` §3.4 NO 6); 11 symmetric `transition-colors` rows (`MOTION-HOVER-01`); chromatic `bg-info` dot; arbitrary `w-[244px]`.
13. **`apps/web/src/details/V1ThreadDetailsPopover.tsx:296-324`**: Mixed inline styles; missing `aria-controls` on header `Toggle`.
14. **`apps/web/src/device/DeviceAuthModal.tsx:17,234-314`**: `<strong>` (`700` weight); underline tab bar instead of neutral segmented control; `text-destructive` instead of `--signal-danger-text`; muted setup link instead of `--signal-needs`; raw `DeviceRuntimeAuthCard` `<div role="dialog">` missing surface/modal/IME guard.
15. **`apps/web/src/forge/PublishRepositoryDialog.tsx:93-101`**: Chromatic native radio input; unstyled Advanced toggle missing hover/focus/chevron; native `<select>` missing focus ring; static element IDs; unstyled pending status text.
16. **`apps/web/src/historySearch/HistorySearchDialog.tsx:137,254-261,312-325`**: Missing `cursor-pointer` and `focus-visible:ring-2`; inline IME check instead of `isImeComposingEvent`.
17. **`apps/web/src/speech/VoiceModelDialog.tsx:140-209`**: Raw unstyled `<input>`, chromatic native `<input type="checkbox">` and `<progress>`; stock `bg-accent` badge; missing `DialogFooter` and loading/empty states.
18. **`apps/web/src/timeline/CheckpointRollbackDialog.tsx:55,180-306`**: Body content stuffed inside `<AlertDialogHeader>`; raw buttons missing `focus-visible:ring-2`; error alert in `text-muted-foreground`; static ID; confirm button bypasses `AlertDialogAction`.
19. **`apps/web/src/updates/UpdateEverythingDialog.tsx:593-962`**: `text-[11px]` tab pill (`< 12px`); symmetric `transition-colors` on tabs; manual Esc missing `isImeComposingEvent`; stock `bg-muted/20..35` washes.
20. **`apps/web/src/usage/ModelPricesDialog.tsx:124-253`**: Two `text-[11px]` violations; symmetric `transition-colors`; static IDs; non-standard table header weight.

## Decisions

1. **Preserve `#5460` Dark overlay surface tokens (`#202023` / `#1B1B1E` / `#27272B`) in `popupPolish.css`:** Commit `fb8783cac0` intentionally lifted these values and pinned them in `apps/web/src/popupPolish.browser.test.tsx`. We build on top of them (GPU-composited `160ms cubic-bezier(0.22, 1, 0.36, 1)` transitions, `150ms` opacity-only backdrop transitions, and unified `.goat2-modal-*` classes) without breaking the `#5460` baseline or editing out-of-scope `lift-entry.css`.
2. **Never import `popupPolish.css` from `components/ui/*.tsx` (Dual A-Gate P0-1):** `components/ui/` is `L2-kit` and `popup/` is `L4` (`frontend-layer-violations: max 0`); `main.tsx:6-7` already loads `popupPolish.css` immediately after `lift-entry.css`. In `sheet.tsx`, use `useGT()` (`gt("Close")`, already in GOAT 1's catalog) instead of `useWebT`.
3. **Do NOT override `.bg-primary` in `popupPolish.css` (Dual A-Gate P1-1):** Default GOAT 2 `--primary` is already monochrome (`var(--foreground)`), while custom user themes intentionally tint `--primary`. Fix chromatic colors only where code hardcodes them (`RailMorePopover`, `ProjectContentSearchDialog`, `SidebarOrganizePopover`, `VoiceModelDialog`, `PublishRepositoryDialog`, `FleetDecommissionDialog`).
4. **Do NOT define `--goat2-scrim` globally (Dual A-Gate P2-7):** Two out-of-scope settings files rely on `--goat2-scrim` fallbacks (`0.48` / `0.35`). Use `var(--goat2-overlay-scrim)` directly in `ProactiveDraftModal.tsx` and `FleetDecommissionDialog.tsx`.
5. **Zero net new `useEffect` hooks & preserve in-tree/nested modal contracts (Dual A-Gate P0-2, P0-4, P1-5):** Keep `AddMachineDialog` (nested inside `WelcomeShell`, issues #5566/#5616), `ContinueOnMachineDialog` (inline inside `OrchestrationBoard`'s `DialogPopup`), `SplitThreadDialog`, `FleetDecommissionDialog`, `HelpDocsDialog`, and `ReportProblemDialog` mounted in their existing DOM hosts while upgrading them to GOAT 2 `.goat2-modal-*` classes, semantic tokens, and `useEscapeLayer({ tier: "modalDialog" })` / existing effects (0 net `useEffect` additions, preserving `react-effect-hooks` ratchet).
6. **Keep `UpdateEverythingDialog.tsx` `<= 999` lines (Dual A-Gate P0-3):** Currently 999 lines against `file-lines-over-1000: max 0`. Keep net line delta `<= 0`.
7. **Keep `RightPanelSheet` square left edge & `max-[760px]` breakpoint (Dual A-Gate P2-9):** Browser tab's native webview sits over `RightPanelSheet` (gap G32); round only `variant === "inset"` sheets (`14px`) and preserve `v1SheetPortalRoot`.
8. **Preserve `AddProjectToMachineDialog.tsx` exported no-op contract:** `BranchToolbar.tsx:703` (outside owned scope) calls `openAddProjectToMachine()`; keep its signature intact.
9. **Phase D label discipline:** Lane packet explicitly specifies Ready PR with `0 ci:*` labels (`authority.merge = false`; coordinator sequences serial merges & batched CI) and Fast CI 100% green on exact HEAD.

## Dual A-Gate Review Log (2026-12-13)

- **Reviewer 1 (`antigravity / gemini-4-neon`, `thr_2b226559b93721402029b236f6ce4995`):** `NEEDS_CHANGES` — caught P0 layer violation (`dialog.tsx` -> `popupPolish.css`), P0 test/nesting regressions from portaling 5 modals (`SplitThreadDialog`, `FleetDecommissionDialog`, `AddMachineDialog`/`WelcomeShell`, `HelpAndReportDialogs`, `ContinueOnMachineDialog`), P0 `UpdateEverythingDialog.tsx` 999-line ratchet, P0 `react-effect-hooks` ratchet, and P1 `.bg-primary` custom-theme regression. **All resolved in Decisions #2–#6 above.**
- **Reviewer 2 (`codex / anthropic/claude-opus-5-5`, `thr_6bc8b50f06fbb5308e3a979550269131`):** `NEEDS_CHANGES` — independently confirmed `.bg-primary` custom-theme regression, `UpdateEverythingDialog.tsx` 999-line cap, `react-effect-hooks` cap (recommending `useEscapeLayer`), `AddMachineDialog`/`WelcomeShell` nesting, `--goat2-scrim` leak to settings files, `RightPanelSheet` Browser webview gap G32, and i18n gate rules (`UNTRANSLATABLE_GT_CEILING`, core vs lazy groups, hardcoded baseline). **All resolved in Decisions #2–#9 above.**

## Dual C-Gate Review Log (2026-12-13)

- **Round 1 — Opus 5.5 (`codex / anthropic/claude-opus-5-5`, `thr_b2589a6acf8822021f79a0d985fca653`):** `NEEDS_CHANGES` on `bc7e557982`:
  - **P1-1 (fixed):** Restored fixed `EXTERNAL_EDITS_LIST_ID = "checkpoint-external-edits-list"` in `CheckpointRollbackDialog.tsx` (fixes `checkpointRollback.test.tsx:681`).
  - **P1-2 & P3-8 (fixed):** Replaced fixed white-on-red `.goat2-modal-btn[data-variant="danger"]` fill (2.77:1 Dark / 1.90:1 Dark high-contrast) with AA+ token-only outlined danger button (`border-color: var(--goat2-danger-border)`, `color: var(--goat2-danger-text)`, 6.21:1–9.05:1 contrast across Light/Dark/HC).
  - **P1-3 (fixed):** Switched `ProactiveDraftModal.tsx` Escape/focus-restore effect to `useLatestRef` (`busyRef`, `onCloseRef`) so cleanup restores focus ONLY on unmount, never on parent re-renders or `busy` changes (0 net new `useEffect`s).
  - **P2-4 (fixed):** Replaced `className="size-4"` on `XIcon` outside `[data-v1]` with explicit `style={{ width: 16, height: 16 }}` in `ProactiveDraftModal`, `SplitThreadDialog`, `FleetDecommissionDialog`, and `ContinueOnMachineDialog`.
  - **P2-5 (documented):** Removing `onMouseEnter` state mutation in `ProjectContentSearchDialog.tsx` is required by `DESIGN.md` §8.2 (`MOTION-HOVER-01`: 100% pure CSS `:hover`, reserving JS `data-keyboard-highlighted` strictly for keyboard navigation).
  - **P2-6 (fixed):** Restored `data-provider-action` attributes on `FleetDecommissionDialog.tsx` footer buttons.
  - **P3-7, P3-9, P3-10 (fixed):** Removed redundant ternary in `ReportProblemDialog.tsx`, restored `<Button type="submit">` in `ModelPricesDialog.tsx` so initial focus stays on the first field, and removed permanent `will-change: transform, opacity` on `.goat2-modal-dialog`.
- **Round 2 — Opus 5.5 (`codex / anthropic/claude-opus-5-5`, `thr_b2589a6acf8822021f79a0d985fca653`):** `NEEDS_CHANGES` on `8f0fb2973e`:
  - Confirmed all 7 Round 1 fixes clean; caught **new P1** where `useId()` in `ModelPricesDialog.tsx` broke `#usage-price-model` / `#usage-price-<field>` lookups in `usage.test.tsx:764` and `usageLedger.test.tsx:482` (3 failures), and noted `--signal-danger-text` is undefined in `apps/web`.
  - **Resolved:** Restored fixed `usage-price-model` and `usage-price-${field.key}` IDs in `ModelPricesDialog.tsx` (`usage.test.tsx` + `usageLedger.test.tsx` now pass), and replaced every bare `var(--signal-danger-text)` / `var(--signal-needs)` across all 13 touched files (`popupPolish.css` + 12 dialog/modal files) with defined tokens `var(--goat2-danger-text)` and `var(--goat2-accent-blue)`.
- **Round 1 — Gemini 4 Neon (`antigravity / gemini-4-neon`, `thr_86b2754aec1dd4dd229704fa85dc23b0`):** `NEEDS_CHANGES` on `8f0fb2973e`:
  - **P1-1 (fixed in `ffb536f546`):** Replaced undefined `var(--signal-danger-text)` and `var(--signal-needs)` across all touched dialogs and `popupPolish.css` with defined tokens `var(--goat2-danger-text)` and `var(--goat2-accent-blue)`.
  - **P1-2 (fixed):** Reverted Restore confirm button in `CheckpointRollbackDialog.tsx` from `<AlertDialogAction>` back to `<Button>` so opening the rollback dialog never auto-focuses the destructive Restore action.
  - **P2-3 (fixed):** Replaced inline `all: "unset"` on buttons/toggles in `RailMorePopover.tsx` with explicit non-conflicting resets (`appearance: "none"`, `border: 0`, `font: "inherit"`, etc.) and stylesheet `background-color: transparent` in `popupPolish.css` so `:hover` and `:focus-visible` rules apply cleanly.
  - **P2-4 (fixed):** Raised `[data-add-machine-backdrop]` specificity to `[data-add-machine-backdrop].add-machine-backdrop` in `popupPolish.css` so it wins over lazy-loaded `addMachine.css`.
- **Final confirmation pass (exact code HEAD `6b1dfa20c1`):**
  - **Opus 5.5 (`codex / anthropic/claude-opus-5-5`, `thr_b2589a6acf8822021f79a0d985fca653`):** **PASS** (0 P0/P1 findings; confirmed `ModelPricesDialog` fixed IDs, `--goat2-danger-text`/`--goat2-accent-blue` tokens, `CheckpointRollbackDialog` non-autofocused Restore `<Button>`, `RailMorePopover` explicit resets, and `[data-add-machine-backdrop].add-machine-backdrop`; ran 134 unit test files / 1,017 tests passed, 0 failed).
  - **Gemini 4 Neon (`antigravity / gemini-4-neon`, `thr_86b2754aec1dd4dd229704fa85dc23b0`):** **PASS** (0 P0/P1 findings; verified strict owned-scope compliance and all P1/P2 fixes).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/96ca922e` | Polish-L4 | Desktop & Web popups, dialogs, modals, popovers, sheets | `6b1dfa20c1` (verified code HEAD, 2026-12-13; base `12d3a8cefa`) |

## Verification Proofs (fresh on `6b1dfa20c1`)

- `scripts/disk-preflight.sh` -> `disk-preflight: ok, 309 GB free on lidge-AI-AI; dev-machine-check: ok` (2026-12-13).
- `pnpm -r typecheck` -> exit 0 across all 22 workspace packages.
- `pnpm lint:oxlint` -> exit 0 (`0 warnings and 0 errors` on 12,305 files).
- `pnpm check:i18n` -> exit 0 (`9 languages (en, de, es, fr, ja, ko, pt-BR, ru, zh), 10865 keys, 0 missing keys, 0 problems, 0 untranslatable gt, 0 hardcoded UI text`).
- `pnpm check:ratchets` -> exit 0 (0 regressions; 5 ratchets improved below ceiling including `frontend-layer-allowlist`).
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` -> exit 0 (`entry JS: 4,830,429 B raw, 1,421,709 B gzip`, `lazy English keys: 0`, `entry bundle check passed`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- Focused Web unit tests (`pnpm --filter @goat2/web test` across 17 suites covering `usage`, `usageLedger`, `checkpointRollback`, `SplitThreadDialog`, `AddMachineDialog`, `FleetDecommissionDialog`, `HelpAndReportDialogs`, `ContinueOnMachineDialog`, `WelcomeShell`, `codeJoin`, `addSecondMac`, `ProjectContentSearchDialog`, `DeviceAuthModal`, `UpdateEverythingDialog`, `SidebarOrganizePopover`, `RailMorePopover`): `17/17` files, `182/182` tests PASS (plus reviewer pass over 134 unit test files: `1,017/1,017` PASS).
- Focused Chromium browser tests (`pnpm --filter @goat2/web test:browser` across `popupPolish`, `popupLayer`, `ExpandedImageDialog`, `PublishRepositoryDialog`, `CheckpointRollbackDialog`, `V1ThreadDetailsPopover`): `6/6` files, `43/43` tests PASS.
- Real Light & Dark Chromium captures (`1440×900 @2x` against `/?fake=1NEM-1`): visually inspected Command Palette, Account Menu, Help & Capabilities Modal, Keyboard Shortcuts Dialog, and Sidebar Organize Popover in both Light and Dark modes (0 contrast/alignment/border defects); uploaded to PR evidence branch.
- `NOT RUN:` PR Fast CI (watched on open PR in Phase D).

## Open Gaps

- None for Polish-L4 scope. Phase D hands off a Ready PR against `goat2` with 0 `ci:*` labels (`authority.merge = false`) and green Fast CI on exact HEAD.
