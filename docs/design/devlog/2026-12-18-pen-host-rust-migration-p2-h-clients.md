# Pen host Rust migration, P2-H: phones and browsers (clients)

## Goal

Lane P2-H of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-H row; control ops
line 243; Gate G2b), on top of P2-A to P2-F and [X-2](./2026-12-18-pen-host-rust-migration-x2-session-payload.md)
(`SessionPayload` carries `assertion` and `tempWebGrant`). It ports client admission and the responder desks for
phones and browsers, phone slots, account phone admission, the account room key, owner lineage, the revocation cache
and stream, and temporary web sessions as a `ClientsLane` that attaches through P2-A's `Lane` / `Install`. Class C4
(admission of credentials, revocation, persisted security state, control protocol). Run as a `$loop` with this entry as
its record.

## Baseline & Audit Evidence

Baseline: `goat2` at `f1705a93bb` (#6314, X-2), 2026-12-18.

- Observed: `crates/goat2-pen-node/src/clients/mod.rs` held only its owner comment. P2-D answered every client path
  with Go's answer for a node that serves nothing (`sessions/desk.rs` `default_decision`: explained `unregistered` for
  `goat2`, 4401 otherwise, 4404 for an unserved member stream).
- Observed (P2-D): one `Desk` per admission path (`Client`, `ServicePair`, `AccountPhone`, `AccountRoomKey` are this
  lane's), `Signals::member_revoked` for the revocation cache, the link's gate hold attached to a non-member session,
  and a non-canonical payload turned into 4400 after the desk's decision (`sessions/accept.rs:43-58`). X-2 decision 8
  makes every payload with a grant non-canonical.
- Observed (P2-E): the registration book (`services/book.rs`) is private to `services`; its public surface for this
  lane is `Services::client_by_id`. Pairing PSK and budget are marked "read by lane P2-H" but not reachable. Client
  delivery (`deliverTo` with `commitClient`'s identity line) is not exposed.
- Observed (proto): Go's answer types (`control::answers::{TempWebSession, RevocationStats, RevocationEvent,
  PhoneAccountAdmitView, AccountRoomKeyResult, ...}`), request fields, identity lines
  (`tokens::service::{client_identity_line, pairing_identity_line}`, `tokens::tempweb::temp_web_identity_line`) and
  `valid_temp_web_origin` exist. The grant transcript and signature check do not (they live in a host crate).
- Observed (Go): `WatchRevocationStream` and `TrackTokenSession` have no production caller in `pen/` (library API used
  by tests); the cache, `revoke_jwt` and `revocation_status` are live.

## Plan

Files (fixed scope): `crates/goat2-pen-node/src/clients/**`, `crates/goat2-pen-node/tests/p2h_*.rs`, this entry. No
manifest, lock, `lib.rs`, `up.rs` or other lane's folder. No client-only CLI verb exists in P2-0's `verbs/mod.rs`, so none
is touched. Every file stays under 800 lines.

| File | Ports |
|---|---|
| `clients/lane.rs` | `ClientsLane` (Lane), `Clients`, the view follower (`ReconcileView`, `roomKeyMemberRevoked`), the P2-E / P2-G hooks |
| `clients/ports.rs` | the seams: `Registrations` (P2-E), `AccountPort` (P2-G), `PeerPaths`, `MemberSessions` (P2-D), with Go's empty-state defaults |
| `clients/admission.rs` | `admitClient`, `admitPairing`, `verifySameAccountClientAssertion`, `admitTempWeb`'s checks, `registerClient`, `commitClient` |
| `clients/live.rs` | client sessions and handshakes (`live`, `handshake`, `selectLocked`, `closeAndWait`, `closeHandshakes`) |
| `clients/serve.rs` | `roamPhone`, `serveClient`, `liveLink` / `tempWebLink`, `watchTempWebDeadline`, `closeTempWebClients`, `closeAccountVerifiedClients` |
| `clients/slots.rs` | `phoneslots.go` |
| `clients/desk.rs` | the four desks and the revocation `Signals` |
| `clients/grant.rs` | `TempWebGrantV1Transcript`, `VerifyTempWebGrantV1Signature`, the grant bounds |
| `clients/tempweb.rs` | `tempWebBook` and `temp-web-revocations.json` |
| `clients/roomkey.rs` / `roomkey_sync.rs` | the room key state, wire, merge and book; scope, commits, exchanges, `account.room.key`, `account.room.rotate` |
| `clients/phoneadmit.rs` | `phone_account_admit.go` |
| `clients/revocation.rs` / `revstream.rs` | the cache, token sessions, subscribers, `ApplyRevocation`; the push stream consumer and watcher |
| `clients/lineage.rs` | `owner_lineage.go` |
| `clients/ops.rs` | the nine ops of line 243 |

## Decisions

1. **Other lanes' state through ports, each with Go's empty-state default** (`clients/ports.rs`). `Registrations` is
   what client admission needs from P2-E's goat2 registration (holder, list, `listedAnywhere`, `lookupClientByID`, the
   pairing check, spend and burn, client delivery with a commit callback that renders J, the delivery slot);
   `AccountPort` is P2-G's binding, deletion fence, sign-in generation, deny cooldown and `acctSave` lock; `PeerPaths`
   gives the room key exchange its direct candidates and relays; `MemberSessions` is P2-D's kick of a revoked node's live
   member sessions. The integrator (P2-2b) implements them over the lanes' state; nothing here edits another lane.
2. **Record here, then check the registration again.** Go checks a registration, takes a phone slot and tracks the
   handshake under one lock. Here the slot and handshake are recorded first and the registration is checked after, and
   a session is published in the book before `registerClient`'s checks; P2-E calls `Clients::registration_ended` and
   `Clients::clients_changed` after its change is visible. Either order then ends with the session or handshake closed:
   a change before the check is seen by the check, a change after finds the record. A pairing invite is checked before
   the slot (`pairing_open`) and spent after it, so a dead invite is 4401 even when every slot is held, as in Go.
3. **One close owner, the serve task finishes.** `ClientLive::close` claims the close with its code and cuts the
   session (P2-D's `Cut`, synchronous); the session's serve task then drops the local connection (reset unless the
   splice delivered the phone's stream whole), releases the gate hold, leaves the book, returns the slot and signals
   `closed`. Every bulk close (list drop, registration end, temporary web revoke, account reset, roam) claims and then
   waits for `closed` before it returns, as Go's `closeAndWait`.
4. **Client sessions hold their own place at the admission gate.** Each registered session registers with `Core::admit`:
   a view that makes its key a member or a revoked member closes it 4401 inside the sweep (pairings excepted, as Go's
   `viewChanged`), the fail-closed state and shutdown close it 4404. This is the synchronous cut the brief asks for.
5. **The phone slots are shared.** `Clients::phone_slots` is public so P2-F's direct-address ask (`admitAddrs`, which
   holds a slot in Go) takes from the same caps.
6. **Temporary web grants pass every Go check at the desk, and P2-D still refuses them end to end (open).** P2-D's
   canonical-length check refuses any payload with a grant (4400, X-2 decision 8). The desk's decision is Go's and is
   proved by calling `Clients::admit_client` directly; `p2h_flows.rs` also pins the current end-to-end 4400 so the change
   is visible when P2-2b lets admission compare the raw line.
7. **The grant transcript is ported here** (`clients/grant.rs`), byte for byte from `qr_transcript.go`, because the
   existing Rust copy is in a host crate this layer may not use (D10).
8. **The revocation stream is library API, as in Go.** `Clients::watch_revocation_stream` is the entry point; no task
   starts it, because Go's daemon starts none. Its consumer (NDJSON and SSE, cursor, resync, full cache) is unit tested.
9. **State files in Go's shape** (D7): `temp-web-revocations.json` and `account-room-state.json` are written through
   `Home::write_json` (Go's `MarshalIndent`), 0600, members in Go's order and omitted as Go omits them; an unreadable file
   leaves its book broken (fail closed), a legacy `account-room-key.json` migrates as epoch 1. Reading is lenient like
   Go's `encoding/json` except for case-insensitive member names (the same gap as P1-A-D3).
10. **No CLI verb.** P2-0 created none for phones; the host reaches these ops over the control socket.

## Active Branches/SHAs

- Base `f1705a93bb`; lane commits `7fa043384c` (lane), `8f492e2945` (live tests, clippy fixes), `70e264654d` (devlog),
  `6350db8d45` (review round 1 fixes).

## Verification Proofs

Fail before: on the base every path here answered P2-D's defaults (above); the `p2h_*` tests do not compile on the base
(no `clients` module), so the before state is the baseline evidence, not a red run.

Unit tests (`cargo test -p goat2-pen-node --lib clients::`, 22): slot caps and roaming, the revocation cache (Go's
normalizing, subject/JTI/node matching, full cache, apply with kicks and subscribers), owner lineage (claims, transfer,
release, tombstone bound, lamport), the grant transcript and pinned-key signature, the temporary web book (freshness,
single use, field-exact reconnect, idle expiry, Go's file bytes, a broken file), the room key merge cases, wire bytes,
revocation bounds and book files (legacy migration, Go's `MarshalIndent` bytes), phone admit sanitizing and book bounds,
the stream consumer and cursor.

Live tests against a daemon in this process with `SessionsLane` and `ClientsLane`:

- `p2h_admission.rs` (7, the Rust phone: `goat2-pen-proto`'s `InitiatorHandshake` and Pen stream records): a listed
  phone's J and echo; Go's refusal order (both credentials 4401 before `unregistered`, `unlisted` only when vouched,
  a listed key with a grant refused); a same-account browser (J `accountVerified`, a stolen or denied assertion and a
  deletion refused, `account_reset` closing it 4401); a pairing (wrong PSK exhausts without burning, J's SAS equals the
  phone's `pair_sas`, burn told to the program); list drop and registration end closed before the hook returns; fail
  closed 4404; a fifth session of a phone replacing its oldest (4409).
- `p2h_flows.rs` (4): temporary web grants (reconnect, spent nonce, another key, a changed field, wrong target,
  unlisted approver, five-hour lifetime, the list and revoke ops with Go's errors, the tombstone file, end-to-end 4400);
  account phone admission (the `queued` code equals the phone's `pair_code(pair_sas(h))`, watch lines, pending without
  the signing key, approve, absent, deny into the cooldown, a stolen assertion 4401, a malformed request 4400); the room
  key (mint epoch 1, 0600 file, same key again, rotate to epoch 2, `phone_revoked` for a pairing before the removal, the
  key for one after it, `not signed in`, `rotated: false`); `revoke_jwt` and `revocation_status` with Go's errors and
  counters, and a revoked node refused 4401 at admission.
- `p2h_go_phone.rs` (4, the Go reference phone: P1-A's Go initiator built with a `go build -overlay` file, no change under
  `pen/`): `unlisted` and a listed phone (whose Noise key Go derives as the Rust phone does), both credentials plain 4401,
  a Go-encoded assertion admitted `accountVerified`, a pairing whose J carries the SAS of Go's own handshake hash, and
  `phoneoracle.ExchangeAccountPhoneAdmit` completing against the Rust node (the Go phone checks the node's code against
  its handshake in constant time), with a stolen assertion reported as 4401.

Gates on the final tree (macOS arm64, 2026-12-18):

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0, 35 test binaries, 243 passed, 0 failed, 0 ignored.
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings` -> exit 0.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `python3 scripts/check-layers.py
  --manifests` -> `check-layers: ok, 73 crates, 0 without a layer, 0 layer violations` (both).
- `pnpm check:ratchets` -> exit 0; `rust-file-lines-over-1000` 133 / 134 (not increased).
- `node scripts/check-discipline.ts f1705a93bb HEAD` -> `discipline: 0 finding(s)`; `git diff --check f1705a93bb HEAD` ->
  clean.

NOT RUN: the Go suites (`pen/**` unchanged); Linux and Windows builds (no platform code; the tests are `cfg(unix)` like
P2-D's); 50 runs under CPU load (this is the owner's daily machine, where AGENTS.md forbids load proofs); the phone
transport's own dial and account module (`goat2-mobile-transport`'s `account_phone_admit`) against this node, because
`goat2-pen-node` cannot depend on it without a manifest change; G2b's `logintest` process, Go-Rust-Go round trips of the
state files through a Go daemon, and the simulator pairing (C-1).

## Review

### Round 1 (Codex `gpt-6.3-astra`, high, default tier, on `70e264654d`): BLOCK, 5 P1, all accepted

1. P1, a session published before its registration checks never signalled `closed` when they failed, so a hook that
   selected it waited forever. Fixed: the session's end (`Finish`) is armed before the publication and runs on every
   path (`clients/serve.rs`). Regression `a_hook_waiting_on_a_session_whose_registration_fails_returns` (pauses the
   burn inside the registration, starts `registration_ended`, then fails the burn); with the fix removed it fails at
   "the hook returned" (30 s timeout).
2. P1, pairing spent the invite before tracking the handshake and burned by the reusable invite id. Fixed: the
   handshake is tracked before the spend, `spend_pairing` returns the invite instance's handle, `burn_pairing` burns only
   that instance, and every pairing port reads the time under the registration's lock (`now: &dyn Fn() -> i64`, Go
   `clients.go:265-284,323`). Regression `a_pairing_never_burns_a_later_invite_with_the_same_id`.
3. P1, admission combined a vouch snapshot with a later listing read. Fixed: `Registrations::holder(name, key)` returns
   the listing with the generations in one read (`Goat2Reg::listed`, Go `clients.go:168-180`).
4. P1, account and temporary web tickets admitted before an account reset could register after it. Fixed: an account
   reset generation (`Clients::account_epoch`) is raised first by `account_reset`, carried by every account and temporary
   web ticket and session, and checked by registration and commit; the reset also drains every account handshake
   (Go's deletion drain, `account.go:2383-2418`). No deterministic regression (it needs a pause between the
   confirmation and the publication, which no port call offers); covered by the reasoning above and the existing
   `account_reset` test.
5. P1, the account phone assertion went through a `serde_json::Value`, which folds a repeated `body` or `sig` that Go's
   strict reader refuses. Fixed: the assertion is decoded from its own bytes in the request (`raw_member`, Go's
   `json.RawMessage`, `phone_account_admit.go:215,288`). Regression in `an_account_phone_is_queued_with_its_handshake_code_and_answered`
   (a repeated `sig` closes 4401 and queues nothing); with the fix removed it fails at that assertion.
6. P2s, fixed forward: the link's close is sent before anything is released or any waiter wakes (`Finish::done`); the roam
   settle check, victim choice and claim are one step under the slots' lock (`PhoneSlots::roam_step`); the temporary web
   file save leaves the worker thread on a multi-thread runtime (`block_in_place`); the revocation stream applies a last
   line without its LF; the lineage tombstone queue is compacted (`the_order_queue_stays_bounded`); the room state file
   is read into and written from wiped buffers.
7. Following Go's `setClients` (`clientops.go:449-452`), a list change now closes or waits for every non-pairing handshake
   whose key the new list does not name, account and temporary web handshakes included.

Gates after round 1 (on `6350db8d45`): `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` exit 0, 35 binaries, 242
passed, 0 failed, 0 ignored; clippy `-D warnings` exit 0; `cargo fmt --all -- --check` exit 0; check-layers ok (both
modes); `pnpm check:ratchets` exit 0 (133 / 134); discipline 0 findings; `git diff --check` clean.

### Round 2 (same reviewer, on `654cbc93ac`): PASS, 0 P0, 0 P1

The reviewer verified each round-1 disposition against the source. Its P2s, fixed forward before the PR:

- Hooks took the handshake set after waiting for live closes, so they could catch newer handshakes. They now take both
  sets at once before any wait, as Go does (`registration_ended`, `clients_changed`, `account_reset`).
- The slot now returns before a handshake's or session's waiters wake (`ClientTicket`'s and `Finish`'s drops, Go's
  `closeOwned` order).
- The account phone request is read as Go reads `phoneAccountAdmitMsg`: a repeated top-level member's last value,
  `null` keeping the zero value, and a `null` assertion refused 4401, not 4400 (`read_request`, unit test
  `requests_read_as_go_reads_them`).

Its P2s left open (see Open Gaps 5 to 8): `Finish::done` can return while the first close is still being written; a
stale temporary web grant can touch the book before the epoch refusal when a reset wins the account lock and the binding
remains; contention on the temporary web file lock still blocks a worker on a current-thread runtime; and the revocation
stream's idle bound is per frame, its line cap is applied late, cancellation cleanup is coarse, and same-origin redirects
are not followed.

Gates on the final tree: `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` exit 0, 35 binaries, 243 passed, 0
failed, 0 ignored; clippy `-D warnings` exit 0; fmt check exit 0; check-layers ok (both modes); ratchets exit 0
(133 / 134); discipline 0 findings; `git diff --check` clean.

## Open Gaps

1. **P2-2b integration**: implement `Registrations` over P2-E's book (expose the goat2 registration's list, invite PSK
   and budget, and a client delivery that commits and calls the commit callback for J), call
   `Clients::registration_ended` / `clients_changed` from P2-E's end and `setClients`; implement `AccountPort` over P2-G
   and call `Clients::account_reset` from logout, deletion and mesh replacement; implement `MemberSessions` over P2-D;
   build the lane with `SessionsLane`'s `Sessions` and add `daemon.install(&ClientsLane::new(cfg))` in `up.rs`; give P2-F's
   `admitAddrs` the shared phone slots.
2. **Grants end to end** need P2-D's admission to compare message 1's raw line (decision 6, X-2 decision 8, P1-A-D3).
3. **D7a**: the daemon still refuses homes with account or room state, so these flows reach a real home only once the
   integrator lifts that refusal for what P2-G and P2-H now honour.
4. The rest of G2b listed under NOT RUN.
5. `Finish::done` awaits the session's close, but P2-D's `Cut` may already be writing the first close on its own task,
   so a waiter can wake before the peer has the close frame (review round 2).
6. A temporary web grant checked before an account reset can still touch the book's replay guards before the epoch
   check refuses it, when the reset wins the account lock and the binding remains (fail closed: the session never
   registers).
7. The temporary web file lock blocks a worker thread on a current-thread runtime (multi-thread uses
   `block_in_place`).
8. Revocation stream transport: idle bound per body frame, late line cap, coarse cancellation cleanup, no redirect
   following (the stream is library API with no production caller, as in Go).
