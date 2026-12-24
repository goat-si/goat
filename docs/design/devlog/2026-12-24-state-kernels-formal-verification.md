# State kernels and formal verification

## Goal
The rules that decide five safety-critical questions live in one small crate that cannot do IO, and its safety
rules are checked three ways: a bounded or inductive proof on the Rust code (Kani), a model of the protocol (TLA+), and a recorded trace of the
Rust code replayed against that model. A pull request that breaks a rule fails `.github/workflows/formal-verify.yml`.

Work item: `P1-09` in [P1.md](../../prd/2026-12-25-roadmap/P1.md). Class C3.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `9c546995834` (2026-12-24).

- Observed: no `formal/` folder, no `cfg(kani)`, no TLA+ file and no `formal-verify.yml`.
- Read in code, the production rule each kernel restates:

| Kernel | Production source at the baseline |
|---|---|
| `pen_liveness_preimage` | `crates/goat2-pen-net/src/liveness.rs` (`LivenessClock`), `crates/goat2-pen-relay/src/policy/route_auth.rs` (token grammar, stage 1), `crates/goat2-pen-relay/src/room/forward.rs` (`authenticate`, stage 2) |
| `hub_lease` | `crates/goat2-control/src/state/pool_brain.rs` (`pool_brain_acquire`, `pool_brain_check`, `pool_primary_set`, `brain_term_grace`) |
| `worktree_path_guard` | `crates/goat2-host-worktree/src/worktree/symlinks.rs` (`validate_relative_path`), `directory.rs` (`is_managed_worktree_path`, `is_managed_worktree_location`) |
| `ws_z1_codec` | `crates/goat2-host-ws/src/ws/client_compression.rs` (`parse_header`, `write_envelope`, `decode_zstd_bounded`, `encode_checked_outbound`) |
| `replay_ring` | `crates/goat2-host-ws/src/ws/fanout.rs` (`Ring`), `replay.rs` (`replay_once`, the cursor checks) |

## Plan

Loop: satisfy a written spec. Trigger: lane W2-L3. Stop: every acceptance row below is green, the code review has no P0 or P1,
and the branch is delivered. Escalate only for a change outside the scope list. Outcomes: done, or blocked with the reason.

### Scope
In:
- `Cargo.toml` (one `[workspace.dependencies]` line) and `Cargo.lock` (one package entry).
- `crates/goat2-state-kernels/` (new).
- `formal/` (new): `formal/tla/` specs, `formal/traces/` recorded traces, `formal/README.md`.
- `scripts/check-formal-traces.ts`, the TLC runner (`scripts/check-formal-models.ts`), a Kani result check (`scripts/check-kani-results.ts`), the trace rules in `scripts/formal-traces/` and its test (path named by P1-09).
- `.github/workflows/formal-verify.yml` (new) and this entry.

Out: every existing crate. `crates/goat2-host-core/src` changes by 0 lines. P1-09 also asks that production crates call the
kernels. This lane may not touch those crates, so that step stays open and is listed under Open Gaps.

### Crate
`#![no_std]`, `#![forbid(unsafe_code)]`, no dependencies, layer 0. Without `std` and `alloc` the crate has no way to open a
file, a socket or a clock. Time, tokens and digests come in as arguments. No `unwrap`, `expect`, unchecked arithmetic on
caller values or panicking index.

| Module | API | Rules proven |
|---|---|---|
| `pen_liveness_preimage` | `LivenessClock::{new, on_probe_sent, on_pong, tick}` (u64 nanoseconds), `valid_route_token`, `admit_upgrade` (the caller passes the constant-time comparison), `UplinkSlot::{authenticate, release}` | A stalled tick never says dead and adds nothing. Dead needs an anchored probe and the full timeout. Until dead, the count stays below timeout + stall. Repeated probes keep the anchor. A bound uplink is replaced only by its own commitment. |
| `hub_lease` | `HubLease<M>::{acquire, check, term_grace, set_primary}` with an injected clock and fence | Fence and sequence only grow. No grant to another machine while the lease is live, or before a full wait that was timed against this very fence. Renewal keeps the fence and never shortens the expiry. Handing back stops renewal. A live check implies holder, fence and margin. The time left never exceeds the takeover wait. The clock never goes back. |
| `worktree_path_guard` | `check_relative`, `check_relative_bytes`, `classify_segment`, `managed_location` | An accepted path has no parent, `.git`, absolute, home, drive, backslash or NUL part, so it stays under its root. A managed location is exactly root + 2 names, compared by whole segment, and the root is not `/`. |
| `ws_z1_codec` | `encode_header`, `parse_header`, `DecodeBudget::{read_limit, accept, finish}`, `outbound_tag` | Encode then parse gives the same header and payload. No input panics. The declared size is within both caps. Decoded output never passes the declared size and finishes only at exactly that size. A frame that may not be compressed never gets a compressed tag. |
| `replay_ring` | `ReplayRing<T, N>::{new, push, resume, begin_epoch}` | At most N entries and the byte cap. Indexes stay in range across wraparound. A resume returns every event after the cursor in order, or a reset reason. It never skips silently. A push that is not the next sequence is refused. |

