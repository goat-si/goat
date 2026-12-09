# GOAT browser checks of the demo host (#4675)

## Goal

A person or agent checking a web change in GOAT's built-in browser (`screen.tab()`) can reach the same demo-host
states the e2e specs reach, and can watch a Playwright spec run inside a GOAT tab, while the CLI spec run stays the
repeatable gate.

## Baseline & Audit Evidence

Baseline `origin/goat2` 95d7eba3ee (2026-12-09).

- Inferred from code: the e2e specs switch demo-host states with page-world hooks on `window.__goat2FakeHost`
  (`apps/web/src/host/fake-host/state.ts:226`; hooks in `apps/web/src/host/fake-host/scenes.ts`: `servePhones`
  :126, `serveLanConnections` :236, `showFleetRows` :67, `showFleetSnapshot` :71, `raiseIdentityAlerts` :371).
  Callers: `apps/web/e2e/ux-color-controls.spec.ts:25`, `apps/web/e2e/fleet.spec.ts:111,175,232`.
- Inferred from code: `tab.evaluate` itself runs any expression except cookie access
  (`apps/desktop/src/preview/automation/AutomationActions.ts:759`); "read-only" is guidance in the built-in browser
  skill (`crates/goat2-host-skills/src/skills/builtin.rs:902`). Agents follow it, so hooks are out of reach in a tab.
- Inferred from code: the only URL inputs of the demo host are `?fake=<scene>` and `latency`
  (`apps/web/src/host/demoHost.ts:16`), so a state that needs a hook has no URL.
- Inferred from code: the theme is class-based and switchable in Settings > Appearance
  (`apps/web/src/v1/seam/hooks/useTheme.ts`); viewport and `prefers-reduced-motion` have no page-side control.

## Plan

1. `apps/web/src/host/demoPresets.ts` (pure): `parseDemoPresets(raw)` turns `demo=a,b` into known preset names
   or reports the unknown ones; `applyDemoPresets(fake, presets)` calls the matching hook with fixed fixtures.
   Presets: `phones`, `lan`, `lan-off`, `lan-relayless`, `fleet`, `fleet-rows`, `identity-alerts`.
   `createDemoHost` applies them after the scene setup. An unknown name throws, and `apps/web/src/main.tsx` shows it
   on the root error screen, so a typo never renders the default state as if the preset applied.
2. Unit test `apps/web/src/host/demoPresets.test.ts` (red first) and e2e `apps/web/e2e/demo-presets.spec.ts`:
   `?fake=1&demo=lan-off` shows the live "Connections on this network" switch, `demo=phones` shows Devices,
   `demo=nope` shows the error. `ux-color-controls.spec.ts` R6 uses the preset instead of the hook.
3. `apps/web/package.json` `e2e:ui`: Playwright UI mode on `127.0.0.1` with a free port; a GOAT tab opens the printed
   URL and watches one spec run with the spec's own `setViewportSize`/`emulateMedia`. `pnpm --filter @goat2/web shots
   <spec>` stays the gate.
4. Docs: `apps/web/README.md` and `.agents/skills/goat2/references/build-and-test.md` say how to check the demo host
   in GOAT's browser.

Verification: `pnpm --filter @goat2/web typecheck`, vitest for the new unit test, Playwright for the new and changed
specs, `pnpm check:ratchets`, `scripts/check-discipline.ts`, a live GOAT-tab run of a preset URL and of UI mode.

Out of scope: a native `tab.emulate` for ad hoc viewport/reduced-motion in cells (screen contract change, C4).

## Plan audit (Terra xhigh, round 1)

Three P1s, all taken: the `main.tsx` error path did not catch a throw from `createDemoHost` (now chained before
`mount`); pairing needed a scan after the invite exists (preset `phone-scan` scans each new invite after 1.5 s); presets
could mask each other through `fleetSnapshot()` precedence (one preset per group, fleet presets refused on scenes with
their own fleet snapshot). P2 taken: presets need `?fake=`; ports and the Vite one-server-per-worktree lock documented.

## Progress

- 2026-12-09: plan written.
- 2026-12-09: implemented in 7523ef3702 (branch `goat2_4675_goat_browser_demo_presets`).
- 2026-12-09: C-Gate review (codex `xai/grok-4.7` xhigh, round 1): PASS, no P0/P1. Fixed forward: `demoPresets.ts` in
  `ENTRY_FORBIDDEN_MODULES`; README says `demo=` without `?fake=` errors only on the prototype demo (82aa295a98);
  `demo=lan` turns the switch on (the default is unset, shown off, so it equalled `lan-off`) and `lan-relayless` sets it
  on so its reason shows, with the unit and e2e tests asserting on and off (ea8a487e49).
- Full `pnpm --filter @goat2/web test` on 7523ef3702 under load (UI mode and review running): 25 of 878 files failed on
  timeouts; the 25 rerun alone with `--maxWorkers=3`: 27 files (unit + unit-compiled), 265 tests passed.

NOT RUN: the full Web browser / Web & Desktop CI suites (manual batch lanes); GOAT tab checks of `fleet`,
`identity-alerts` and `lan-relayless` (the last checked in headless Chromium only).

## Verification (observed 2026-12-09 on 7523ef3702's tree)

- Red first: `demoPresets.test.ts` failed (module missing) and `e2e/demo-presets.spec.ts` failed 4/4 before the code.
- `vitest run --project unit src/host/demoPresets.test.ts src/test/entryIsolation.test.ts`: 6 + 2 passed.
- Playwright `e2e/demo-presets.spec.ts` 5 passed; `e2e/ux-color-controls.spec.ts` 12 passed (R6 now uses `demo=lan-off`).
- `pnpm --filter @goat2/web typecheck` exit 0; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0
  problems; `node scripts/check-discipline.ts origin/goat2` 0 findings.
- GOAT's built-in tab (`goat_screen_run`): `/?fake=1&demo=lan-off,phone-scan` showed the live "Connections on this
  network" switch, and Pair a device (after "turn on and pair") showed "Demo iPhone" with code 482 913. Playwright UI
  mode (`e2e:ui`) opened in a GOAT tab and ran `demo-presets.spec.ts`: 5 / 5 passed.
- Found on the way: `e2e/fleet.spec.ts` fails on the base 95d7eba3ee too (`getByTitle("Fleet")` no longer matches);
  not touched here.
