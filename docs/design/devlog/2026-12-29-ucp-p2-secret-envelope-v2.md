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
9. **Downgrade**: a machine that once advertised version 2 is remembered on disk by its Pen node id. When it later offers only version 1, `choose_envelope_version` refuses. After the record was lost or replaced, machines without version 2 are refused for 7 days, because they may be ones that had it. The way back is that the machine advertises version 2 again. Version 1 senders (`remote_vault`) do not use this check and work as before.
10. **Revocation is like version 1**: removing a phone or machine ends its open offers and blocks the scope of its values. Values that are kept have no 25 hour limit. The block ends with `bound_value_removed`. A removal while the value is still being stored does not count.
11. **No TypeScript or JSON schema yet.** The generated files are outside the file scope, and no frame uses the types.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p2-secret-envelope-v2` | UCP phase 2 lane | this entry | see the pull request |

## Independent review
@@REVIEW@@

## Verification Proofs
@@PROOFS@@

## Open Gaps
1. **Not reachable in the product.** `ClientFrame`, the capability list in `goat2-host-peer`, `goat2-host-core` and the clients were outside the file scope. The next change adds the frames and advertises `ui_thread_control.secret_envelopes/2` in the same step. Advertising it earlier would make peers remember a version this host cannot take.
2. **Sinks.** Nothing stores a value yet. A sink has to give kept values a scope of their own, call `check_scope` before each use, enforce durability and allowed callers, delete revoked values and then call `bound_value_removed`. The existing removal retry covers version 1 values only.
3. **A lost record** blocks scopes for 25 hours, as in version 1. A kept value from a revoked device would be usable again after that. A sink for kept values has to store the sender beside the value.
4. **An older build** on the same data folder opens the ledger, ignores the new tables and does not block version 2 values. It has no way to use them either. If the ledger is damaged while the older build runs, that build writes a new one, and the newer build cannot see that machines with version 2 were forgotten.
5. **First contact**: a machine that never advertised version 2 to this host cannot be recognized as downgraded.
6. **A phone behind another machine** is known only through that machine, which names its key, as in version 1. Pen Lock limits which machines can do that.
