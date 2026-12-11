# Part 9 P9-2: offline E2EE store-and-forward, revocation and key loss

## Goal

A paired phone and its machine can exchange end-to-end encrypted messages and approvals while either
side is offline. Queues are bounded (256 entries, 64 KiB per payload, explicit expiry) and deliver by
`lease -> apply -> ack`. A duplicated or replayed approval never runs twice (first reply wins). A
revoked phone, or a lost data key on either side, fails closed: queues and keys are wiped and a
durable tombstone refuses anything sealed before it.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `4e12fc3dc15` (2026-12-11).
- Observed: the inbound sleep-ingress v2 envelope (`pen/mobile/sleep_ingress.go`) uses ephemeral
  P-256 ECDH, HKDF-SHA256, AES-256-GCM and an Ed25519 signature, binding sender, recipient and
  ephemeral keys into the AAD. Nothing existed for host-bound approvals, for binding device, host,
  request and sequence, or for key loss (`SealedKeyLost` appeared nowhere).
- Observed: `ring` 0.17 is the only curve crate in `Cargo.lock`; its ECDH accepts only
  ephemeral private keys, so the host cannot hold a static ECDH key without a new dependency.
- Observed: phone removal (`Phones::remove` in `crates/goat2-host-mesh/src/phones.rs`) journals the
  removal to `mesh/phones.room-revocations.json` before the list changes; mobile environment removal
  runs `layerEnvironmentOwnedDataCleanup`.

## Decisions

- Envelope version 3 (`crates/goat2-host-mesh/src/offline_trust/envelope.rs`, mirrored by
  `pen/mobile/offline_outbox.go`). Downlink: ephemeral P-256 ECDH to the phone's static P-256 key
  plus a host Ed25519 signature. Uplink: AES-256-GCM under an HKDF-SHA256 key derived from a 32-byte
  uplink key, plus a phone Ed25519 signature. The host issues the uplink key inside a downlink
  envelope (kind 2) and keeps it sealed under a data key (DEK). Reason: no static-key ECDH without a
  new crate. Both directions bind version, kind, sequence, issue and expiry times, key epoch, device
  id, host node id and request id into the AAD and the signature.
- The Rust engine lives inside `goat2-host-mesh` (`src/offline_trust/`). The root `Cargo.toml` is
  unchanged; the crate gains `ring`, `rusqlite` and `zeroize`, which the workspace already pins.
- Host store: one SQLite database in WAL mode, `<data dir>/mesh/offline-trust.sqlite`, owner-only.
  Uplink payloads are re-sealed under the DEK at rest; downlink rows hold the E2EE envelope.
- First reply wins: an `approvals` ledger row is written before the caller acts, so a crash loses at
  most one action and never runs one twice.
- Revocation needs no DEK (`revoke_devices`), so it works while the key is unavailable. Key loss
  tombstones are inactive (the phone can be re-keyed) but keep an epoch floor.
