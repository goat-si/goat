# human_approval/1: signed approvals and task leases (UCP P1, PR-5)

## Goal
A person's signed answer on their own device is the only thing that lets a machine run a protected action an agent asked
for. This slice delivers the wire types and the target machine's verifier. Connecting it to settings, cards and devices is
UCP PR-9.

## Baseline & Audit Evidence
Baseline 8d6554eaa59 (2026-12-29), read from code.
- `computerUseEnabled` is refused with `setting_person_only_enable` (crates/goat2-host-ports/src/control/settings.rs:1433).
- crates/goat2-host-kit/src/remote_audit.rs owns `audit/remote-calls.jsonl`: owner-only, rotated, fixed metadata fields.
- Phones pin an Ed25519 approval key without recording how it is released (crates/goat2-host-mesh/src/phones.rs:96-122).
- crates/goat2-host-mcp-dispatch/src/mcp/console.rs does not exist, so the conditional work on it had nothing to change.

An Opus 5.6 subagent audited the plan before code and answered GO-WITH-FIXES with 14 findings (9 P1, 4 P2, 1 P3). All are
in the design below.

## Decisions
Owner policy is in [DECISIONS.md](../../DECISIONS.md) under 2026-12-29. The rest are choices of this lane.
- **The caller names an action and its arguments, nothing else.** Risk, displayed text, secret sink, lease subject and state
  revision come from the target's `ApprovalPolicy` at the offer, at the answer and at the start. The permit carries the
  approved arguments.
- **The gate accepts only offers it issued.** It makes the boot id, offer ids, nonces and lease ids. Offers and leases are in
  memory, so a restart ends them.
- **R1 to R4.** R2, R3 and R4 need a key that asks the person each time. R1 accepts a plain device key only when a person
  started the work and the key is on neither the asking nor the acting machine. R4 is approved one call at a time.
- **The enrolled release method counts.** The method in the answer has to equal the one recorded at enrolment. A key with no
  recorded method approves nothing.
- **Time.** An offer lasts 10 minutes and a lease at most 60. The gate counts elapsed time from whichever of the wall and
  monotonic clocks moved further, so sleep counts and setting a clock back does not help.
- **What a lease cannot cover.** A grant is refused for R4 and for a call with a secret sink. A use is refused when the call
  now has a higher risk than the person was asked about.
- **Leases belong to one machine.** Each target signs its own offer, so a plan across machines needs one lease for each.
- **Revocation** stops unused grants and waiting permits. Running work sees a flag it has to check, because a step that has
  already run cannot be undone.
- **Audit** uses the existing log and its fields: the action is `human_approval.<event>/<action>/<offer or lease id>`. No
  permit is given and no call starts when the write fails. Refusals are capped per offer and lease, and refused strangers
  share one record per minute.

## Code review
An Opus 5.6 subagent reviewed the code in two rounds. Round 1 found 1 P1 (a lease ignored the sink and a raised risk), 4 P2
and 5 P3. Round 2 found no P0 or P1, 1 P2 (a corrected clock jump followed by sleep) and 3 P3. All are fixed.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `feat/ucp-p1-human-approval-lease` | this slice | see the pull request |

## Verification Proofs
Run on Windows, on 507e5cf5bd unless another commit is named.
- `cargo test --locked -p goat2-contracts -p goat2-host-ports`: 1892 passed, 0 failed (465756ba01, no later change in
  those crates).
- `cargo test --locked -p goat2-host-mcp`: 561 passed, 2 failed, 1 ignored. All 41 tests of the gate pass. The 2 failures,
  `an_outside_clients_cut_answer_makes_no_file` and `every_non_read_tool_of_a_bot_asks_the_brain_fence_before_it_runs`, fail
  the same way on the baseline 8d6554eaa59 on Windows: one makes a folder name with a colon, the other passes Unix paths as
  absolute ones.
- `cargo clippy --locked --all-targets -p goat2-contracts -p goat2-host-ports -p goat2-host-mcp -- -D warnings`: exit 0.
- `cargo fmt -- --check` for the three crates, `check-discipline.ts` (0 findings), `check-layers.py` (0 violations) and
  `pnpm check:ratchets`: exit 0.
- 0 `.dSYM`, and no changed line in `crates/goat2-host-core`, `Cargo.toml` or `Cargo.lock`.
- The golden hashes in crates/goat2-contracts/tests/human_approval.rs come from a separate Node implementation of the byte
  format.
- NOT RUN: `cargo fmt --all` (the command line is too long for Windows), macOS and Linux test runs, and an end-to-end approval
  from a device, which needs PR-9.

## Open Gaps
1. **Nothing calls the gate yet.** `human_approval/1` is not advertised, and the 2026-12-09 refusals still apply. PR-9 connects
   the settings writes, the approval card and signing on a device.
2. **iOS keys cannot be enrolled as `biometry_current_set` today.** The approval key is stored for an unlocked device, and the
   prompt is a separate check in the app that can accept a passcode. The key has to be bound to biometry in the key store
   first. Android already requires strong biometry for its key.
3. **Enrolment has to record the release method**, the holding device and a pairing generation. `Phones` has none of these.
4. **Origin.** `caller_person_started` answers false for unattended and for unknown runs. PR-9 has to fill in `RequestOrigin` from
   the log. Both count as an agent, so the difference changes no decision.
5. **State writes** have to fail when the revision moved after the start, which the gate cannot check for the caller.
