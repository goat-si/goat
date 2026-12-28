# Pen relay roles: standby dialing, standby uplinks and offline backoff

## Goal

A Pen node can name relays that only stand by. While a primary relay works, no dial and no uplink touches a standby
relay; when every primary is unusable, dials and uplinks move there by themselves and move back afterwards. A peer that
is simply switched off does not cause standby dials again and again, across every dial path, restarts and one-shot
commands.

## Baseline & Audit Evidence

Baseline `9c315f11d927b223ae4fc35f5f9b5aac4787c683`. Inferred from reading the code there:

- `crates/goat2-pen-net/src/pathrace/plan.rs`: later relays start 150 ms and fallback relays 250 ms after the first, so
  a healthy primary slower than that always shares the race with the others.
- `crates/goat2-pen-net/src/socket.rs` (`Racer`): dials every relay at once.
- `crates/goat2-pen-node/src/links/slots.rs`: keeps an uplink on every configured relay.
- `crates/goat2-pen-node/src/sessions/lane.rs`: `OfflineMemory` served `service` streams of `service.dial` only, and its
  reset key held the relay list of the single dial. Sharing it between paths that race different lists would have
  cleared it on nearly every dial.

## Decisions

- **A role belongs to a relay origin, not to a list.** `relay-roles.json` beside `config.json` holds the roles set on a
  machine (`goat2-pen relay add --standby <url>`); a compiled list may note `role=standby` in a line's comment, which
  older parsers skip. Config, invite and pairing formats are unchanged. No compiled list was changed: no relay is standby
  until one is marked, and an unmarked relay is primary.
- **One rule for both races** (`pathrace/standby.rs`): a standby relay waits until every other relay of the race failed,
  or 3.5 s. The relay-winner cache is untouched: it only skips the direct head start.
- **Uplinks** (`links/standby.rs`): 30 s without any primary uplink plus 0 to 10 s of jitter opens the standby uplinks;
  60 s with one closes them (1000). The spec allowed three failed reconnects instead of 30 s; those pass within seconds
  at the uplink's own backoff, so the time bound was taken. A node that lists standby relays only uses them as its relays.
  The board lists an idle standby relay with the uplink state `standby`.
- **Standby backoff** (`pathrace/standby_backoff.rs`, `standby-offline.json`): 60 s doubling to 3600 s per peer, on the wall
  clock because it outlives the process. Every use reads the file again, so the daemon and commands see each other's
  entries. An entry never ends later than one wait from now; an entry cut for that reason is written back, or a clock
  set back would hold the peer for as long as it was set back.
- **Order between processes.** A standby dial saves an entry with a random epoch before it starts, and reaching the peer
  removes the entry. A 4404 counts only while its epoch is still there, so one that is older than the peer's return
  changes nothing, whichever process it arrives in. A peer without an entry costs no write.
- **A file that takes no change.** The lock is tried once, because the code runs on async threads. Nothing is queued to be
  written later: a dial or 4404 that could not be saved leaves one 60 s wait in its own process, and a removal that could
  not be saved is tried again for the epoch it saw only.
- **During a primary outage only 30 s of that wait hold.** The peer opens its own standby uplink 30 to 40 s into the same
  outage, so an hour kept from an earlier offline period would hide it. A 4404 inside the wait does not double it.
- **`OfflineMemory`** now serves every dial of the node and the CLI's `pipe` and `forward`, and resets on the node's
  records and configured relays. The opener's per-dial switch is gone.
- A rendezvous for a code join includes standby relays only while the node's own standby uplinks are open.
- Closing standby or fallback uplinks also ends a renewal under way for them (`Links::retire_locked`). The fallback half
  is older than this change.

## Review

Round 1, independent, on `83d0b9e42d16`: three P1 findings, all fixed: a backoff write that went ahead without its lock,
a late 4404 that brought back a wait another process had cleared, and a renewal that outlived its standby uplink. Its P2
findings (clearing on a relay's pong, a role change that did not reach the node after a failed request, an unsaved table
replacing newer entries) are fixed as well.

Round 2, on `8f471e4a25e8`: three P1 findings in the first fix, all from one cause, changes queued in memory and replayed
on a file other processes had moved on. The queue is gone, and with it the wait for the lock on an async thread and the
unbounded life of an unanswered entry (P2). Two rounds are the limit, so this last fix has tests for each reported
sequence and no third independent review.

## Limits

- Invites, pairing codes and the phone clients carry plain URLs. A machine that joins through an invite, or a phone,
  treats a standby relay in it as primary unless its own build's list marks the relay.
- Closing the standby uplinks ends the sessions still running over them; their peers dial again and find the primary.

## Proofs

Recorded on the branch `fix/pen-relay-standby-role-uplink-hysteresis-and-offline-backoff`; the pull request text lists the
final commands and results.