Deliberate differences from production, each safer than the original:
1. `hub_lease`: the lease keeps its own `takeover_wait`. It grows with a longer renewal, also when the holder takes its own lapsed lease
   back, and starts again only on a grant to another machine. Production waits the last asked time.
2. `hub_lease`: a reported wait names the fence it was timed against and counts only for that fence. Production takes a bare number.
3. `hub_lease`: a fence that does not grow and a used-up sequence are refused. Production saturates the sequence.
4. `worktree_path_guard`: a segment whose part before `:` is empty or only dots and spaces (`".. "`, `"..:x"`) and a drive prefix in any
   segment (`./C:/x`) are refused, because Windows reads them as something else.
5. `ws_z1_codec`: `encode_header` applies the 8 MiB cap. Production checks it in the caller.
6. `replay_ring` is a new design. `Ring` in `fanout.rs` is a cache of serialized frames without cursors, and `replay.rs` reads the log. The kernel
   joins the two bounds with the cursor rules. An event too large to keep clears the ring, so an older cursor gets a reset.

Duties that stay with the caller: a monotonic clock that does not go back, resolving symlinks before `managed_location`, trimming (done by
`check_relative`, not by `check_relative_bytes`), the constant-time comparison, and the automatic-mode owner check
(`pool_brain.rs:355-360`).

### Proofs
`#[cfg(kani)]` child modules in `crates/goat2-state-kernels/src/proofs/`. Lease, liveness, codec budget and ring proofs start from
**any** state that satisfies the kernel's well-formedness rule and take one arbitrary step, so they hold for runs of any
length. The ring uses N = 3. Path proofs cover every byte string up to a stated length. Each harness has `kani::cover!` lines for
its interesting branches, and `scripts/check-kani-results.ts` fails the run when a cover is not satisfied, because Kani itself does not. No panic and no overflow come from Kani's
default checks in every harness.

### Models
Five specs in `formal/tla/`: `PenLivenessPreimage`, `HubLease`, `WorktreePathGuard`, `WsZ1Codec`, `ReplayRing`, each with a `.cfg` and a
small constant set. `HubLease` also models real time apart from the record clock, lets that clock jump ahead, and checks that two
machines never both hold an unexpired confirmation, with lost answers and stale timers. That property spans machines, so Kani on one kernel cannot see it.

### Traces
- `crates/goat2-state-kernels/examples/emit_traces/` runs fixed scenarios through the real kernels and writes one NDJSON file per
  kernel, with every number at most 2^31 - 1 because TLC integers are 32-bit: `{"kernel","step","action","args","out","post"}`. No clock, randomness or map order is involved.
- `formal/traces/positive/*.ndjson` are committed. A Rust test regenerates them and compares bytes.
- `scripts/check-formal-traces.ts` is a second implementation of the rules in TypeScript. For each line it checks the named
  invariants, then compares `out` and `post` with its own step. It exits 1 and prints file, line and invariant on the first
  violation, and 2 on an unreadable or empty trace.
- `formal/traces/negative/*.ndjson`: five traces, one per kernel, each differing from its positive trace in one line. The test pins the
  file, line and invariant of each, and that the other lines are unchanged:

| Kernel | False line | Invariant |
|---|---|---|
| pen | an uplink with the wrong commitment replaces the bound one | `NoEvictionWithoutPreimage` |
| hub | another machine is granted a live lease | `NoGrantWhileLive` |
| path | a path with `..` is accepted | `NoTraversal` |
| z1 | output past the declared size is accepted | `OutputWithinDeclared` |
| ring | a cursor older than the ring resumes | `NoSilentGap` |