- Phone side: the outbox exports its state sealed under a Keychain DEK; the mobile store keeps the
  sealed blob in a document-directory file and writes the tombstone before deleting anything.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_feat-part9-p2-offline-e2ee-trust` | P9-2 lane | this slice | see the PR (2026-12-11) |

## Verification Proofs

- Red-first, observed: `cargo test -p goat2-host-mesh --lib offline_trust` before the
  `Phones::remove` hook -> `removing_a_phone_tombstones_it_in_the_offline_store` FAILED
  ("removal writes a tombstone"); after the hook -> 13 passed.
- Red-first, observed: `vp test run --project unit src/connection/environment-owned-data-cleanup.test.ts`
  before the cleanup hook -> 1 failed (offline wipe called 0 times); after -> passed.
- Interop, observed: the Go tests open a downlink message and a key grant sealed by the Rust crate;
  the Rust tests open an approval sealed by the Go outbox (fixtures in
  `offline_trust/interop_tests.rs` and `pen/mobile/offline_outbox_test.go`).
- The PR description records the full gate list and results for its head.

NOT RUN: live iOS simulator (Agent device access is off on the lane machine); Windows and Linux
host runs.

## Review round 1 (2026-12-11)

Independent review (Codex gpt-6.1-terra, high) of `4f8584ebf50`: CHANGES REQUIRED, five P1s, all fixed.

1. A failed host tombstone left a removed phone unrevoked for good. Fix: revocations are journaled to
   `offline-trust.pending-revocations.json` before the database; `OfflineTrustStore::open` commits the
   journal first and refuses to open while it cannot; `Phones` retries anything neither file took on
   the next removal. Red-first observed: the three new tests failed on the previous code and pass now.
2. A mobile wipe could be interrupted after its tombstone and before the deletes, and a reopen restored
   pre-wipe approvals. Fix: tombstones carry a wipe generation and a pending flag; the sealed file
   records the generation it was saved under; `load` finishes a pending wipe and discards older state.
3. An inactive wipe (forgotten machine, key loss) cleared an active revocation. Fix: only `reinstate`
   (re-pairing) clears it.
4. `failClosed` waited behind an in-flight send. Fix: a synchronous fence, the tombstone written at
   once, and every ack and save rechecks the fence. Red-first observed for 2 to 4: the four new tests
   failed on the previous code (the stalled-send test hung until its timeout) and pass now.
5. The Go outbox marked a downlink message seen before it was applied. Fix: `CommitDownlink` after the
   app applied and persisted it; an uncommitted message opens again on redelivery. Proof: the updated
   Go test (redelivery before commit opens; replay only after commit; uncommitted survives restore).
   Its failing-before run was a compile failure (the new call did not exist), not a behavior failure.

Observed separately: `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` hangs on this
machine when run alone; this branch does not touch `pen_dial*`. The rest of the crate's lib tests
pass with it skipped (256 passed, 1 ignored).

## Review round 2 (2026-12-11)

Same reviewer, head `12957b8bd52`: CHANGES REQUIRED. Accepted: the sequential wipe crash case, the
revoke fence and the Go commit-before-replay. Rejected or new P1s, all fixed on the following commit:

1. A revocation that neither the journal nor the database took lived only in memory while
   `phones.json` was saved without the phone, so a restart lost it; a retry that still failed
   reported success. Fix: `phones.json` carries `offline_unrevoked` in the same atomic write as the
   removal (older builds ignore the field), `Phones::load` retries it and clears it once it lands, and
   `remove` returns `NotSaved` while it is pending. Red-first observed: the new restart test failed on
   the round-1 code (the retry reported success) and passes now.
2. Concurrent mobile wipes could interleave so a stale inactive write cleared an active revocation.
   Fix: every store operation is serialized per environment. Red-first observed: the interleaving test
   (a stalled forget-machine wipe, then a 4401 wipe) failed on the round-1 store and passes now.
3. New: a store-open replay could delete a revocation another caller journaled after the replay read
   the file. Fix: journal reads, writes and clears run under a process mutex plus an exclusive OS file
   lock, and a replay forgets only the entries it committed. Proof: a test injects the other caller's
   write between the replay's read and its commit; the entry survives and the next open commits it.
   That test uses a test hook the round-1 code did not have, so it has no failing-before run.

Per the two-round review rule, no third round ran; the fixes are proven by the tests above.

Follow-up on `c9245ea7801`: the fix above was accepted, and one new P1 found. `Phones::load` moves an
unusable `phones.json` aside (`phones.json.unreadable-<ms>`), after which the store saw no pending ids.
Fix: the store reads every moved-aside phone list too. A list that does not mention
`offline_unrevoked` holds none; one that does is read even when the rest is broken, and if its ids
do not read the store stays closed until that file is resolved. Red-first observed: the moved-aside
and the unreadable-ids tests failed on `c9245ea7801` and pass now.

Follow-up on `67048d496db`: the moved-aside scan was rejected, because a list truncated before or
inside the `offline_unrevoked` key gave no sign it ever held pending ids. Replaced it with an
independent durable marker. `Phones` writes `offline-trust.phone-list-pending.json` (the whole
pending set, atomically) whenever a revocation fails to land, and clears it once it lands. Store open
commits the marker's ids and stays closed while the marker does not read; ids committed this way are
recorded (`phone_list_commits`), so a replay never undoes a re-pairing (the round's P2). Phone ids
are random per pairing (`random_id()` in `phones.rs`), so the P2 is not reachable from today's
callers. Red-first observed: the truncation test (cut before, inside, and to empty) and the
no-replay-after-re-pairing test failed on `67048d496db` and pass now.

Follow-up on `3444fe23092`: the marker was accepted, but a marker write that also failed still let
`phones.json` save the removal with the id only inside it. Fix: `Phones::save` first writes every
pending id to the marker and refuses to save when it cannot, so no durable removal exists without a
durable revocation; store open reads only the marker. The phone list's own retries skip ids already
committed from the marker (`revoke_for_phone_list`), closing the round's P2 for that path too.
Red-first observed: the marker-write-failure test and the retry-after-re-pairing test failed on
`3444fe23092` and pass now.

## Open Gaps

1. The host engine is not yet called from the phone WebSocket routes or the approval executor:
   those live in crates this slice does not own. Next step: a follow-up that opens
   `OfflineTrustStore` with a DEK from the host secret store, leases uplink approvals and applies
   them through `decide_approval`.
2. The goat-pen Swift and Kotlin modules and `index.ts` do not expose the `OfflineOutbox` bridge
   yet, and `penSocket` does not yet call `wipeOnRevocationClose` on close 4401 (files outside this
   slice). Environment removal already wipes through `layerEnvironmentOwnedDataCleanup`.
