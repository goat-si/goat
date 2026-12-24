# Coordinator MCP ergonomics: launch arguments, compact fleet reads, batch status, overload alert

Branch base: `origin/goat2` `b0c18a7b07`. Class: C4 (public MCP tool schemas), all changes additive.
Reported from a live run with eight lanes over 15 or more hosts.

## Goal

A coordinator agent can launch a thread without a failed first call, read the whole fleet in a few KB, check all its
lanes in one call, and is told once when a machine it depends on becomes critically overloaded.

## Baseline

- `goat_call` lists at most three optional arguments per common path (`crates/goat2-host-mcp/src/mcp/listing.rs:85`,
  `compact_signature` in `handlers.rs:6`), so `thread.launch` never shows `modelSelection`, `runtimeMode`,
  `workspaceStrategy` or `message`.
- `BotSessionCapabilities` (`crates/goat2-contracts/src/bot.rs:22`) needs all six booleans. It has no
  `deny_unknown_fields`, so an unknown key inside `capabilities` is ignored today although the listed schema forbids it.
- `modelSelection.options` takes only the array form. `task.create` and `thread.set_model` already take a map too.
- `host.status` and `provider.list` have no short form. The size budget of `host.status`
  (`crates/goat2-host-ports/src/mcp/host_status_budget.rs`) only cuts what passes the caller's cap.
- `thread.status` takes one thread.
- Host pressure is computed in `crates/goat2-host-kit/src/pressure/state.rs`, published by `Host::publish_pressure`
  (`crates/goat2-host-core/src/core/host_pressure.rs`) and carried to peers in their host status. It holds new runs and
  is logged, but no running agent hears about it.

## Plan

As corrected after the audit below.

1. Launch arguments
   - `listing.rs`: a small table (`PINNED_OPTIONALS`) names the optional arguments some common paths show.
     `thread.launch` shows `host`, `projectId`, `modelSelection`, `runtimeMode`, `workspaceStrategy`, `message`.
     `host.status` shows `host`, `placement`, `compact`. `provider.list` shows all four. Other paths keep the first
     three. The 1500 UTF-16 budget test stays as it is.
   - `crates/goat2-host-api/src/api/mcp_call_args.rs`: a decoder for `capabilities` of `thread.launch` and `task.create`
     (`thread_group.spawn` decodes the same type). A missing key is false, an unknown key and a value that is not a
     boolean are refused, null keeps meaning "absent". The stored and wire type `BotSessionCapabilities` stays strict, and
     so do `thread.start` and `thread.fork`. Everything after decoding (fingerprint, ceiling, intersection, remote session
     rules) is unchanged.
   - An unknown key inside `capabilities` was ignored before, against the listed schema. It is now refused. So is an
     array of six booleans, which the derived decoder happened to accept. No other input that used to pass is refused. It is
     intended: with omitted keys read as false, a misspelled key would otherwise drop a capability without a word.
   - `modelSelection.options` also takes `{reasoningEffort: "high"}`. It decodes through `ThreadStartMcpOptions` (blank and
     repeated ids refused) into the same list. The array path is untouched.
2. `compact: true`
   - `host.status` (`crates/goat2-host-ports/src/mcp/host_status_compact.rs`): `host`, `name`, `reachability`,
     `loadPerCore`, `memAvailableGb`, `freeGb`, and `pressure`, `drain`, `compatibility`, `running`, `waiting`, `needsYou` where they are not
     ok, active, compatible or zero. `pressure: "unknown"` and `countsUnknown` mark what a host did not report, `lastKnown` marks old
     numbers. The host status contract has no GPU data and only load per core, so `gpus` and `load1m` are not returned.
     With placement the ranking keeps its recommendation and top five. The size budget reads the short records too.
   - `provider.list` (`mcp_ops/provider_list_compact.rs`): one record per usable provider instance with `hosts`, `models`
     (ids that share effort options together), `moreModels` and `closedOn`. Hosts share a record only when it is the same
     for each. `hosts: ["*"]` is every entry of `answeredHosts`, `errors` names the hosts that failed, `notReady` maps the
     other instances to their hosts. It is built from the finished rows, which are already redacted and masked. The rows of
     other machines name their models only for the compact form.
   - Without `compact` both answers are what they were.
3. `thread.status` with `threadIds`
   - 1 to 50 items, each an id or `{threadId, host}`. `host` at the top is the default for items without one. Exactly one of
     `threadId` and `threadIds`.
   - `crates/goat2-host-mcp/src/mcp/status_batch.rs`, called from `Service::execute`, runs each distinct item as a complete
     single call: dispatch, authorization in `McpHost::thread_status`, private-content mark for the rows that were read.
     Each named machine is read on its own, eight threads at a time, 15 s per thread and 45 s in total, and its first thread
     without an answer ends the reads there. Its circuit breaker hears one outcome per batch. Rows read by then are kept.
   - Answer: `{returned, failed, threads}` in request order. A refused or missing thread is
     `{threadId, host?, error: {code, reason, message, retryable}}` and carries nothing else.
