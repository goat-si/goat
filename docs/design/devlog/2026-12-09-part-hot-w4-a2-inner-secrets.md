# PART HOT W4 lane A2: `Inner.secrets` sub-struct

## Goal
Lane A2 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 11 Secrets fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `SecretsState` owned by `core/host_secrets.rs`, with its 2 locks
private to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `a7fdfe167a` (A1 #4650 landed). `PART_HOT_W4_measure.py inner`: 143 fields, 54 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved: `client_tokens approval_values memory_withdrawals memory_warned secret_reader passkey_backend
  secret_clock secret_requests secret_events secret_answers_in_flight memory` (the script's Secrets tag); names kept.
- `SecretsState` is `pub(crate)` and `Inner.secrets` is `pub(crate)` (wider than A1's private `pressure`): `memory` and
  `approval_values` were already `pub(crate)` and are read from `bot`, `control`, `ws`, `gateway`, `channels`,
  `dev_import`, `git_text` and `mcp`. Those two accessors are `pub(crate)`; the others are `pub(super)`.
- Locks: `memory_warned` and `secret_answers_in_flight` are only locked inside `host_secrets.rs`
  (`note_memory_warned`, `begin_answer`, `has_answer_in_flight`, `end_answer`); none returns a guard, and each takes
  and releases its lock where the old inline code did (`SecretAnswerGuard::drop` still unlocks before notifying).
- `SecretsState::new(client_tokens, secret_reader, passkey_backend, secret_clock, secret_events, memory)` replaces the
  eleven literal initialisers in `core/host_open.rs`; it moves the same locals and builds the same empty values (no
  side effects, so evaluating them in one call changes nothing).
- Drop order: `secrets` sits where `memory` was in `Inner`, and `memory` is the last field of `SecretsState`, so the
  memory service still drops after `search` and before `usage_ledger`. The other ten have no `Drop` reaching `Inner`.
- `docs/lanes/PART_HOT_W4_measure.py`: the `secrets` handle is added to the Secrets tag (its `inner` command asserts every
  field has a tag). `scripts/ratchets.json` untouched (Lane R).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a2_inner_secrets` | PART_HOT W4 lane A2 | SecretsState sub-struct | see PR; Grok 4.7 review APPROVE (P3s fixed) |

## Verification Proofs
Observed on the code tip:
- `PART_HOT_W4_measure.py inner`: 133 fields (143 - 11 + 1), 52 Mutex/RwLock (54 - 2), 0 `pub`.
- `PART_HOT_W4_measure.py locks`: header identical (129 functions, 13 taking 2+, 23 pairs, 15 cross-domain); the pair
  set is identical to base once the `e.g.` example file is stripped (only tie order and example file printed differently).
  The two Secrets locks never pair with another lock.
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1482 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib --locked`:
  109 passed, 0 failed. One earlier full run timed out `switch_blocker_tests::personal_memory_revocation_during_a_running_turn_withholds_shared_memory`
  at its 10 s "fresh turn started" wait under load; it passed 5 of 5 alone and in the next full run.
- `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds (platform-neutral moves).
