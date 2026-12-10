# Muse engine: native Rust port

## Goal
Muse threads run without the Node engine helper: a native Rust driver in
`crates/goat2-engine-sdk/src/muse/` speaks the Muse Session Protocol (MSP, `muse serve`, newline-framed
JSON-RPC 2.0 over stdio) directly. The host selects it with `GOAT2_MUSE_NATIVE=1`; without the switch Muse
keeps running through `apps/engine-helper` until the native driver is verified against a live `muse serve`.
Retiring the helper's Muse engine and `packages/v1/provider-muse` follows that live verification.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `bba00f340e` (2026-12-11).
- Helper Muse engine (observed, read): `apps/engine-helper/src/engines/muse/` index.ts (session, notifications,
  approvals, questions, wake/continuation, steer, interrupt, usage, probe, MCP config), sdk.ts (spawn args,
  environment, handshake), presentation.ts (item projection), attachments.ts, textGeneration.ts.
- Rust glue the helper path relies on (observed, read): `crates/goat2-engine-sdk/src/helper/` (factory, session,
  translator), `helper_redaction.rs`, `terminal.rs` (`muse resume`), `capabilities/muse.json`, `jsonl.rs`
  (send-gated JSONL connection), `process.rs` (process-group spawn).
- Wire authority: the official MSP 1.4 docs (meta-models.github.io/muse-code-sdk/1.4: msp-wire, msp-concepts,
  generated method reference) and `@muse-code/sdk` 1.4.6 (`dist/src/msp.d.ts`, `connection/connection.js`,
  `connection/spawn.js`), the SDK the helper runs today.
- Layering (observed): `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 violations.
- Live Muse CLI (observed): no `muse` binary on the build host used for this work.

## Decisions
- Location: a `muse` module in `goat2-engine-sdk` (layer 0) beside the native Pi driver. It reuses
  `jsonl::Connection` (P0-01.8 send gate), `process::Launch`/`ChildProcess` (spawn guard, process group,
  host-identity scrub), `HelperRedaction`/`HelperEventRedactor`, `terminal::muse_launch` and the v1 capability
  literal. A separate crate would have to re-export those internals.
- Switch: `GOAT2_MUSE_NATIVE=1` in `goat2-host-engines` `engine/sdk.rs` registers the native factory under
  `muse` (with or without the helper); anything else keeps the helper factory.
- Parity target: behaviour of the helper Muse engine plus the Rust helper glue, event for event, including the
  envelope redaction, request handle scheme, wake/continuation, full-access workflow-child auto-accept and the
  turn admission uncertainty rules.
- Slices: A wire/handshake/probe/text generation and a scripted fake `muse serve`; B pure projection logic
  (items, approvals, questions, usage, attachments); C session engine, factory and host wiring; D review.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_muse_native | Muse native lead | all slices | (open) |

## Verification Proofs
(filled as slices land)

NOT RUN: live `muse serve` session (no Muse CLI on the build host).

## Open Gaps
- Live verification against a signed-in Muse CLI, then default the switch on and delete the helper's Muse engine.

