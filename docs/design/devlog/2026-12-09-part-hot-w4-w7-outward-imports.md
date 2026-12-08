# PART_HOT W4 lane W7: lifted v1 tree imports no GOAT 2 code outside the seam

## Goal
Files under `apps/web/src/v1` outside `seam/` import no GOAT 2 app code (`docs/lanes/PART_HOT_W4.md` §6, W7),
apart from the allow-listed `v1/i18n/locales.ts`. No behaviour change.

## Baseline & Audit Evidence
Base `origin/goat2` 425f1a2512. Observed with `python3 docs/lanes/PART_HOT_W4_measure.py seam`: outward
19 imports in 10 files, 9 of them outside the allow-list (`PullRequestCodeTab.tsx`, `PullRequestMarkdown.tsx`,
`PublishRepositoryDialog.tsx` and six tests).

## Decisions
- `PullRequestCodeTab.tsx:45` and `PullRequestMarkdown.tsx:13` import `useWebT` from `~/seam/goat2/forge/webI18n`
  (the bridge `PullRequestTimelineTab.tsx` already uses); their `adapted:` pins in `scripts/v1-lift.d/pr_panel.txt`
  carry the new SHA-256 and `docs/v1-lift-inventory.md` lists both imports as SEAM.
- `PublishRepositoryDialog.tsx` (no `v1-lift.d` line, one importer: `V1GitActionsControl.tsx`) moves to
  `v1/seam/goat2/forge/`; its `react-compiler-bailouts.json` key and `docs/PROVENANCE.md` row follow it.
  The web i18n hard-coded gate (`scripts/lib/web-i18n-hardcoded.ts:79`) skips non-seam v1 files, so the move brings
  the dialog's 38 existing English strings under it; they enter `scripts/lib/web-i18n-hardcoded-baseline.json`
  under the new path. Translating them is a visible change in 8 languages, outside this lane: follow-up.
- The six tests move to the mirrored place under `seam/` (`seam/env.test.ts`, `seam/components/...`) with every
  relative specifier (imports, `vi.mock`, `typeof import`) re-resolved from the old folder.
  `remoteWorkspaceChange.screen.test.tsx` types its fixture `null as unknown`: the `casts-to-any` ratchet counts seam
  files and would have gone 29 -> 30.
- `v1/terminal/ghostty/keyCodes.test.ts:2` and `runtimeAbi.test.ts:5` stay as they are. They are verbatim lifts
  (`scripts/v1-lift.d/terminal.txt:8`, `:11`), so an edit would break the lift check, and they are not dormant:
  `apps/web/vitest.config.ts:24-29` aliases `vite-plus/test` to vitest and maps the five-dot
  `native/libghostty-vt/` path to `src/v1/native/libghostty-vt/`. Observed: both files run in the unit project,
  9 tests pass. §6's "probably not run" note is superseded.

## Proofs (observed at the lane head)
- `PART_HOT_W4_measure.py seam`: outward 1 import in 1 file (`v1/i18n/locales.ts:1`, allow-listed); counted files 9 -> 0.
- `python3 scripts/v1-lift.py --check`: 0 problems; `bash scripts/test-v1-lift.sh`: ok.
- `pnpm --filter @goat2/web typecheck` (tsconfig.json and tsconfig.v1.json): exit 0.
- `pnpm typecheck:v1-all` (not a gate): 1074 errors at base and head, identical after mapping moved paths.
- vitest unit: the six moved tests and the two ghostty tests, 8 files, 41 tests pass. vitest browser: forge
  `Code`, `CodeParity`, `PrSuggestions`, `Timeline`, `PrActions`, 5 files, 103 tests pass.
- `pnpm check:ratchets`: exit 0; `node scripts/check-discipline.ts`: 0 findings.

NOT RUN: the full web unit and browser suites (only the files above); no screenshot (imports and file moves only).
