# Host CPU livelock: Auto-Hub attachment export, Hub timer claim retries and peer sync storms

## Goal

A live macOS Hub host on `origin/goat2` burned 22-66% CPU for hours. Hub replication was retried in
a tight loop because one historical attachment could not be exported. Done means:

- a chat attachment that cannot travel (secret-like content, over the single-blob limit, or over the
  archive's attachment budget) is left out of the Hub copy instead of failing every Hub snapshot;
- a Hub export or replication that keeps failing for any reason backs off exponentially instead of
  re-reading and hashing the archive every 0.25-2.25 s;
- the scheduler stops calling the Hub timer claim every 5 s while the Hub keeps refusing it;
- outbound memory sync stops dialing a peer that keeps failing until it reconnects, and Raft
  replication to an unreachable peer backs off exponentially.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `82d50d2e69` (2026-12-21). Branch
`fix/host-cpu-autohub-attachment-livelock-and-peer-backoff`.

Reported (task brief, live `host.jsonl` and a CPU sample of a macOS Hub host): `Hub timer claim failed
{phase: admission, err: Hub copy in progress}` every 5 s, `{phase: seal, err: nonportable or excessive
attachment}`, `bridge inbound handler failed; skipping ack`, 221 heartbeat failures, 117
`Unreachable node` and 19 `outbound memory sync failed` lines in about 2 minutes.

Inferred from code at `82d50d2e69`:

1. `crates/goat2-host-bot/src/bot/auto_hub/archive.rs:110-129` `add_blob` fails the whole export when one
   blob is over `MAX_BLOB` (32 MiB), when the redacted lossy text of its bytes differs from the
   original, or when all hex-encoded blobs pass `MAX_BYTES` (128 MiB). Callers:
   `archive/history.rs:244-251` (every chat attachment), `archive.rs:188` (avatar),
   `archive/boards.rs:192` (board uploads).
2. The coordinator loop `auto_hub.rs` (`start`) retries a failed `tick` after 250 ms x 2^min(n,3) plus
   jitter, so at most about 2.25 s. `transfer::tick` -> `flush_pending(background)` -> `replicate` ->
   `seal_once` -> `replication::snapshot` either exports the whole archive again (`archive::capture`:
   every history page, every attachment read, SHA-256, hex and redaction) or reloads the sealed OUT body
   from the spool and hashes it (`snapshot`, `m.body_hash == hash(&body)`). That matches the sampled
   `read`/`memmove`/SHA-256/redaction stacks.
3. `crates/goat2-host-scheduler/src/runner/dispatch.rs:38-158`: a due bot timer that the Hub cannot seal is
   released as due again (`release_claimed_tasks`, `goat2-host-ports/src/scheduled_tasks/store.rs:923`)
   and the ticker retries after at most `MAX_TICK_SLEEP` (5 s, `guards.rs:14`), each time holding
   `gates.copying` and running a full Hub claim.
4. `crates/goat2-host-mesh/src/pen_links/usage.rs:325-565`: every local memory write (debounced 250 ms,
   `memory/sync.rs`) dials every bound peer that Pen reports online, with no memory of the last failure.
5. `crates/goat2-control/src/transport/network.rs`: no `backoff()`, so openraft 0.10.1 uses its constant
   200 ms replication backoff (`Config::backoff` default) after an `Unreachable`. The
   `HeartbeatWorker ... failed to send a heartbeat` warning is logged inside openraft
   (`core/heartbeat/worker.rs:148`) on every heartbeat interval.

## Plan

| # | Change | Files | Proof |
|---|---|---|---|
| A | Two-pass attachment capture. History capture records each attachment's original blob reference behind a placeholder. After every other part of the manifest is built, attachments are attached newest first while they fit the space left under `MAX_BYTES`. An attachment that is over `MAX_BLOB`, fails the redaction check, or does not fit is removed from its message; the message itself still travels. An avatar that cannot travel is dropped from the exported profile. Board uploads keep failing closed: the receiver requires every upload named by the hashed journal (`boards.rs` `validate`), so leaving one out needs a receiver contract change. | `archive.rs`, `archive/history.rs`, new `archive/attach.rs` | New tests: a secret-bearing attachment, an over-budget set and a binary attachment export, stage and activate; the secret never appears in the manifest; existing archive tests. |
| B | Export failure backoff: `snapshot` remembers a failed export per data folder and fails fast with the same reason until a retry time (1 s doubling to 60 s, reset on success). A cheap check of the roster's conversations (active run, pending machine-local approval) runs first and does not count, so a running bot turn does not push the backoff up. | `transfer.rs` (`Gates`), `transfer/replication.rs`, new `transfer/retry.rs` | Unit tests of the retry schedule; a test that a failing export is not repeated inside the backoff window and runs again after it. |
| C | Background replication backoff: `transfer::tick` skips `flush_pending(background)` after a failure until its retry time (same schedule), keyed by Hub revision, pending operation and online members, so a revision change or a peer coming back retries at once. Lock contention (`Hub copy in progress`, `Hub writes still active`) does not count. | `transfer.rs` | Unit test of the key and contention rules; existing `auto_hub` tests. |
| D | Scheduler Hub claim backoff: after a failed Hub timer claim (admission or seal), the ticker leaves bot timers due without calling the Hub until 15 s, 30 s, then 60 s (capped) have passed; reset on a sealed claim. Unrelated timers keep firing. Only the ticker path (`claim_due`) backs off; `claim_due_with` keeps its direct behaviour. | `goat2-host-ports/src/scheduled_tasks/{guards,service}.rs`, `runner/dispatch.rs` | Test: failures at t, t+5 s, ... call the Hub only at 0, 15 s, 45 s and 105 s; a success resets; plain timers still fire inside the window. |
| E | Per-peer memory sync backoff (5 s doubling to 300 s), keyed by the member's incarnation and connection generation so a reconnect resets it at once; an offline observation clears it; an explicit Sync now for one device bypasses it. The failure warning is logged on the 1st, 2nd, 4th, ... failure, debug otherwise. | new `pen_links/memory_backoff.rs`, `pen_links/usage.rs`, `pen_links.rs` | Unit tests of the schedule and reset rules; existing memory sync tests. |
| F | Raft replication backoff: `ControlNetwork::backoff` returns 200 ms doubling up to the record's `election_min_ms` (1 s direct, 4 s relay). Heartbeats are unchanged: suppressing them could make a returning follower campaign, and openraft logs their failures itself. | `goat2-control/src/transport/network.rs`, `node.rs` | Unit test of the series; `cargo test -p goat2-control` (election and failover tests). |

Class: C4 (secret redaction policy of Hub archives, persisted Hub manifest content). Independent review
before delivery. Delivery: push the branch or, if the push is refused, a verified `git bundle`. No merge.

## Decisions

- (agent) Omit rather than redact chat attachments that fail the redaction check: redacting binary bytes
  corrupts them, and the receiver already accepts a message whose attachment list is shorter, so older
  Hubs read the new manifests.
- (agent) Newest attachments win the space: history is read newest first, so older attachments are the
  ones left out when the budget runs out.
- (agent) Board uploads stay fail-closed in this slice; the export backoff bounds their CPU cost.
- (agent) No heartbeat suppression in Raft (see F).

## Audit

Self-audit (P>A): `BlobRef` is only `path` and `size_bytes`; the receiver's `restore` re-projects each
line and `project` never looks at attachments, so a shorter attachment list is accepted by current
and older receivers alike. Board uploads cannot be left out without a receiver change (journal hash
and `Boards::validate` require every named upload). Existing tests call `claim_due_with` several times
at one instant and expect each to reach the Hub, so only the ticker path backs off. Raft heartbeat
suppression was rejected (direct timings: heartbeat 300 ms, election minimum 1 s).

Independent review: Codex `gpt-6.1-terra` at xhigh, read-only, on `26f7b37f8f`. No P0/P1. Three P2s,
all fixed in `fff32329b5`:

1. A record whose size disagrees with its blob, or a missing blob file, still failed the export.
   Now left out like any attachment that cannot travel (`archive/attach.rs` `place`, `Deferred`).
2. `archive::ready` missed channel threads. `capture` and `ready` now share `conversations`.
3. Solo adoption exports (`transfer/adoption.rs`) bypassed the export backoff. They now use their
   own `Gates::solo` backoff.

The reviewer found no GOAT 1 counterpart for these retry paths. The nearest is the filtered bot
package export in GOAT 1 `apps/server/src/channels/channelBotPackages.ts:76-131`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/host-cpu-autohub-attachment-livelock-and-peer-backoff` | host CPU livelock lane | A-F above | see the delivery report (2026-12-21); not merged |

## Verification Proofs

On `26f7b37f8f` (all six changes):

- `cargo test --locked -p goat2-host-bot -p goat2-host-scheduler -p goat2-host-ports -p goat2-host-mesh -p goat2-control`:
  exit 0. goat2-control lib 152, failover 23, hardening 3, pool 3, pool_brain 6; goat2-host-bot 441;
  goat2-host-mesh 365 (1 ignored: `pen_dial::e2e_tests` needs a built `goat2-pen`); goat2-host-ports
  554 + 1; goat2-host-scheduler 152. 0 failed.
- Regressions fail on the old behaviour (temporary revert, restored after):
  `nonportable_attachments_are_left_out_and_the_copy_still_installs` panicked at the `export` unwrap
  when `place` failed the export again; `refused_hub_timer_claims_back_off_while_plain_timers_keep_firing`
  saw the Hub asked at every 5 s tick (`[0, 5, 10, ..., 160]` vs `[0, 15, 45, 105]`).

On `fff32329b5` (review fixes, `goat2-host-bot` only):

- `cargo fmt --all -- --check`: ok.
- `cargo test --locked -p goat2-host-bot`: 441 passed, 0 failed.
- `cargo clippy --locked -p goat2-host-bot -p goat2-host-scheduler -p goat2-host-mesh -p goat2-host-ports -p goat2-control --all-targets -- -D warnings`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `node scripts/check-ratchets.ts`: every ratchet PASS or LOWERABLE; `rust-file-lines-over-1000` 134/134.

NOT RUN: a live macOS Hub host before/after CPU sample (no such host from this VM); the other-OS
post-merge host run; PR opt-in CI (`ci:rust-test`, `ci:rust-full`); `scripts/disk-preflight.sh` refused
this VM as a lane machine (no kache, no OpenSSL dev headers; disk was not the reason), and the
builds ran without kache.

## Open Gaps

1. (P2) Board uploads that cannot travel still fail the Hub copy. The export backoff now bounds
   the CPU cost. Leaving one out needs the receiver to accept a missing upload (a manifest contract
   change). Next step: a board-manifest field for left-out uploads, read by receivers first.
2. (P3) openraft logs `HeartbeatWorker ... failed to send a heartbeat` at warn level on every
   heartbeat to an unreachable peer. That line comes from inside openraft, so this slice does not
   reduce it. Next step: a rate-limiting filter for that target in the host log layer
   (`crates/goat2-host/src/logging.rs`), within the goat2-host line budget.
3. (P3) Attachments are placed newest first within each conversation, not across all
   conversations, so an early conversation in roster order can use the room first.
