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
- Event path: the native session writes the helper-protocol events the TS engine wrote and feeds them through the
  existing `helper::translator::Translator` (TurnItem host fields, `HelperEventRedactor`, UsageLimited, Exited), so
  the host sees what the helper path produced. The redactor also gets the secret-named environment values the
  helper's own redactor collected (redact.ts `collectOrderedSecrets`), via `HelperRedaction::from_spec_with`.
- Wire: the shared JSONL reader got one opt-in hook (`Dialect::malformed`, default no-op) so malformed lines become
  MSP protocol errors in read order; Pi and helper dialects are unchanged. Server requests are answered per host:
  receipts `{}` for sessions, internal-error refusals for text generation, `methodNotFound` for the probe (the
  three TS paths).
- Known deliberate differences: a delta stream's held redaction prefix is flushed when the item completes or the
  turn ends (the TS flushed it when the item stopped streaming); UTF-16 cuts that would split a surrogate pair cut
  before the pair; version-check stderr is a bounded tail (the TS failed the check above 64 KiB of stderr); the SDK's
  client-side fold, gap fill and commandId payload memory are not ported (the helper used none of them).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_muse_native | Muse native lead | all slices | landed as f95b46c374 (#5153, PR head ec17e6b8, 2026-12-11) |
| goat2_muse_native_stop | Muse native lead | unnamed interrupt stops a pending turn/start | follow-up PR against goat2 (tip in the PR) |

## Verification Proofs
Observed on the branch (lidge, Linux):
- `cargo test -p goat2-engine-sdk` -> exit 0, every suite ok (unit tests incl. wire, launch, probe, stream,
  scrub; integration suites muse_native_session, muse_native_approvals, muse_native_lifecycle, muse_native_redaction,
  muse_native_probe plus the existing helper and Pi suites).
- `cargo clippy -p goat2-engine-sdk -p goat2-host-engines --all-targets -- -D warnings` -> clean.
- `cargo test -p goat2-host-engines --lib engine::sdk` -> 6 passed (switch exactly "1"; native registers with or
  without the helper; capabilities, send gate and screen identity equal the helper factory's).
- `cargo fmt --all -- --check`, `python3 scripts/check-layers.py --manifests` (49 crates, 0 violations),
  `pnpm check:ratchets`, `pnpm check:parity` (0 findings), `node scripts/check-discipline.ts origin/goat2 HEAD`
  (no finding in the changed files).
- Regression proof: tests/muse_native_redaction.rs fails with the session's event scrub disabled (the split short
  Bearer token reaches the host) and passes with it.
- Fake-child tests: the native session tests start `goat2-fake-muse` and arm no short deadline before the MSP
  handshake answers; 50 runs with RUST_TEST_THREADS=4 on lidge under its own load (load average 29-46 on 16 cores
  from other lanes; no extra busy loops added there) -- result in the PR description.
- Reviews: Terra (gpt-6.1-terra, high) rounds found and the lead fixed: streaming Bearer hold-back, unbounded
  writes, helper event redaction and envelope preservation, exact-secret prefix holdback, Bearer header tokens with
  any whitespace, UTF-16 secret lengths, plain calls queued behind memory-gated records. Final round verdict in the PR.

NOT RUN: live `muse serve` session (no Muse CLI on the build host).

Follow-up (goat2_muse_native_stop, the five commits after ec17e6b8, cherry-picked onto goat2 after #5153 landed):
- An unnamed interrupt (the host's spawn_start_interrupt contract) now stops the start the session holds. A
  turn/start whose write has not begun is abandoned through a write cancel token that races the writer's
  WAITING->WRITING transition under one lock, so a stop that wins sends nothing and re-offers any wake turn the
  start had adopted; a start whose write began is interrupted once Muse admits it. tests/muse_native_stop.rs holds
  the held-gate and held-wake races; they failed with the cancellation disabled.
- Terra (gpt-6.1-terra, high): three focused rounds on this work, the last 0 P0 / 0 P1.
- Load proof on e7c321d6 (same patch as the follow-up): the six Muse test binaries (lib `muse::` filter plus
  every muse_native_* suite) ran 50 times each with RUST_TEST_THREADS=4 and 16 busy loops on 16 cores, load
  average 13-22 -> failures=0.

## Open Gaps
- #5177 (Node Exit EH-1) turned the native driver on by default (`GOAT2_MUSE_NATIVE=0` falls back to the helper).
  Still open: live verification against a signed-in Muse CLI, then delete the helper's Muse engine
  (`apps/engine-helper/src/engines/muse/`) and `packages/v1/provider-muse/` consumers.
- P3: on Windows the attachment reader opens with FILE_FLAG_OPEN_REPARSE_POINT and checks the handle (no follow of the
  final component); the helper's extra realpath/identity comparison also caught a directory junction swapped in an
  intermediate folder of the data dir. Port it if that threat matters.
- P3: version-check stderr is a bounded tail (the TS failed the check above 64 KiB of stderr).


