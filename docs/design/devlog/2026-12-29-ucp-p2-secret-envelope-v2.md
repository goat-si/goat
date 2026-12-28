# Sealed secret envelope, version 2 (UCP PR-8)

## Goal
A person approves a secret for one destination, and it can go nowhere else. Version 1 proves which request an answer is for. Version 2 also binds the approval offer, the destination, the config revision, how long the value may be kept and who may use it. The target host takes each approval once.

This change holds the wire types, the cryptography, the host's intake with its record on disk, the route rule and the downgrade check. **Nothing in the product uses it yet.** See Open Gaps.

## Baseline & Audit Evidence
- Baseline: `531bb3e7db` (`goat2`, 2026-12-28).
- Observed in code at the baseline:
  - `SecretEnvelopeMeta` and `secret_seal::Meta` are built as struct literals outside this change's file scope (`crates/goat2-client-ffi/src/secret_seal_ffi.rs:114`, `crates/goat2-host/tests/remote_thread_view/sealed_answers.rs:216`). A new field on them would break other crates.
  - `crates/goat2-client-ffi/src/secret_seal_ffi.rs:53` matches every `SealError`, so that enum gets no new variant.
  - A damaged `secret-burn.sqlite` is set aside and replaced by an empty one (`crates/goat2-host-mesh/src/secret_intake/burn.rs:106`).
  - `secret_route::sealed_through` reports no Pen Lock state, and every phone's own session is reported as `direct_encrypted`. The host cannot see whether that session runs over a relay. It is encrypted end to end either way.

