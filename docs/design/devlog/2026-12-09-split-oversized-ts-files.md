# Split oversized TS files (file-lines-over-1000 14 -> 9)

## Goal
Lower the `file-lines-over-1000` ratchet (`scripts/ratchets.json`) by splitting five authored TS files outside the
directories open PRs touch, with identical public exports and runtime behaviour, so every resulting file is under 1000
lines.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `f218e68581` (2026-12-09). Observed: the ratchet measured 14 files over 1000 lines; `python3
  scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Eligible files (outside `apps/web/src/{host,v1,threads,sidebar,settings,app,fleet,inbox}`, `apps/desktop/src/main.ts`
  and `scripts/react-compiler-bailouts.json`): `apps/desktop/src/hostSupervisor.ts` (1135),
  `apps/desktop/src/preview/automation/AutomationPorts.ts` (1016) and its test (1042),
  `apps/desktop/src/preview/CaptureRedaction.test.ts` (1101), `apps/engine-helper/test/opencode-admission.test.ts`
  (1632). No open PR against `goat2` touched them (`gh pr list`, observed).
- Plan audit (Codex gpt-6.1-terra, xhigh): no P0/P1. P2 notes taken: shared test helpers live where the ratchet and the
  unwired-seams audit classify them as test code; `sleep` stays imported by the supervisor; the process-group module
  never imports the contract; moved `setTimeout` watchdogs keep their `discipline-allow` line; each engine-helper test
  file loads the fake SDK through one shared setup module.

## Decisions
- `hostSupervisor.ts` keeps the class; its contract (`HostState`, `HostAnnounce`, `parseAnnounce`, options) moved to
  `hostSupervisorContract.ts` and the process-group helpers (`groupAlive`, `killGroup`) to `hostProcessGroup.ts`. Both
  are re-exported, so `main.ts` and tests import as before; both stay in the boot graph (`startupImportGraph.test.ts`,
  `bootBundle.test.ts` pass).
- `AutomationPorts.ts` keeps `createAutomationPorts`; the tab source contract, `parseThreadKey`/`runtimeTabIdFor` and
  the tab caps moved to `AutomationPortsContract.ts` (re-exported), the log text helpers to `AutomationPortLogs.ts`.
- Test files split by topic; the shared automation port harness is `testing/automationPorts.test.harness.ts`: the
  `.test.` infix keeps the desktop i18n scanner (`scripts/lib/desktop-i18n-hardcoded.ts`) from reading its fixture
  page title as UI text, and the name stays outside the `src/**/*.test.ts` runner glob.
- `scripts/lib/third-party-licenses.ts` (1095) was left: Vite and Metro configs load it directly.
- Only the `file-lines-over-1000` ceiling was lowered (14 -> 9); other lowerable ratchets belong to other lanes.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_hygiene_split_ts_files_over_1000` | hygiene lane | five file splits, ratchet 14 -> 9 | see the PR head (2026-12-09) |

## Verification Proofs
- `pnpm check:ratchets` -> exit 0, `file-lines-over-1000 9 / 9`, no ratchet over its ceiling.
- `tsc -p tsconfig.json` in `apps/desktop` and `apps/engine-helper` -> exit 0.
- Split test files: 98 / 37 / 30 test declarations before and after; the split files pass (engine-helper 100 pass,
  desktop automation + capture 68 pass, supervisor/attach/import graph/boot bundle 89 pass, 0 fail).
- Full suites: `node --test 'src/**/*.test.ts'` in `apps/desktop` -> 1222 pass, 0 fail, 5 skipped; `node --test
  'test/*.test.ts'` in `apps/engine-helper` -> 658 pass, 0 fail.
- `python3 scripts/v1-lift.py --check` -> 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

## Open Gaps
- None for this slice. Remaining files over 1000 lines sit in directories owned by open PRs or the v1 seam.
