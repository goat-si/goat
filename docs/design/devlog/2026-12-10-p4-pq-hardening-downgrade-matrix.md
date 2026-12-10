# Part 4 PQ hardening: downgrade and tamper matrix, OD-3 key inventory

## Goal
Close Part 4 PQ phase 2 readiness: prove the Pen 2 hybrid exchange (`pen/internal/session/pq.go`) and the updater's
Ed25519 + ML-DSA-65 dual signature (`crates/goat2-host-service/src/update/pq.rs`) fail closed on every
mixed-version, downgrade and tamper case, and write the OD-3 key inventory and cutover checklist.

## Baseline & Audit Evidence
Baseline `origin/goat2` @ `f48419252f` (observed, read).

- Pen: `pq_test.go` already covered the four v1.14 mode pairs, prefer/off fallback with an older node, require
  refusals on both ends, in-transit edits of every handshake message, malformed accepts, foreign and wrong-size
  ciphertexts, the payload cap, aborted race paths and secret wiping on success. Gaps: no single table asserting that
  a refused handshake returns no session at either end; unknown offer values; the shared-secret wipe on a refused
  encapsulation; a require initiator whose payload has no offer slot.
- Updater: `pq_tests.rs` and `update/tests/pq_stage_tests.rs` already covered the two-phase table end to end.
  Gaps: a bad Ed25519 signature next to a valid ML-DSA-65 one was tested only under the default policy (prefer); no
  end-to-end run of a stable build carrying the key; truncated or padded ML-DSA-65 files only at unit level;
  `GOAT2_RELEASE_MLDSA65_POLICY` parsing (`policy_from_env`) had no test.
- OD-3: no key inventory existed. RELEASE.md section 6 and devlogs 2026-12-07 / 2026-12-08 hold the procedure.
- No code defect found: every new test passed on the baseline code. Each was then shown to bite by a mutation of
  the guard it covers (below).

## Decisions
- Formats carry no key identifier; "key-ID mismatch" is tested as a signature by an untrusted key (refused).
- `policy_from_env` now delegates to a pure `policy_from_value(Option<&OsStr>)` so the fail-closed parse is
  testable without mutating the process environment. Behaviour unchanged.
- ML-DSA-65 key rotation stays R4-PQ-2 (single trusted key today); recorded as a cutover prerequisite in OD-3.
- The prefer-mode limit (a verifying classical message 2 is accepted) is by contract; only require closes it.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_p4-pq-hardening-downgrade-matrix` | P4-PQ-Hardening | tests, OD-3 doc, env parse refactor | see PR |

## Verification Proofs
- New Go tests (`pen/internal/session/pq_matrix_test.go`) pass; mutations in `session.go` each turn one red:
  any non-empty offer accepted, no wipe on a refused encapsulation, require initiator accepting a classical answer,
  require initiator sending without an offer slot, require responder admitting a classical initiator.
- New and extended Rust tests pass; mutations each turn one red: lenient policy parse, stable default lowered to
  prefer, Ed25519 skipped under require.
- Full gate results are in the PR body.

## Open Gaps
1. ML-DSA-65 public key not committed: stable updates refused until it is (RELEASE.md section 6).
2. ML-DSA-65 key ring for rotation (R4-PQ-2).
3. Pen per-link hybrid visibility, phone `require` setter and browser client offer: prerequisites for
   `GOAT2_PEN_PQ=require` by default ([OD-3](../pq-key-inventory-od3.md)).

