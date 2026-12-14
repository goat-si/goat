# Mobile native performance features graduate from Labs

Base `385c147beca4e205ea30b9072452d591817016fb`. Implementation `57bdbbe7a5f283c87703bfd4442b80099ba9fc11`.

## Decision and audit

- The mobile Settings registry supplies the stack via `apps/mobile/src/Stack.tsx:408` on the base.
  Removing the registration also removes the deep link. The App group now contains About, as in
  GOAT 1 at `bd37d35b333`, `apps/mobile/src/features/settings/SettingsRouteScreen.tsx:348`.
  No v1 code needed lifting. Storage retains its existing clear actions.
- A repository-wide consumer search found no active script using the launch object or trace bit.
  `apps/mobile/src/perf/perfHarness.ts` keeps session tracing, cadence and stress replay.
  No preference can disable native features or restart tracing. The old two-crash rollback is retired.
- `apps/mobile/src/persistence/hot-shell-store.ts` checks for the retired key at SQLite open.
  No deserialization or schema change is needed. If deletion fails the app can still use the database
  and will retry on the next open. Downgraded builds use their defaults after successful cleanup.
- `apps/mobile/src/connection/platform.ts` attaches the linked core on machine sockets.
  `apps/mobile/src/connection/runtime.ts` shares a single cache lookup and keeps KV for unavailable bridges.
  Thread requires the module and view, Bot checks the view, and both keep the React Native renderer
  for unsupported rows, rich interactions and older history implementations. Native edits are comments only.

## Evidence

- Before implementation, the settings and route-count assertions failed on the extra page, the trace
  test observed a preference read, and all three SQLite upgrade cases retained the retired key.
- `pnpm --filter @goat/mobile test --maxWorkers=6` restricted to 17 focused suites passed 155 tests.
  These exercised SQLite reopen and denied deletion, socket attachment and detach, concurrent cache reads,
  storage clearing, catalog parity, native linkage, both row mappers and the earlier-history handoff.
- `node scripts/check-discipline.ts 385c147bec 57bdbbe7a5` reported zero findings.
- The PR records the final-head gates and independent review outcomes.
- NOT RUN: Release Hermes iOS Simulator and screenshot upload on this Linux lane. The coordinator
  verifies populated Settings, Thread and Bot, including a rich-card handoff, on the final PR head.