## Decisions
1. **Version 1 does not change.** Version 2 has its own types (names end in `V2`) and its own module `secret_seal::v2`. Each reader refuses the JSON of the other. `vector_v1.json` is byte-identical, and `vector_v2.json` pins the new bytes for three destinations.
2. **Everything is bound four times**: the host's signature, the key derivation, the AEAD data and the device's signature. The purposes differ from version 1, so no signature or key is valid in both.
3. **Destinations**: `provider_credential`, `mcp_env_secret`, `oauth_callback`, `connector_secret`, `browser_fill`. The host offers only what a person could check: canonical https origins (http on loopback), a callback address in the exact spelling of a URL parser, without user name or fragment, a valid environment name, named bots that exist as a non-empty list, and an approval hash that is not all zeros. Unknown kinds and unknown fields are refused.
4. **Only the target's clock counts.** The device functions take no time.
5. **The record is written before decryption**: table `consumed` with the key `(offer_id, nonce, boot_id)`. `offer_id` is also unique by itself, so one approval is used once even when several devices hold offers for it or the host restarted. `synchronous` is now `EXTRA`, because `FULL` with a rollback journal can lose the last commit when the power fails ([SQLite](https://www.sqlite.org/pragma.html)). When the record was lost or replaced, approvals from before that moment are not offered again, because they may have been used. The person approves once more.
6. **Receipts** are `accepted`, `rejected`, `unknown_outcome` and nothing else. `rejected` means that this submission stored nothing. A repeat of a finished answer is `rejected`. A repeat while the outcome is open (crash, panic, commit in progress, unclear error) is `unknown_outcome` for the sender whose envelope it was, also over a refused route. The same holds for a correctly signed envelope of an earlier start when the record cannot be read or was replaced. No case stores twice.
7. **The value is a loan.** `submit_bound` lends it to a closure and wipes the buffer when the closure returns or panics. The closure also gets the binding, so a sink can compare the config revision again at the moment it writes.
8. **Routes**: a phone's or machine's own Pen session, or Pen Lock for a relayed one and for a phone behind another machine. `hub_web_relayed`, an unpinned machine, an unverified route and unknown values are always refused, when the offer is made and again when the answer arrives.
9. **Downgrade**: a machine that advertised version 2 when `choose_envelope_version` asked is remembered on disk by its Pen node id. When it later offers only version 1, `choose_envelope_version` refuses. After the record was lost or replaced, machines without version 2 are refused for 7 days, because they may be ones that had it. The way back is that the machine advertises version 2 again. Version 1 senders (`remote_vault`) do not use this check and work as before.
10. **Revocation is like version 1**: removing a phone or machine ends its open offers and blocks the scope of its values. Values that are kept have no 25 hour limit. The block ends with `bound_value_removed`. A removal while the value is still being stored does not count.
11. **No TypeScript or JSON schema yet.** The generated files are outside the file scope, and no frame uses the types.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p2-secret-envelope-v2` | UCP phase 2 lane | this entry | see the pull request |

## Independent review
The plan had two read-only research lanes and an audit before the build. The audit found one blocker (a version 2 row could block its scope for good), fixed in decision 10.

Reviews A to C used Claude Opus 5.6. Neon refuses requests from subagents, so the coordinating lane ran that review (D).

**Review A**, round 1 on `739b28e10b`: GO-WITH-FIXES, one blocker. Round 2 on `9a0308e605`: PASS.

| Finding | Result |
|---|---|
| P1 `rejected` although the outcome of a cut-off commit was open (record unreadable, damaged or a refused route) | Fixed (decision 6). |
| P2 a lost record lets the same approval be used again | Fixed (decision 5). |
| P2 a removal during a commit frees the value that follows | Fixed (decision 10). |
| P2 the crash test judged inside a closure whose panics are caught | Fixed. |
| P3 unknown fields next to `person_started`, key copies in memory, callback spelling, shortened approvals, two weak tests, failed write | Fixed for version 2. |
| P3 (round 2) weakened redaction test, one old loss made every later answer unknown | Fixed. |
| P3 (round 2) a crash after a removal during a commit, a clock that ran ahead | Open Gaps 7 and 8. |

**Review B**, a fresh reviewer in the role of an attacker, on `9a0308e605`: PASS.

| Finding | Result |
|---|---|
| P2 deleting the marker hides an older copy of the record | Fixed: a record without its marker, or one that was damaged, counts as replaced. |
| P3 an older copy written into the open file is not noticed | Open Gap 9. |
| P3 a machine is remembered only when a secret is about to be sent | Decision 9 corrected, Open Gap 1. |

**Review C**, a fresh Opus 5.6 reviewer, on the small fixes between `9a0308e605` and `9c9ed1cb13`: PASS.

| Finding | Result |
|---|---|
| P2 a clock that was set back before a loss can turn a stored answer into `rejected`, and the approval can be offered again | Open, to be fixed with the first sink (Open Gap 8). |
| P2 no test covers how far back `why_not_open` looks for a loss | Open, same change. |
| P3 a damaged record without a marker, and a crash before the new one is made | Open, same change. |
| P3 Open Gap 9 was too broad | Corrected. |

**Review D**, Neon, run by the coordinating lane on `9c9ed1cb13` (reported): one blocker.

| Finding | Result |
|---|---|
| P1 a replaced record without any answer kept its id, so a second older copy could pass for the current one and forget a machine with version 2 | Fixed: such a record gets a new id. `a_second_older_copy_is_noticed_after_a_first_one` failed before with `Ok(V1)`. |

## Verification Proofs
Observed on Linux, 2026-12-28. The full run was on `dd286652ed`. After that, `goat2-pen-proto` changed one type name in a test, and `goat2-host-mesh` got the fix for the blocker of review D. Both were tested again.

| Command | Result |
|---|---|
| `cargo test --locked -p goat2-contracts -p goat2-pen-proto -p goat2-host-mesh -p goat2-host-secrets` | 188 suites, 2130 passed, 0 failed, 1 ignored (an existing test that needs a built `goat2-pen-rust`) |
| `cargo test --locked -p goat2-host-mesh`, again with the fix for review D | 511 passed, 0 failed, the same 1 ignored |
| `cargo test --locked -p goat2-pen-proto`, again on `9c9ed1cb13` | 148 passed, 0 failed |
| `cargo test --locked -p goat2-client-ffi secret_seal` (uses the shared sealing code) | 8 passed, 0 failed |
| `cargo clippy --locked --all-targets` for the four crates with `-D warnings` | clean |
| `cargo fmt --all -- --check` | clean |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| `scripts/check-layers.py` | 0 violations |
| `.dSYM` bundles in `target/debug/deps` | 0 |
| `vector_v1.json` after a run that writes the vectors | byte-identical |
| 19 guards removed one at a time | all noticed by a test. One was not at first (two hosts on one folder), so that test was added. |

- One of four full `goat2-host-mesh` runs failed, on `9c9ed1cb13` while other lanes were building: `three_voter_cluster_enforces_switch_takeover_confirmation_and_step_down` got `not_current_home` where it expects `hub_not_online`. This change does not touch the control plane. The test passed in the other three runs and 10 of 10 times alone, so it looks intermittent. The cause was not looked for.
- `scripts/disk-preflight.sh`: exit 1. Disk space was fine (148 GB free), but the machine has no kache and no OpenSSL headers. The four crates need neither, so only targeted builds ran.
- NOT RUN: `pnpm check:ratchets` (Node packages are not installed on this machine), macOS and Windows, `cargo test --workspace`, a packaged app (nothing in it uses this yet).

## Open Gaps
1. **Not reachable in the product.** `ClientFrame`, the capability list in `goat2-host-peer`, `goat2-host-core` and the clients were outside the file scope. The next change adds the frames and advertises `ui_thread_control.secret_envelopes/2` in the same step. Advertising it earlier would make peers remember a version this host cannot take. That change should also call `choose_envelope_version` on every new connection, so that a machine is remembered before the first secret.
2. **Sinks.** Nothing stores a value yet. A sink has to give kept values a scope of their own, call `check_scope` before each use, enforce durability and allowed callers, delete revoked values and then call `bound_value_removed`. The existing removal retry covers version 1 values only.
3. **A lost record** blocks scopes for 25 hours, as in version 1. A kept value from a revoked device would be usable again after that. A sink for kept values has to store the sender beside the value.
4. **An older build** on the same data folder opens the ledger, ignores the new tables and does not block version 2 values. It has no way to use them either. If the ledger is damaged while the older build runs, that build writes a new one, and the newer build cannot see that machines with version 2 were forgotten.
5. **First contact**: a machine that never advertised version 2 to this host cannot be recognized as downgraded.
6. **A phone behind another machine** is known only through that machine, which names its key, as in version 1. Pen Lock limits which machines can do that.
7. **A crash after a removal**: the phone is revoked and `bound_value_removed` runs while the sink is storing, the sink then stores, and the host crashes before the end is recorded. The scope is not blocked. A sink avoids this by not calling `bound_value_removed` while it stores.
8. **The clock**: approvals and losses are compared by time. A clock that ran ahead during a loss blocks new approvals until that time, and one that was set back can hide a loss. Then a repeat of a stored answer can be called `rejected`, and an approval that was used can be offered again. Decisions 5 and 6 do not hold in that case. The fix is to date a loss no earlier than the last answer in the marker.
9. **Write access to the data folder**: a process that writes an older copy into the open ledger file is noticed at the next start only when nothing was written after it. One that deletes the ledger together with its marker is not noticed. It still cannot open an envelope, because the keys are only in memory.
