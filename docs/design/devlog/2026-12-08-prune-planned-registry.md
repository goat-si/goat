# Prune the planned registry

## Goal

`apps/web/src/planned/registry.ts`, its translation keys and `docs/structure/60_planned.md` list only planned
shells that the app can still render, per the Zero-Stub Rule. Branch `goat2_ts_r3_prune_planned_registry`.

## Baseline & Audit Evidence

Baseline `origin/goat2` `ce998517d2`. Inferred from reading code at that commit:

- All 10 registry entries have a live caller. `activity` is an opt-in rail item (`App.tsx`, off by default in
  `v1/seam/goat2/sidebar/railPrefs.ts`, can be shown from the rail More menu). `pull-requests` and
  `panel-pull-requests` render while `host_status.forge` is false or unknown; the host advertises forge only when a
  forge service is configured (`serves_forge` in `crates/goat2-host-ports/src/api.rs`). `files-office` and
  `files-archive` render through `AttachmentFilePreview.tsx`. The five `machines-*` entries render in
  `settings/MachinesSettingsPage.tsx` and `settings/machines/MachineControls.tsx`.
- `planned.machines` and `planned.routines` translation keys had no caller in any locale (retired registry ids).
- `60_planned.md` listed `settings-section`, which is not in the registry.
- No `planned-*` ratchet exists in `scripts/ratchets.json`; `unwired-stub-placeholders` measured 48 against 55.

## Decisions

- Registry unchanged: deleting any entry would remove a rendered shell.
- Removed the two orphaned keys from all 9 locales; rewrote the doc table with where each entry renders.
- Lowered only `unwired-stub-placeholders` to 48; `casts-to-any` and the Rust `goat2-host-src-lines` were left for
  their owners.

## Verification

Observed on 2026-12-08 on this branch: `pnpm --filter @goat2/web typecheck` clean; vitest on `src/planned`,
`src/i18n`, Machines settings, forge UI, design compliance and shell polish: 14 files, 141 tests passed;
`pnpm check:i18n` 0 missing; `pnpm run check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings.

NOT RUN: Rust builds and tests (TS-only lane on a low-disk machine), full `apps/web` vitest suite, Playwright e2e.
