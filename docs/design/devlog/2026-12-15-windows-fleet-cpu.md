# Windows CPU in Machines and Fleet

## Scope and audit

Gate D-1 approved the design at e9f623f034b6302b62cb2301dc2b8df5006ce81f with zero P0 and zero P1.
The review flagged mixed fleets because CPU usage is not a one-minute load average.

Code audit at that baseline found the following path.

- `crates/goat2-fleet/src/probe.rs:94,562` measures busy ticks on Windows with GetSystemTimes.
  `crates/goat2-host-kit/src/pressure.rs:193,419,1276` retains utilization and evaluates CPU pressure separately.
  `crates/goat2-host-core/src/core/commands/ws_host_reads.rs:140,153` projects the sample into the Fleet snapshot.
  `crates/goat2-fleet/src/lib.rs:119` requires CPU and memory but permits null load.
  `crates/goat2-contracts/src/machine.rs:471,482` carries both fields. Placement, usage and pressure need no change.
- `apps/web/src/fleet/fleetAdapter.ts:115,250` preserves CPU separately and drops switched-off samples.
  Fleet Analysis, fleetTelemetry, client-runtime host-metrics and fleetHeat already distinguish usage and load.
  ThreadDetailsTelemetry uses CPU directly. hostLoad groups pressure reasons without calculating percentages.
- GOAT 1 at bd37d35b333b06b79ef3de8c69716730300e1510 separates CPU and nullable load in
  `apps/web/src/components/settings/hostStatusView.ts:90-99`. Preserve GOAT 2's load-first Unix presentation.

## Change and evidence

At b5dcd6b617cfb447492f9be7ea337043319f92f1, `apps/web/src/fleet/hostMetrics.ts` selects the measurement.
The table labels mixed columns and titles each meter. Sessions and Settings label the fallback CPU.
Settings preserves uncapped per-core load. The compact views retain their cap.

Observed on Windows with a temporary Rust example calling probe::read and host_sample, serialized through serde_json.
The measured sample had 6% CPU, null load, 51% memory and 73% disk. Replaying it through the Fleet adapter
and real Chromium table changed the dash to 6% in Light and Dark. Other rows and connection metadata are fixtures.
Before the fix the two table widths, zero CPU session and Settings CPU assertions failed.
Afterward the web unit selection passed 266 tests and Chromium passed 8 including the temporary capture.
The PR records the final immutable head, review and gate results.

NOT RUN: live peer network transport or a packaged desktop session. The reproduction used an isolated probe and sample replay.

## Ratchet correction

The first review approved d3964eed5d8ab76001ceadfac71df02a0230acb1 with zero P0 and zero P1.
The ratchet gate then flagged a native tooltip and a 1,020-line test file.
Reused the shared tooltip and defaultFakeHostSettings. Repeated the Chromium capture and layout tests
(5 passed) and replayed the serialized sample through HostClient with ScriptedTransport
(1 passed, CPU 6% followed by a dash when the next snapshot had no sample).
