# CPU spin, retry storms and three recurring test defects

## Goal
An idle host, engine or Pen node uses no CPU. A failing peer, disk or relay is retried at a bounded, growing interval. Three
defects that came back in the full CI of the last release cut are gone.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `9c546995834` (2026-12-25). Three read-only audits covered `goat2-host-ws` and `goat2-host-mcp`,
the Pen crates with `goat2-mesh`, and `goat2-host-core` with the engines. Each finding was read again in the source before it
was changed.

### Loops and idle work
| Defect | Cause at the baseline |
|---|---|
| Direct listener uses a full core when the process is out of file descriptors | `goat2-pen-net/src/direct.rs:369` accepted again at once after an error, and the socket stays readable |
| The actor of `goat2-engine-codex` uses a full core | `actor_dispatch.rs` left the deadline of a compaction in the past when another turn started, so its timer was always due |
| A pending OAuth sign-out is sent again and again | `oauth/flow.rs:1080`: when the new wait could not be saved, the file still said "due now" and the loop woke itself |
| Link to a machine that opens and drops | `goat2-mesh/src/link.rs:410` reset its backoff on every open |
| Link to a machine whose card replay is refused | Same place: a refused replay was asked for again with no wait |
| Card replays on a machine over the card cap | Each removed card asked every viewer for a full replay |
| Remote MCP tunnel | `ws_loop.rs:189` reset its backoff on every accepted connection |
| Remote thread view | `remote_thread.rs:197` reset its wait each time a stream caught up, with no jitter |
| Relay uplink | `uplink.rs:406` counted the 10 s wait for a silent relay as an uplink that lasted |
| Subscriptions of a client that stopped reading | `outgoing.rs:215` looked at the queue every 10 ms, for each subscription |
| Provider home prepared for each streamed event and status wake | `engine_steers` and `text_generation_route` called `factory_for_start`: 8 file system calls per question for an account other than the default (read in code) |
| Bursts after a stall | The relay's key file check and the panel preview timer caught up on every missed tick |

### The three recurring defects
- **`archived_child_thread_notification_cancels_subagent_and_skips_reopen`** is an ordering fault in the engine. While the
  answer to `turn/start` is awaited, frames that name a turn are held. `thread/archived` names none and was handled at once,
  so it overtook the child's start, and the child's row was never shown.
- **`warm_pool_graceful_shutdown_ends_unix_descendants_with_zero_orphans`** is a fault in the test. No race was found in the
  shutdown itself, which kills the group before it reaps the leader. The test asked `kill(pid, 0)` and then read `/proc`.
  A process reaped between the two counted as alive.
- **`support_share_double_scrubs_dynamic_secrets_paths_and_builds_verified_zip`** fails when a file's SHA-256 holds digits that
  pass the card number check.

## Decisions
All are the lane's, after two rounds of an independent plan audit (round 1: 2 P1, both taken in; round 2: pass).
- A link or stream counts as working after 30 s. Short ones are counted apart from failed dials, so a machine that comes back
  is still dialed quickly after its first drop. The wait after short links ends at 15 s, and at 3 s (plus up to a quarter) for a thread someone is viewing.
- A link that is replaced only to refill its cards goes on as the same link.
- Refills are at least 5 s apart. A thread someone opens and the first refused replay do not wait.
- `Providers::startable` answers whether an instance can start without touching its home folder. Only the steering question and
  the status route use it. Real starts, titles and generated Git text still prepare the folder, so a broken home is skipped there.
  Until such a start, the status can offer an account whose home cannot be prepared.
- The relay uplink now differs on purpose from `pen/internal/relay/uplink.go`, which counts from the dial. The code says so.
- A digest is exempt from the card rules only as a whole run of 40, 64, 96 or 128 letters and digits, hex in one letter case, with an
  a, b, c or e in it. Card systems pad with F and separate with D, so padded cards and Track 2 data are still redacted.
  The run is not exempt right after a replaced secret or at the edge of a stream buffer.
