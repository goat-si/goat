# Wave 5E — Composer controls v23: fused model phrase, compact effort slider, 3-column picker with effort fader

## Goal
Bring the web composer's model, speed and effort controls to the owner-approved v23 prototype (GOAT artifact
"GOAT 2 Composer Controls", version 23, plus the coordinator addendum for the options corner), in Recessed Precision
tones, light and dark, with zero backend, contract or Rust changes:
1. Rail: icon-only permission control; one phrase "⚡ <logo> <model> <effort or ∞>"; context ring right of the phrase;
   balanced ring / microphone / send spacing; a 26px send button.
2. Compact effort popover: speed corner (sub-card), options corner (sub-card), level + "Model ›", horizontal slider with
   Claude Ultracode as the top step and a separate Persistent (∞) circle.
3. Model picker: three fixed full-height columns (provider rail, one raised list card with a 36px dropdown footer, a
   vertical effort fader on the tray), no check marks, no side accent bar.

## Baseline
- Base: `origin/goat2` `0a993eb21ba` (observed via `git rev-parse origin/goat2`).
- Live picker code: `apps/web/src/providers/ModelChip.tsx` (the `components/chat/ProviderModelPicker.tsx` /
  `ModelPickerSidebar.tsx` tree is not reachable from the GOAT 2 composer; its `SELECTED_INDICATOR_CLASS` is left as is).

## Decisions
- Persistent (∞) drives the existing opt-in Persistence mode (`persistenceMode` through `PersistenceChoice` and
  `@goat2/client/persistence`), the same switch the composer already offered; the reasoning select's legacy
  `persistent` option stays out of the linear steps. Moving the slider while Persistent is on writes the effort and
  `persistenceMode: false` in one change; while Persistence is locked (a run is going) the slider is locked too.
- Ultracode is folded only when the model reports a boolean `ultracode` beside its reasoning select: the top step writes
  `effort: xhigh` (or the last step) + `ultracode: true`; any lower step writes that effort + `ultracode: false`.
- A drag previews and commits once on release (one change_thread per gesture); a click jumps; arrow / Page / Home / End
  keys commit per step.
- The full-access permission icon keeps the neutral ink emphasis from #4184 (the warning tint was removed on purpose).
- Context ring popover: Claude auto-compact presets were not added. `autoCompactWindow` is a machine-wide provider
  instance setting the web reads only as "configured", so the popover could not show which preset is active, and a
  remote thread's ring would write the local machine's setting. The existing usage readout stays.
- The footer shows a select's choice ("1M"), or the option's own name while it sits on a generic default ("Cyber Access"
  rather than a second "Standard"); a switch reads "Web search" when on and "Web search: Off" when off.
- `EffortSegmentedControl` and `ComposerExtraOptions` had no production caller left and were removed with their tests.
- Demo preset `models` (fake host only) serves a catalog with every control, for screenshots and manual checks.

## Branch
| Branch | Scope | Tip |
|---|---|---|
| `goat/7089a80a` | apps/web composer controls v23 | see PR |

## Verification (observed now)
- `pnpm --filter @goat2/web typecheck` exit 0.
- `vitest --project unit --project unit-compiled` on `src/providers` and `src/threads/planMode.component.test.tsx`: 38 files, 281 tests passed; full `pnpm --filter @goat2/web test`: 9287 passed, 6 failed before fixes (4 `liveMidTurnDiff` and 1 `recessedPrecisionGate` timeout pass alone; `darkModeSurfaces` updated).
- Browser: `ComposerControls.browser.test.tsx` (drag once to Ultracode, click-to-jump, fixed silhouette across Opus / Haiku / thinking-switch models, monochrome fill and knob, light and dark), `ComposerPrimaryActionPolish`, `ComposerNarrowLayout` passed.
- `pnpm check:ratchets`, `pnpm check:i18n`, `node apps/web/scripts/check-web-flat.mjs`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm lint:oxlint`: pass.
- NOT RUN: Playwright e2e specs (`e2e/composer-effort.spec.ts`, `e2e/persistence-mode.spec.ts`, `e2e/providers.spec.ts` still name the pre-v23 Service Tier group and option rows; they are not part of the CI gate).

## Open
- C-Gate and final PR numbers are recorded in the PR description and the coordinator report.
