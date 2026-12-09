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

## Progress

- 2026-12-09: plan written.