- Accepted risk: a card number inside a run that meets all of these conditions is not redacted.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/cpu-spin-elimination` | CPU spin lane | Rust host, engines, Pen, redaction | `2767247119d` (2026-12-25), code head before this entry |

## Verification Proofs
Linux, 16 cores, shared with other builds. "Before" is the new test's own count on the baseline code.

| What | Before | After |
|---|---|---|
| Archive test under load (2 cores, 6 busy loops) | 94 of 200 runs failed | 0 of 200 failed |
| Speech shutdown test under the same load | 0 of 60 failed | 0 of 60 failed |
| Old liveness check on a killed process, repeated until it was reaped | wrong in 1,838 of 4,000 trials | a reaped process counts as gone |
| SHA-256 digests redacted as cards | 314 of 200,000 | 0 of 200,000 |
| Revocation requests in 1.5 s when the new wait cannot be saved | 1,725 | 4 or fewer (test bound) |
| Requests for a finished revocation whose file cannot be removed | 32 | 2, one for each token |
| Dials in a simulated hour to a machine that opens and drops | 2,388 | 326 |
| Dials in 10 simulated minutes when every replay is refused | 6,000 | 58 |
| Replays in 35 simulated seconds of a bulk delete over the cap | 87 | 8 |
| Accept calls while accepting fails | 1,000 before the first wait (test limit) | one for each wait, 5 ms doubling to 1 s |
| Gaps between tunnel reconnects to a gateway that hangs up | 253 ms each time | steps of 250 ms to 10 s, each at least half waited |
| Four remote thread streams dropped after catching up | redialed within 1.0 s | 3.75 s or more |
| Key file reads after a 600 s stall | 301 | 2 or fewer (test bound) |
| Wakes of 30 subscriptions while a client does not read | 3,000 a second (from the 10 ms interval) | 0 in 10 simulated seconds |
| 1,000 questions whether a second account can steer | its home folder is prepared | it is not |

The speech failure itself was not reproduced on the baseline. The link to its cause rests on the faulty check above and on the CI log.

On the code head `18b66f36eea`, which has `goat2` at `15405f31be2` merged in:
- `cargo test` for the 15 changed Rust crates: 6,119 passed, 3 failed, 14 ignored. `goat2-host --test remote_thread_view`: 97 passed,
  1 failed. The same four fail on plain `15405f31be2` or with the Pen crates at the baseline:
  `headless_browser_host_tests` (2 tests), `p3c_policy_and_accounting_match_go` (one time format, with Go 1.27.4) and
  `remote_artifact_commands_and_feed_run_on_owner` (the artifact access rule of `af8497dbf9`).
- `cargo clippy --all-targets -- -D warnings` for the same crates, `cargo fmt --check`, `pnpm check:ratchets` (no cap raised, `host-core` at
  87,235 of 88,000 lines), `pnpm check:parity` and vitest for `packages/secret-redaction` (624 tests): pass.

On `2767247119d`, which only marks waits in two test files: `check-discipline` reports 0 findings, and the tests of `goat2-mesh` and the OAuth records pass.

The load runs of the two flaky tests were made before `goat2` was merged in, on the same engine and speech code.

Independent code review of `f2d8787762e`: pass, with 0 P0, 0 P1, 1 P2 and 5 P3. The P2 (refills kept a link from counting as stable) and the P3s are
fixed in `18b66f36eea` and this entry. The commits after the review were not reviewed again.

NOT RUN: macOS and Windows builds and tests, the rest of the `goat2-host` integration suite, workspace Clippy, the web, desktop and mobile suites,
a CPU profile of a running app, and the opt-in CI jobs.

## Open Gaps
Found by the audits and left out, by severity:
1. `remote_dispatch/service.rs` writes its whole ledger on each change and keeps old launches. It needs a design for replay after a crash.
2. `dev_import_status` still resolves paths for each host status wake, and the merged remote inbox is serialized once for each subscriber.
3. `goat2-engine-acp` reads child transcripts of 1 to 8 MiB again every 5 s while a background task is open. A cache by file identity would end it.
4. `inbox_feed.rs` reads again on any card change while its reads fail. `docs/PROVENANCE.md` calls this intended, so it is the owner's decision.
5. An idle MCP `subscriptions/listen` session checks its caller every 250 ms. A longer interval delays the effect of a revoked token.
6. `mcp/stdio_pool.rs` has no caller in production. The wait for a request slot has no limit, and calls waiting when the process ends do not move to the next one.
7. A digest that touches the edge of a stream buffer is still redacted. This errs on the safe side.