4. Overload alert
   - `crates/goat2-fleet/src/overload_alert.rs`: pure policy. A machine must stay critical for 10 s. A coordinator hears once
     per critical stretch of a machine, and not again about it within 15 minutes, however often the level flaps.
   - `crates/goat2-host-mcp-dispatch/src/overload_alerts.rs`: the loop. It wakes on a pressure reading of this machine and every
     10 s, and does nothing further while no machine is critical. A coordinator is a local thread with a running turn and at
     least one active child: a local child or launch that runs or is queued, or a remote dispatch whose machine shows it
     running live or whose result is still owed. Remote pressure counts only from a machine that is online with a reading
     that is not marked `cached`.
   - Delivery: `Msg::BoardWake` with `urgent`, sent only while the actor would steer it into the running turn (engine steers, turn
     acknowledged, not stopping, no hold, no open question, no queued follow-up). Otherwise it is tried again on the next pass.
     An idle thread is never woken, since a new run would add load to a machine that is already full.
   - The thread's actor refuses an alert it cannot steer (`thread_rules::steers_or_drops`), so a turn that ends between the
     check and the delivery is not followed by a new run.
   - The text carries the board wake prefix. It names the machine by its id, with its name when that is one plain word, and the
     signals as fixed words. It never carries another machine's reason text.
   - Started by one line in `crates/goat2-host/src/server.rs`. `goat2-host-core` gains the three-line refusal in
     `actor/board_wake.rs`, and `NewInput::system` becomes public.

## Audit

Claude Opus 5.6 (high), read-only, 2026-12-24: NO-GO with two P1 and six P2, all taken into the plan above.

- P1: a board wake that cannot steer is queued and starts a run, and bots always queue. Now steer-only, bots excluded.
- P1: `allHosts` rows of other machines carry no models. The compact form asks for them. Differing hosts get their own record.
- P2: per-item circuit breaker, no private mark for refused rows, what counts as an active remote child, stale "online"
  readings, `lastKnown` and the size budget for short records, a definition of "usable".

## Code review

Claude Opus 5.6 (high), read-only, 2026-12-24, on the first commit: GO with no P0 or P1. Its five P2 were fixed all the same:
reads per machine so a silent one cannot starve the others, one breaker outcome per batch, the refusal in the actor, queued
remote children counted, and `compatibility` in the compact host status. Of the P3: no second alert after a slow delivery, no
names with spaces in the alert, and a machine asked for by `host` named by its id.

## Known limits

- An alert the engine itself declines after the host sent it goes back to the thread's queue, as every declined steer does, and
  can then start a run once the turn ends.
- Bots, and threads on engines that do not steer (Antigravity, Cursor), get no alert.
- An unlinked machine is probed only while someone looks at the fleet, so its overload can go unnoticed until then.
- The audit log of remote MCP calls records a single `threadId` only, so a batch logs no target.
- The `prompt-budget` ratchet counts the path names of the common paths and not their arguments, so it does not show the
  longer `thread.launch` line.

## Tests

- Partial, empty, unknown-key, non-boolean and null `capabilities`; all 729 ways to write or omit the six keys decode to what was written;
  a launch by a restricted caller with a partial object gains nothing.
- Options as map equal options as list; blank ids and wrong value types refused.
- Signature of `goat_call` and its budget.
- Compact sizes with 20 hosts, default answers unchanged, no account or credential fields in the compact provider list.
- Batch status: bounds, both forms at once, order, duplicates, per-thread refusal without content, a caller without history rights.
- Alert policy: hold time, one per stretch, flapping, cooldown, recovery, idle coordinator; and one test on a whole host.

## Status

Done 2026-12-24 on a 4-core Linux host with two build jobs.

- `cargo test --lib`: goat2-host-api 48, goat2-fleet 127, goat2-host-ports 642, goat2-host-mcp 394, goat2-host-mcp-dispatch 736
  (1 ignored), goat2-host-core 39 (filters `instructions`, `board_wake`, `capabilities`). goat2-host-mcp-catalog 42.
- goat2-host integration tests: core_behaviour 390, remote_dispatch_pen2 146, pen_links_two_hosts 62, board_actor_wake 35,
  mcp_client_tokens 13, live_action_bridge 10, mcp_provider 3. goat2-contracts bot_session_capabilities 3.
- `cargo clippy --all-targets -- -D warnings` on the seven changed crates below goat2-host, and on goat2-host with its lib and
  the mcp_provider test. `cargo fmt --check`, `check-ratchets`, `check-discipline` and `check:parity` pass.
- Sizes for 20 hosts of test data: `host.status` 106,087 B to 3,405 B, `provider.list` 256,496 B to 1,949 B. `thread.status`
  for 50 threads: 25,912 B.
- Seen failing first: the capability and options decoding (`missing field personalMemory`) and `threadIds` (`unknown field`).
- Three existing tests asserted what the request changes (an options map is refused, thread.status has one argument form) and
  were updated: `shapes.rs`, `mcp_client_tokens.rs` and the registry tests of goat2-host-mcp.
- NOT RUN: a live fleet of real machines, a real engine, macOS and Windows, `cargo test --workspace`, the opt-in CI jobs.
