# Tool admission gate, half-open command reconciliation, durable limit hold queue

## Goal
Streamed tool calls run only after their complete arguments arrive and validate. When a stream
drops, crashes or is cancelled, every unfinished tool call or command is classified as safe to
retry (proven not executed) or not safe (may have executed). Turns held by a provider usage or
rate limit survive a host restart and resume when the limit resets, or are dropped when the user
stops or clears the thread.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `ab4dc06082` (2026-12-13); rebased onto `d09f17f910` before the PR opened.
- Observed: no streaming tool-call assembler, pending-command registry or durable limit hold queue
  existed in `crates/` (`rg` for the type names returned nothing).
- Observed: `crates/goat2-host-engines/src/engine/mod.rs` glob re-exports `goat2_engine_api::*`,
  so the new types stay inside their modules and are not re-exported at the crate root.

## Decisions
- Pure-logic modules first, no host wiring in this slice: `crates/goat2-host-core/src/` gets 0 lines
  (lane rule). Wiring is the next slice.
- Triage is exactly two states. `NotExecuted` only when the call never reached `input_end` with no
  contrary journal evidence, or the journal proves it was not dispatched. Every other combination
  (dispatched, journal unavailable, record missing after admission) is `UnknownExecutionState`.
- Settled tool-call ids and settled command ids both live in a bounded FIFO replay window. A
  fail-closed cap made a long-lived registry refuse every new command after 16,384 settlements
  (found on resume, RED test then fix). The assembler's window survives `reset()`, which refuses
  while any call is unsettled: review found that clearing it let a dispatched call replayed after
  interrupt + reset run twice (RED test then fix). A new turn whose ids may restart gets a new
  assembler.
- A user cancel is never auto-retryable, even when the call is proven not executed.
  `ToolInterruptState::is_proven_not_executed` is the state-only check; `can_auto_retry` lives on
  `ToolInterruptTriage` and `CommandSettlement`, which also see the reason.
- Journal failure reasons are redacted where they enter reports and settlements (they can carry
  tool error text). Call ids, tool names and command ids are capped at 1024 bytes.
- `ToolInputSchema` is an admission check (object root, root `required`, top-level property
  `type`), not a full JSON Schema validator. A review asked to reject every keyword it does not
  enforce; declined because real tool schemas nearly always carry `additionalProperties`, `items`,
  `enum` or nested objects, so callers would fall back to `any_object()` and check less. The tool
  host keeps full validation.
- The hold queue is its own WAL SQLite file (`limit_auto_resume.sqlite`, `synchronous=FULL`), one
  hold per thread, with lease-fenced claim/ack/nack so a crashed worker's hold becomes due again.
  Size caps are checked first. `reason` is redacted before disk; `payload_json` is validated and
  kept byte for byte. Review found that key-name credential redaction rewrote `max_tokens` and
  session ids in the turn to resume (RED test then fix); the thread history already keeps the
  turn verbatim, and the docs keep credentials out of the payload.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_c4-tool-admission-hold-queue` | C4 lane | engine-api assembler + registry, thread-store hold queue | see PR (2026-12-13) |

## Verification Proofs
On the branch tip over `d09f17f910`:
- `cargo test -p goat2-engine-api -p goat2-thread-store --locked --no-fail-fast` -> exit 0, 60 test
  binaries ok.
- New suites: `tool_assembler` 6/6, `pending_command_registry` 7/7, `limit_auto_resume` 6/6.
- RED then GREEN: `long_lived_registry_keeps_accepting_commands_after_many_settlements` ("total
  seen command capacity (4) exceeded"), `dispatched_call_replayed_after_interrupt_and_reset_is_refused`
  (replay admitted), `hold_payload_round_trips_byte_for_byte` (payload fields replaced),
  `journal_failure_reasons_are_redacted_in_reports_settlements_and_debug` (bearer token in
  `Debug`), `oversized_command_ids_are_refused` and the id-cap checks in the assembler suite.
- One unrelated flake under load: `loopback_callback::tests::owned_delivery_follows_same_port_redirect_and_rechecks_ownership`
  failed once with `OwnerVerificationFailed` while a review build shared the machine; 5/5 alone and
  green in the next full run. The file is untouched here.
- `cargo clippy -p goat2-engine-api -p goat2-thread-store --all-targets --locked -- -D warnings` -> ok.
- `cargo fmt --all --check` -> ok. `check-layers.py` -> 63 crates, 0 violations.
  `check-discipline.ts origin/goat2` -> 0 findings.
- `check-ratchets.ts` -> exit 0. (Over `ab4dc06082` it failed only `host-core-src-lines` +2 from the
  base; #5846 fixed that. This branch changes no file under `crates/goat2-host-core`.)
- NOT RUN: workspace-wide `cargo check` of reverse dependents (PR Fast Rust check covers it),
  Windows and Linux runs, opt-in `ci:rust-test` (left to the coordinator; lane told to open with 0
  `ci:*` labels).

## Open Gaps
1. Host wiring: feed engine `input_delta`/`input_end` frames through the assembler, keep a
   registry per engine connection, persist its snapshot, and drive the hold queue from the
   host's limit handling and thread stop/clear.
2. Review P2s for the wiring slice: an epoch allocator that stays increasing across restart, the
   replay window in the registry snapshot, `confirm_lease` and request-id dedupe for
   at-least-once resume, journal lookups outside the registry lock, and schema keywords beyond
   `type`/`required`/`properties` (left to the tool host today).
