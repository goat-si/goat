# packages/v1/client-runtime dead-code prune

## Goal

Remove modules of `packages/v1/client-runtime` (GOAT 1 leftovers) that nothing in the workspace calls, with their
orphaned tests, exports and barrel lines, and leave an inventory of the live surface so later cuts can slice it.

## Baseline & Audit Evidence

Baseline `origin/goat2` bba00f340e (2026-12-11). 987 files under `src/` (519 production, 468 test/bench).

Observed with a scratch reachability script (not committed):

- Roots: every `@goat/client-runtime/<subpath>` string in non-package code (resolved through `package.json`
  exports), every relative import from outside the package that lands in it (web seam and lifted files), and every
  `packages/(v1/)client-runtime/src/...` path named by tooling (`scripts/v1-lift.d/*.txt` incl. `dir:` lines,
  `apps/web/src/v1/aliases.json`, `workspace-bridges.json`, `apps/web/tsconfig.v1.paths.json`,
  `apps/forge-helper/tsconfig.v1.json`, `scripts/surface-parity.json`, ratchet sources). Internal edges: relative,
  self-package, `vi.mock`/`require`/dynamic imports.
- File pass: 4 production modules unreachable (`load-balancing.ts`, `state/globalSkills.ts`, `state/hubProxy.ts`,
  `state/previewSessions.ts`); the other 19 unreachable files are test kits used by live tests.
- Symbol pass (barrels make every re-exported module look reachable): a module is dead when none of its exported
  names appears outside its own file, the package's tests and re-export lines. Found 9 more; 6 were removed (below),
  3 kept (Decisions).
- A stricter pass without tooling or external-test roots adds only 5 fixtures used by mobile/web tests (kept).
- Product context (reviewer, docs): GOAT 2 has no auto machine balancing (`docs/lanes/goat2_ts_composer_machine_picker.md:46`)
  and replaced the hub connection catalog with direct Pen (`docs/lanes/PART9.md:106`).

## Decisions

- Deleted (10 modules, 672 lines): `load-balancing.ts`, `state/globalSkills.ts`, `state/hubProxy.ts`,
  `state/previewSessions.ts`, `connection/catalogHost.ts`, `connection/diagnostic.ts`, `rpc/catalogHost.ts`,
  `goatBot/avatarDot.ts`, `goatBot/unread.ts`, `relay/accountDeletion.ts`; their 9 tests; exports
  `./load-balancing`, `./state/global-skills`, `./state/preview-sessions`, `./state/hubProxy`; barrel lines in
  `connection/`, `rpc/`, `relay/`, `goatBot/index.ts`; the cases for them in `state/projectGrouping.test.ts` and
  `state/commandPermissions.test.ts`.
- Kept `environment/knownEnvironment.ts` (types only, no users): the web seam
  `apps/web/src/v1/seam/packages/client-runtime/src/environment/index.ts` re-exports it and the seam belongs to
  another lane.
- Kept `errors/orchestration.ts`: `dir:packages/client-runtime/src/errors` (`scripts/v1-lift.d/providers.txt`) pins
  the folder to v1 bytes; deleting it fails `v1-lift.py --check` (observed: 2 problems) unless that lane records an
  adaptation.
- Kept `connection/sshFailure.ts`: no production caller, but 6 live `EnvironmentSupervisor` tests build their SSH
  failures with it; remove it together with the supervisor's SSH branches.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_client-runtime-prune` | client-runtime prune lane | deletions above | ef0eafdbb1 (2026-12-11), plus this entry |

## Verification Proofs

On ef0eafdbb1 (observed):

- `pnpm -r typecheck` -> exit 0 (web incl. `tsconfig.v1.json`, mobile, desktop, forge-helper, client-runtime).
- `pnpm --filter @goat/client-runtime test` -> 458 files, 5113 tests passed.
- `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 problems),
  `python3 scripts/v1-lift.py --check` (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings) -> exit 0.
- Review: Codex gpt-6.1-terra (high), one round, PASS, no P0/P1.

NOT RUN: full CI suites (`scripts/ci-full.sh`), mobile simulator (no `apps/mobile` change).

## Open Gaps

1. `connection/sshFailure.ts` and the supervisor's SSH preparation branches: prune together in a later cut.
2. `errors/orchestration.ts` and `environment/knownEnvironment.ts`: drop when their lift record / seam owner does.
3. Export-level dead code inside live modules (barrels re-exporting unused names) was not pruned in this pass.