- `formal/tla/*Trace.tla` replays the same files in TLC: the checker writes the trace as a TLA+ module, and each line must be a step the
  spec allows with the same result. A finished trace stays in its last state. A trace that does not fit must end with
  TLC's deadlock code 11 right before the mutated line, so a broken setup cannot pass for a detected mutation.

### Workflow
`formal-verify.yml`: pull requests that touch the crate, `formal/`, the scripts or the workflow (not `Cargo.lock`: the crate has no
dependencies), with the draft and Dependabot conditions of `wire-budget.yml`, a weekly schedule and manual runs. `contents: read`, hosted runners,
actions pinned by SHA, the TLC file and the Kani bundle pinned by version and SHA-256 (`kani-verifier` by version and lockfile; the
toolchain its setup adds has no checksum here). Jobs: `traces` (crate tests, checker tests, positive traces exit 0, each
negative trace exits 1 with its file, line and invariant), `tla` (models, positive and negative replay), `kani` (all harnesses). It is not in `ci.yml`, so
it is no release gate. Bypass: a maintainer can merge with it red, or change a rule and its spec together. Final layer: review.

### Order
1. Tests for the five modules and the trace fixtures, seen failing. 2. Kernels. 3. Proofs. 4. Emitter and positive traces.
5. Checker and negative traces. 6. Specs and replay. 7. Workflow. 8. Checks, review, delivery.

### Acceptance
| Check | Command | Reads the change through |
|---|---|---|
| Unit and fixture tests | `cargo test -p goat2-state-kernels -- --test-threads=2` | the crate |
| Lint | `cargo clippy -p goat2-state-kernels --all-targets -- -D warnings`, `cargo fmt --check -p goat2-state-kernels` | the crate |
| Proofs | `cargo kani -p goat2-state-kernels` (0.69.0) | `src/proofs/` |
| Models and replay | `node scripts/check-formal-models.ts <tla2tools.jar>` (1.7.4) | `formal/tla`, `formal/traces` |
| Checker | `node --test scripts/check-formal-traces.test.ts` | `formal/traces` |
| Workflow | `actionlint` 1.7.11, `python3 scripts/check-workflow-pins.py`, `node --test scripts/check-ci-cache-policy.test.ts` | `.github/workflows/*` |
| Repository gates | `pnpm check:ratchets`, `pnpm check:parity`, `node scripts/check-discipline.ts`, `python3 scripts/check-layers.py --manifests`, `python3 scripts/ci-select-rust-crates.test.py`, `python3 scripts/ci-rust-tests.test.py` | manifests and diff |
| The proofs can fail | One deliberate defect per kernel makes a harness fail, then is reverted | recorded below |

### Audit
Independent audit by Opus 5.6 (high), 2026-12-24: GO-WITH-FIXES, 3 blockers, all accepted and folded in above.
- P1: `ttl = max(asked, time left)` still let two machines hold confirmations after a clock jump. Now `takeover_wait` (difference 1).
- P1: a bare wait could be counted for a later lease. Now bound to the fence (difference 2).
- P1: nanosecond traces overflow TLC, and any non-zero exit would have looked like a detected mutation. Now small values and exit code 11.
- P2 and P3: all accepted. On running Kani on a lane machine: this lane unpacked the published bundle and its toolchain archives into its
  scratch folder and checked their SHA-256. It ran no `rustup` and no `cargo install`, so no shared toolchain changed.
The main agent judged the round a near-pass and went on to Build. The repair of the first two blockers is checked by TLC, not by argument.

## Decisions
- (owner) The lane adds a crate and touches no other one. So the kernels are written from the production rules, and production does not
  call them yet.
- (lane) `no_std` without `alloc` instead of a rule in review: the compiler refuses IO.
- (lane) Kani proves one arbitrary step from any well-formed state, and that every step keeps the state well-formed. That covers runs of
  any length, where a fixed number of steps would not.
- (lane) The managed-location rule is generic over a sequence of names. Proving it on raw bytes did not finish in 9 minutes. Split
  into one scanner step and the name rule, both finish in under a minute and cover longer paths.
