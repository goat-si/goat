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
  signed in or not, and `Phones::create_invite` has no relay to put in the QR. GOAT sign-in does not
  login-bind Pen (A-Gate), so the node also stays behind the zero-relay gate until an invite.
- Bug B. While the zero-relay gate holds a signed-out node's uplinks, `startUplinks` sets `d.slots = nil`
  and `publishRelaysLocked` publishes `relays: []` (`pen/internal/daemon/daemon.go`), against
  `pen/protocol/CONTRACT.md` "Snapshot watch" ("relays lists the configured relays") and "Status" ("a
  halted node reports its halt reason as every relay's uplink"). The host builds `NodeInfo.relays` from
  that list (`crates/goat2-host/src/pen_service.rs` `node_info`), so `create_invite` with direct off
  ends in NoPath and cancels the invite, although the invite itself is what makes `reach.go` open the
  uplinks (`phoneReachable`).
- Consumers of snapshot `relays`: only `node_info` (URLs) in Rust; `uplink` is parsed but unused.
  Status `relays` feeds `goat2-pen up`'s `sameRelays` check, `printStatus` and the dashboard; none of
  them treat `anonymous`/`signed-out` as up (A-Gate).

## Decisions
- A: the host sets `GOAT2_PEN_DEFAULT_RELAYS=1` (`GOAT2_DEV_PEN_DEFAULT_RELAYS` for Dev,
  `PenChannel::default_relays_env`) on the Pen it supervises; `goat2-pen up` reads it (or
  `--default-relays`), and `startConfig` writes this build's channel list (`relays.List`, the same files
  as Rust `allowed_relays`) into a config.json with no relay and no `relaysOff` marker. An environment
  variable because `pen_binary` may resolve an older goat2-pen on PATH, which would refuse an unknown flag
  and restart-loop (A-Gate P1). Plain `goat2-pen up`, `login` and service units keep zero-relay meaning.
- A: the whole channel list (three relays) is seeded; the QR names two, and relay recovery covers the rest.
- A: `state.Config.RelaysOff` (`relaysOff`) records a deliberate empty list: `goat2-pen relay rm` of the
  last relay (daemon op `relays` with `[]`, which the dashboard also uses, or the offline edit). Setting
  any relay clears it; the daemon's reconnect copies it with the list; `setRelays` saves when only the
  marker changes.
- B: the snapshot of a node halted by the gate (`anonymous`, `signed-out`) lists its configured relays with
  the halt reason as uplink; other halts (`account-deleted`, `stopped`, `left`) list none, because no
  invite reopens them (A-Gate P1). Status adds the same list when the gate dropped every slot.
- B: `configuredRelays` takes `cfgMu` inside `upMu`, the order `startUplinks` -> `relayPlan` uses
  (A-Gate P0: the first draft took them the other way in `relayStates`, which `status` calls without
  `relaysMu`).
- Limits: a Nightly .2 node emptied with `relay rm` before this change has no marker and gets the default
  list once on its next host-managed start. A node run by a launchd/systemd unit or the Windows logon task
  (`SERVICE_ARGS`, `service_task.go`) gets no seeding; the host's fresh install runs its own supervisor.

## Branch
`goat2_fresh-install-pen-relays` from 0fc24d50e7 (commits 6924a3b2eb, dcaaa32480, f6141ac5a0 and this devlog update).

## Verification
Observed 2026-12-09 on a Linux lane machine:

- Red first (fix reverted, test kept): `TestAGatedSoloHostListsItsHeldRelaysAndItsPairingInviteOpensThem`
  and `TestAHostStartGivesAFreshNodeTheChannelRelaysHeldWhileSignedOut` failed without the daemon change
  (status relays `[]`); `TestAHostStartSeedsTheChannelRelaysUnlessThePersonRemovedThemAll` (fresh and
  Nightly .2 cases) and the CLI test failed without the seeding line. All pass with the fix.
- New: `TestOnlyTheGatesHaltsListTheHeldRelays`; `relay rm` marker assertions (offline and running daemon);
  Rust `the_pen_node_starts_with_the_channels_default_relays` (fake goat2-pen records its call, bounded
  readiness wait) and `a_relay_held_by_the_zero_relay_gate_still_reaches_the_phone_invite` (contract test:
  the host already kept every URL, so it passes before and after).
- Existing `phones_tests` already prove an invite with a listed relay and no direct address succeeds
  (version 1 QR), which is the host half of the user's path once Pen lists the relay.
- `go test -race` on the new and gate tests: ok.
- Full runs on the final tree: `go test ./... -count=1` in `pen/` all ok, `gofmt`/`go vet` clean;
  `cargo test -p goat2-mesh -p goat2-host-mesh -p goat2-host-core` ok (177, 190, 1468 passed);
  `cargo test -p goat2-host --no-fail-fast` 1673 passed, 1 failed (`service_cli`, needs a systemd user manager
  this VM lacks; file untouched); clippy `-D warnings` on the four crates, `cargo fmt --check`,
  `pnpm check:ratchets`, `v1-lift --check` and `check-discipline` pass.
- Reviews: A-Gate and C-Gate by xai/grok-4.7 xhigh; every P0/P1 folded (lock order, account-deleted, flag vs
  older binary), plus C-Gate P2s (kept slots keep learned URLs in the snapshot; Status contract wording).

NOT RUN: a real end-to-end pairing against the production relays (it would open uplinks to them from a
test); the macOS/Windows host runs.
