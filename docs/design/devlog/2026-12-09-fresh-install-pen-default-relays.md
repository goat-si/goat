# Fresh install Pen default relays and the halted invite deadlock

## Goal
A brand-new GOAT 2 install (local host, signed in, Direct Connection "Off (relay only)") can press
"+ Connect device" and get a pairing QR, instead of `InviteError::NoPath` ("this machine has no relay a
phone may dial and no private or Tailscale address"). Existing Nightly .2 installs recover on the next
start with no CLI step. A person who removed every relay on purpose keeps zero relays.

## Baseline & Audit Evidence
Baseline `origin/goat2` 0fc24d50e7 (2026-12-09). Reported: a Nightly .2 user hit NoPath on a fresh
install. Inferred from reading code at the baseline:

- Bug A. The host's Pen supervisor starts `goat2-pen up --foreground --service --zero-relay-anonymous`
  with no `--relay` (`crates/goat2-host/src/pen_supervisor.rs:419`). `startConfig` keeps an empty relay
  list (`pen/internal/cli/startconfig.go`), and relay recovery only applies to a node with at least one
  configured relay on the channel list (`pen/internal/daemon/relayrecovery.go` `relayPlan`). Nobody else
  seeds relays (no `relay add`/`op relays` from the host or desktop), so the node never opens an uplink,
  signed in or not, and `Phones::create_invite` has no relay to put in the QR.
- Bug B. While the zero-relay gate holds a signed-out node's uplinks, `startUplinks` sets `d.slots = nil`
  and `publishRelaysLocked` publishes `relays: []` (`pen/internal/daemon/daemon.go`), against
  `pen/protocol/CONTRACT.md` "Snapshot watch" ("relays lists the configured relays") and "Status" ("a
  halted node reports its halt reason as every relay's uplink"). The host builds `NodeInfo.relays` from
  that list (`crates/goat2-host/src/pen_service.rs` `node_info`), so `create_invite` with direct off
  ends in NoPath and cancels the invite, although the invite itself is what makes `reach.go` open the
  uplinks (`phoneReachable`).
- Consumers of snapshot `relays`: only `node_info` (URLs) in Rust; `uplink` is parsed but unused.
  Status `relays` feeds `goat2-pen up`'s `sameRelays` check, `printStatus` and the dashboard.

## Decisions
- A: `goat2-pen up --default-relays` (only the host supervisor passes it): when config.json has no
  relay and no `relaysOff` marker, `startConfig` writes this build's channel list (`relays.List`).
  Plain `goat2-pen up` keeps its zero-relay meaning (CLI tests, direct/Tailscale-only nodes).
- A: `state.Config.RelaysOff` (`relaysOff`) records a deliberate empty list: `goat2-pen relay rm` of the
  last relay (daemon op `relays` with `[]`, which the dashboard also uses, or the offline edit). Setting
  any relay clears it; the daemon's reconnect copies it with the list.
- A, limit: a Nightly .2 node that emptied its list with `relay rm` before this change has no marker and
  gets the default list once on its next host-managed start; config.json cannot tell it apart.
- B: a halted node (anonymous, signed-out, account-deleted) with no uplink slot lists its configured
  relays with the halt reason as uplink, in snapshots and Status, as the contract already says.

## Branch
`goat2_fresh-install-pen-relays` from 0fc24d50e7.

## Verification
Pending.

NOT RUN: everything (plan stage).
