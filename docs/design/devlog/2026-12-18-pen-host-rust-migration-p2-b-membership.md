# Pen host Rust migration, P2-B: membership

## Goal

Lane P2-B of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-B row; D7, D7a,
D9; "Control ops by phase"; G2), on top of [P2-A](./2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md). It
ports what a member does to its mesh: the invite book and plain invites, join by token and serving a join, hello and
versions, push and sync, revoke, leave, adopt, name, owner, `reconnect` and `lock`, all through P2-A's single mesh
writer so the D7a transition check judges every commit, and the CLI verbs `invite`, `join`, `revoke`, `leave` and
`lock`. Class C4 (mesh state, control protocol, persisted security state).

## Baseline & Audit Evidence

Baseline: `goat2` at `ac4529f02a` (#6300, P2-A; X-1 #6299 below it), 2026-12-18.

- Observed: `crates/goat2-pen-node/src/membership/mod.rs` held only the P2-0 owner comment; the five CLI verb files
  answered `pen: <verb> is not supported by goat2-pen-rust yet` (exit 2).
- Observed (P2-A): `Core::commit_mesh` (merge policy: kept and published on a failed save, `save_error` returned) and
  `Core::replace_mesh` (only a saved replacement takes effect) run `check_view` on every candidate and fail the node
  closed on a refusal; `Core::admit` sweeps live handles under the lock that publishes a view; `Install` attaches ops,
  the invite reach policy and tasks; the server routes a bound-invite line (`subject`, `mintId`, `expiresAt`, even
  null) to the bound slot before decoding and answers `unknown op` without one; ops reach a lane only on a verified
  connection of a node that has not failed closed.
- Observed (proto, store): the record set (`merge`, `append`, `missing_from`, `from_join`, `is_member`, `owner`), the
  mesh line codec and `LineReader`, the sync budget and epoch rule (`mesh::sync`), `InviteToken`, `invite_id`,
  `join_psk`, `Card::make`/`verify`, the offers.json, versions.json and mesh file codecs. Go: `mesh/sync.go` says "the
  session loops over a live link are P2-B's".
- Observed: no Rust Noise session runtime exists yet; P2-D (sessions) builds the initiator, the responder and the
  path race in parallel. `goat2_pen_net::conn::Link` (send, recv, close) is the link both lanes share, and `pipe()` is
  an in-memory pair of them.
- Coordination (P2-C thread, 2026-12-18): op `relays` (`setRelays`) is P2-C's; `reconnect`'s relay reload goes through
  an injected hook so P2-B does not depend on `links` internals.

## Plan

Files (the lane's scope only): `crates/goat2-pen-node/src/membership/**`, `crates/goat2-pen-node/tests/p2b_*.rs`,
`crates/goat2-pen-cli/src/verbs/{invite,join,revoke,leave,lock}.rs`, this entry. No manifest, lock, `lib.rs`,
`runtime/`, `control/`, `mod.rs`/`up.rs`/`common.rs`, Go or workflow change. Every file stays under 850 lines.

| File | Ports |
|---|---|
| `membership/mod.rs` | `MembershipLane` (`Lane`), `MembershipOptions` (Go's push, presence and announce options), `RelayHooks`, the live-invite reach policy, the minute `pruneInvites` |
| `node.rs` | `Membership`: identity, invite book, versions, joining-out flag, admission lock, waiters; `helloFrom`, `announce`, `requireV11`, `saveConfig`, `downloadRelay`, `refreshPresence` |
| `book.rs` | `mesh/invites.go`: `CreateNotify`, `Lookup`, `Burn`, `Prune`, `AnyLive`, `WaitExpiry`, `Retire`, signals; bound entries Go wrote are kept and honoured |
| `lines.rs`, `sync.rs` | `mesh/lines.go` I/O; `SyncInitiateAs`/`SyncRespondAs` with `take` through `commit_mesh`; `serveMesh`, `carriesPeerRevoke` |
| `join.rs` | `mesh.Join`, `CheckJoined`, `ServeJoin`, `serveJoin`, `tellWaiter`, the join PSK of `admit`; ops `join`, `adopt`; `replaceMesh` |
| `push.rs` | `pushAll`, `pushTo`, `pushWithin`, `push`, `directClose`; the `MemberDialer` port |
| `invite.rs` | `createInviteNotify`, `inviteReply`, `controlInvite`, `awaitJoin` |
| `ops.rs`, `leave.rs` | op dispatch; `revoke`, `rename`, `setOwner`, `reconnect`, `setLock`; `leave`, `FinishLeave`, `FinishLeaveOrEmpty`, `removeNodeFiles` |
| `commands.rs` | `shared.go`'s install and login commands, `psWord`, `shellWord`, `CompromisedNextSteps`, `DownloadRelayOf` |
| CLI verbs | `invite.go`, `join.go`, `revoke.go` with `resolve.go` (`Resolve`), `leave.go`, `account.go`'s `RunLock` |

## Decisions

1. **Every change of the mesh goes through P2-A's writer.** Appends (name, owner, revoke, lock, a self-revoke on
   leave) and each received records line use `commit_mesh`; a token join and an adopt use `replace_mesh`. A records
   line that adds nothing commits nothing. A served join checks membership, burns the invite and signs the admit inside
   one commit closure (Go holds the store's lock across the three), so the D7a check and the burn cannot interleave
   with another commit. Lock order: admission lock, mesh writer, invite book, state lock.
2. **D7a on transitions.** A sync batch, a join or an adopt whose result binds an account or locks the mesh commits
   nothing and fails the node closed (P2-A's rule); the sync then closes 4507 (not kept). `lock on` would sign such a
   record locally, so the op refuses it before any effect (`LOCK_ON_REFUSED`) instead of failing the node closed;
   `lock off` signs as Go does. The user's brief moved `lock` (op and verb) to this lane from P2-G.
3. **Go's save-failure rule.** A merge whose save fails stays in memory and published (a received revoke takes
   effect), the session closes 4507 so the peer does not count it taken, `ls` shows `saveError`, and the next
   responder `done` retries the save first. A local append whose save fails returns the error to the op as Go's
   `Append` does (the record stays in memory and is retried). A join or adopt whose save fails changes nothing.
4. **Bound invites stay refused.** The server's guard routes every bound line away from `invite`; the `invite` handler
   checks the raw line again (`is_bound_op`) and answers `unknown op "invite"`, so a request carrying `subject`,
   `mintId` or `expiresAt` (even null) never becomes a plain invite. Bound entries a Go node left in offers.json are
   kept, settled as Go settles them, and admit only their subject.
5. **Ports instead of other lanes' internals.** `MemberDialer` (P2-D) opens the confirmed `mesh` session of a push
   and the kind 0x03 session of a token join; until it is wired, a push answers each member `error: goat2-pen-rust
   cannot open sessions to members yet ...` and a token join fails with that text (no fake success). In the other
   direction P2-D calls `Membership::serve_mesh` (with an optional `deferred` flag its admission handle's `keep`
   reads, set before the commit that revokes the peer itself, Go's `l.deferred`), `join_psk` and `serve_join`.
   `RelayHooks` (P2-C) gives the relays an invite carries, `forgetLearnedRelays`, `anyReplaced` and
   `noteMemberRelay`; without it, the configured relays.
6. **Pinned sessions, kept pools, a clean book swap, gated terminal steps** (review round 1). A sync session is
   pinned to the mesh it began in: once a join or adopt replaced the mesh it reads, sends and merges nothing more and
   closes 4401 (Go's session keeps the store it was given). A push is also pinned to the mesh it was
   asked in: its member must still be one of that mesh when the session starts, or it sends nothing (`STALE_PUSH`),
   and every session checks that its peer is a member of the pinned view before its hello. A records line that leaves the stored
   records as they were (its records only wait in the pool) is kept in place under the writer (no save, no
   publication), so they survive until their signer's admit promotes them; any line that changes the stored records,
   including a shared replay that adds none and drops some, goes through `commit_mesh` and its D7a check. A replacement fences the old invite book (it writes nothing more; an empty
   retired book serves the lookups), removes offers.json before the new mesh is saved, and only then replaces: if the
   invites cannot be removed nothing is replaced, and if the replacement fails they are written back, so a restart
   never finds the old mesh's invites beside the new mesh. Pushes dial nobody once the node failed closed; a token join
   checks the state after the admission barrier and before it sends its card, and registers its link with the
   admission gate (`Core::admit`, never closed by a view change), so failing closed cuts a read or card send already
   under way and the inviter burns nothing; leave checks the state after its push and again under the mesh writer (which the
   fail-closed transition takes) before it deletes the keys. The start's invite prune runs in the lane task's start, which the
   daemon calls under `daemon.lock` and before it reports ready, so a second daemon on a running home writes nothing.
7. **CLI.** Verbs talk only to a Rust daemon over P2-A's checked connection. `join` needs a running daemon: Go's
   offline join plus a background `up` is impossible before Phase 4 (D6), so the verb says how to start one. `leave`
   never removes a service (D6; mode `none`). `invite --ttl` parses Go durations with a string flag (its `-h` line
   reads `-ttl string (default "10m0s")` where Go prints `-ttl duration (default 10m0s)`). The members `join` prints
   come from a fresh `ls` (P2-A's printer), not from the join's own answer.

Not ported, by design: `traffic.report` (it writes into the traffic window P2-D owns; the proto decode exists),
`relays` (P2-C), periodic background sync (`SyncEvery`, off in Go with no CLI flag), the account steps of leave,
revoke and replace (D7a refuses every home with account state), `refreshMDNS`/`checkAddrs` after a replace (P2-F),
known_hosts (P2-I).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a0a91478` | P2-B thread | membership lane, five CLI verbs, `tests/p2b_*.rs`, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/a0a91478`, base `ac4529f02a` (macOS, Go oracle built from this checkout):

- Final head (see the PR), after the last review fixes: `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0: node lib 8, `failclosed` 7, `lanes` 6,
  `switch` 5, `p2b_membership` 20, `p2b_go_parity` 1; CLI lib 9 (new: Go duration parsing, `Resolve`),
  `checked_client` 2, `control` 3, `oracle` 1, `t3_control` 3.
- `tests/p2b_membership.rs` (20 tests; real control socket, three nodes in one process, an in-memory dialer in P2-D's role with
  the responder's admission through `Core::admit` and the join PSK checked against the token): invite `--wait` then
  join answers `admitted`; a second join is pushed to the first joiner before it returns; rename and push are taken by
  both members; revoking B closes the handles A and C admitted for B with `NotMember`, the revoke reaches C, B's later
  pushes are `refused`; four bound-invite line shapes answer `unknown op "invite"` with no offers.json; a sync batch
  carrying a revoke of A and a lock-on fails A closed (session closed 4507, admitted handle closed `FailClosed`,
  mesh.json byte-equal, A still a member, mutating ops refused); adopting a locked joined set fails the node closed with
  mesh.json unchanged; a merge on an unwritable home is published, answered 4507 and shown in `saveError`, then taken
  once the folder is writable; a join on an unwritable home leaves the old view and mesh; `lock on` refused with no
  record, `lock` off signs once; a waited invite that expires answers `{"t":"expired"}` with the expiry written first; `leave` answers `{"results":null}`, stops with `Left`, deletes the four files and
  writes `left`. Review round 1 added: a record sent one line before its signer's admit is pooled and promoted
  (in memory and on disk); a session waiting for its peer's hello when the node joins another mesh sends nothing of the
  new mesh and closes 4401; when offers.json stays readable but cannot be removed the join is refused and mesh.json and
  offers.json on disk are still the old pair; when the new mesh cannot be saved the old invites are written back; a
  successful join leaves no old invite on disk or in memory; a push whose dial was held open while the node revoked
  its peer and joined another mesh sends nothing (`STALE_PUSH`) and the peer's records are unchanged; a token join
  whose node fails closed during the dial sends no card and the inviter's invite stays live; a card send held on a slow link is cut when the joiner fails
  closed (the inviter admits nobody); a second daemon on a running home is refused at `daemon.lock` with offers.json
  byte-equal (its expired invite not pruned); a resent lock-on that relocks a shared mesh by dropping its unlock (no
  record added) fails the node closed with mesh.json byte-equal; a leave whose first dial fails the node closed keeps identity.json and writes no `left`, and a
  failed-closed node's pushes dial nobody; a member's own leave is taken with its session kept open until the done (the
  gate closes nothing); a used token is refused with Go's 4401 text and the joiner's mesh is unchanged.
- Mutation proofs (each reverted after): abandoning pool-only commits makes the pool test fail (X admitted, its
  rename lost: `node-x`); dropping the session pin makes the stale-session test fail (1874 bytes of the new mesh
  sent); skipping the write-back of old invites fails the replacement test; removing the
  session's start check makes the held push report `taken`; removing the join's fail-closed gates lets the inviter burn
  its invite; treating a drop-only merge as pool-only, pruning at install, or releasing the join link's registration
  each makes its test fail.
- `tests/p2b_go_parity.rs`: a home founded by Go (`up --foreground --name t3node --relay https://relay.example
  --owner "T3 Owner"`) and its copy served by Rust answer byte-equal (pid, `updatedAt`, `expiresAt` masked) to
  `name` (invalid, same, new), `owner` (invalid, same, new), `revoke` (unknown, compromised unknown, self), `push`,
  `adopt`, `join` (two bad tokens), `lock` off twice, `reconnect`; `invite` byte-equal but for the random token;
  `leave` byte-equal with the same files left in both folders and both daemons ending.
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings` and
  `cargo fmt --all --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata ... | python3 scripts/check-layers.py` -> `ok, 73
  crates, 0 without a layer, 0 layer violations`. `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000`
  133 / 134, unchanged by this lane: the base already holds 133 (merges after P2-A's 132), no P2-B file passes 1000
  lines (largest `membership/join.rs`, 502) and the five verb files were 10 lines on the base.
  `node scripts/check-discipline.ts` (base `origin/goat2`) -> 0 findings. `git diff --check` clean.
- NOT RUN: the node's tests on native Windows (they are `cfg(unix)`; P2-A Open Gap 4). NOT RUN: a session over real
  Noise and relays (P2-D's dialer; G2 after integration).

## Review

Code review round 1, Codex `gpt-6.3-astra` (high reasoning, default tier), on `4c7f83e85e`: CHANGES REQUESTED,
4 P1, all accepted and fixed (Decision 6): pool-only merges were discarded (`mesh/store.go:247-279`,
`shares.go:221-243`); a session read the replacing mesh (`accept.go:281-294`, `sync.go:164-210`); a replacement whose
offers.json removal failed left the retired old book serving lookups (`ops.go:285-311`); push and leave ignored a
fail-closed transition after they began (`push.go:70-119`, `ops.go:83-132`). Its P2/P3 items were taken too: config
saves are serialized (`cfgSave`), invites are pruned at start (`daemon.go:678`), the CLI `join` creates no identity and
clears no left marker (the daemon joins), the join record budget counts null entries as Go does, and the self-revoke
and negative paths have tests.

Code review round 2, same reviewer, on `c2ddf5fd09`: CHANGES REQUESTED, 3 P1, confirmed the pool and push/leave
fixes. All taken (Decision 6): offers.json was removed only after the replacement, so a readable but undeletable file
could survive a restart beside the new mesh (`ops.go:281-311`, `accept.go:73-81`); a dial pending across a
replacement pinned the new mesh (`push.go:165-170`, `accept.go:211-218`); a join kept dialing and sent its card after
the node failed closed (`ops.go:208-231`, `mesh/join.go:300-305`). P2s taken: the start prune runs before the daemon
serves, and pool-only lines no longer save or set `saveError`. P3 left: `invite --ttl` with an invalid value prints
Go's error line without Go's flag usage after it.

Verification of the round-2 fixes, same reviewer, on `5a060c9e09` (narrow, as P2-A did: AGENTS.md allows two full
rounds and the lane brief requires 0 P0 and 0 P1 from this reviewer): confirmed the held dial and the replacement and
restore paths; CHANGES REQUESTED for 3 P1 in the fixes, all taken (Decision 6): a drop-only shared replay was kept as
pool-only and skipped D7a (`mesh/shares.go:102-107,221-245`; the store's `state_d7a` fixture); the start prune ran
before `daemon.lock` (`daemon.go:657-678`); the join link was not registered with the gate (`mesh/join.go:289-305`).

Second verification, same reviewer, on `2e89843203`: **APPROVE**, 0 P0 and 0 P1; drop-only changes go through
`commit_mesh` and D7a, the start prune runs after `daemon.lock` and before ready, and the join link is registered for
its whole session. Two P2s are fixed forward (Open Gaps 5 and 6).

## Open Gaps

1. Integration (one PR after the five lanes land): `daemon.install(&MembershipLane::new(opts))` in
   `goat2-pen-cli/src/verbs/up.rs`, with P2-D's `MemberDialer` and P2-C's `RelayHooks` in `opts`, and P2-D calling
   `serve_mesh`, `join_psk` and `serve_join` for admitted `mesh` and `join` streams (its admission handle's `keep`
   reads the `deferred` flag).
2. `traffic.report` goes to P2-D with its traffic window.
3. P2-A's `ls --until-revoked` can use `verbs/revoke.rs`'s `resolve` now.
4. Bound invites (`invite.cancel`, `invite.status`, `invite.ack` and the bound fields) and `lock on` wait for P2-G.
5. (P2, review) A drop-only shared replay that passes D7a but whose save fails is published without raising the set's
   change count (the proto set counts additions only), so `retry_save` does not see it as unsaved; the next change or
   the store's merge rule writes it. Fix in the proto crate's `merge` (P1-B's file) or by marking the file unsaved.
6. (P2, review) The gate closes a join link from a spawned task, so `failing_closed_cuts_a_join_send_under_way`
   proves that the close lands before the held send resumes; a send that resumes first in the same instant is not
   covered.
7. (P3, review) `invite --ttl` with an invalid value prints Go's error line without the flag usage Go prints after it.