- (lane) The checker is TypeScript and written from the rules, so one mistake in the Rust code is not repeated in the check.
- (lane) TLC 1.7.4, because its release file has not changed since August 2024. The 1.8.0 file was replaced the day this lane ran.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w2-l3-state-kernels` | W2-L3 | all of the above | see the pull request |

## Verification Proofs
Before: 0 Kani harnesses, 0 TLA+ models, 0 traces. After: 25 harnesses with 52 cover lines, 5 models, 5 positive traces (127 lines) and
5 negative ones. All observed on 2026-12-24 on a 4-core Linux machine.

- Tests first: the five test files failed to build against the empty crate, and the fixture test failed without committed traces.
- `cargo test -p goat2-state-kernels`: 31 passed. Clippy with `-D warnings` and the format check: clean.
- `cargo kani` 0.69.0 with 2 jobs: 25 verified, 0 failures, 52 of 52 cover lines, 4 min 58 s. Slowest harness 226 s.
- `check-formal-traces.test.ts`: 10 passed. One test changes every answer and every state field of every line, one at a time, and each
  change is caught at its line.
- `check-formal-models.ts` with TLC 1.7.4: all 15 checks pass in 3 min 42 s beside the Kani run. Distinct states:
  PenLivenessPreimage 23,296, HubLease 1,835,058, WorktreePathGuard 18,795, WsZ1Codec 7,370, ReplayRing 19,809. HubLease with
  `MaxClock = 7` also passed (3,227,068 states).
- The proofs can fail. Eleven defects, each put into a copy of the crate, and each refuted by the expected harness: a wall-clock jump that is no
  pause, a shorter renewal that shortens the wait, a wait not tied to a fence, a part of dots and spaces taken as a name, unlimited
  output, a cursor one event too old, an index that does not wrap, `.git:x` accepted, `git~1` accepted, no hand-back reserve, a refused end
  that is not final. The last four slipped through before the code review.
- The lease model can fail. With each rule below, TLC finds two machines that both hold a confirmation:

| Changed rule | Steps |
|---|---|
| the wait is the last asked time (production today) | 9 |
| the wait is `max(asked, time left)` (first plan) | 10 |
| the wait is a bare number (production today) | 7 |

- `actionlint` 1.7.11 with ShellCheck 0.11.0: clean. Workflow pins and the cache policy test: pass.
- `check:ratchets`, `check:parity`, `check-discipline`, `check-layers`, the unwired seams audit, oxlint on the new scripts, and both Rust CI selector
  tests: exit 0. `scripts/ratchets.json` is unchanged and `crates/goat2-host-core/src` has 0 changed lines.

NOT RUN: the workflow itself on GitHub, any `ci:*` job, macOS and Windows, the whole workspace build.
`scripts/disk-preflight.sh` exits 1 on this machine (no kache, no libssl-dev). The owner allowed scoped builds.

## Code review
Independent review by Opus 5.6 (high) of `d04f56cf17`, 2026-12-24: PASS, 0 P0, 0 P1, 5 P2, 3 P3. All eight are fixed:
- `DecodeBudget::finish` did not make a refusal final, and the trace writer hid it. Now it does, and the trace has the step.
- The path proof missed two `.git` spellings, and the lease proof missed the hand-back reserve. Both assert them now.
- A positive replay could pass without a single line replayed. Now TLC must find one state per line.
- A model could lose an invariant unnoticed. The test now pins the full list of each model.
- An unknown model name passed. Now it exits 2. Three comments or devlog lines claimed too much and are corrected.

## Open Gaps
1. Production does not call the kernels (P1-09 asks for it). Next: one change per crate that swaps the rule in and keeps its tests, starting
   with `goat2-control` and `goat2-host-ws`.
2. The lease rules in `pool_brain.rs` allow the two overlaps in the table above, in the model. They need a record clock that jumps ahead, and
   either a shorter renewal (15 s after 120 s) or a lost answer and a lagging replica. `permit_of` caps a new permit at the last asked time, but not one
   given earlier. Not reproduced against the running production code. Next: carry `takeover_wait` and the fence of the wait in the
   record, which needs a new entry format.
3. A worktree path with a part of only dots and spaces, or `./C:/x`, passes `validate_relative_path` today. Inferred from the code, not
   tried on Windows.
4. Path proofs cover up to 6 bytes. Longer paths rest on the per-part rule, the unit tests and the model.
