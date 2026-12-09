# TS-1: Pen direct modes off, tailnet and lan

Lane: part8 TS-1 (Tailscale and Pen 2 coexistence, stage 1). Branch `goat2_part8_ts1_pen_tailnet_3mode` from
`origin/goat2` `fb44541de7`. Design: [pen-lan-off.md](../pen-lan-off.md), section "Tailscale and Pen 2 coexistence,
stage TS-1".

## Problem

`lan: bool` held two choices at once: the wildcard LAN listener with mDNS, and direct connections over the tailnet. With
it off Pen ran no listener, so it stopped publishing its Tailscale addresses and every tailnet peer and phone went
through a relay.

## Decisions

- Three modes on op `direct.set` (Pen contract v1.16, feature `direct.mode/1`): `mode` wins over `lan`; neither means off.
  The host sends both (`lan` true only for lan), so an older Pen goes relay only for tailnet instead of opening the
  wildcard.
- Tailnet binds one listener per Tailscale address and filters virtual interfaces by name (bridge, docker, veth, br-,
  virbr, vmnet, vboxnet, cni, flannel, cali, podman, lxc, lxd, awdl, llw, anpi) and non-Tailscale `utun` (MTU other than
  1280). The same filter now picks the Tailscale addresses advertised in lan mode.
- Backend listeners and advertised endpoints are separate functions (`backendListeners`, `advertisedEndpoints`); an
  address is advertised only when a listener serves it.
- Interface changes in tailnet mode settle for 15 s (checked every 5 s) before the listeners and the signed record follow.
- `pathrace.ForgetNodeRelayWinner` runs for every member when the listeners come on from none.
- Settings: `HostSettings.directMode` is optional; `lanConnections` stays the "migration decided" marker and follows the
  mode. `directMode` is a person-only key on the settings surface (44 keys, 25 person-only).

## Verification

Failing first: the new Go tests (`pen/internal/daemon/direct_mode_test.go`, `pen/internal/pathrace/forget_winner_test.go`)
did not compile before the change (`undefined: DirectModeOff`, `undefined: ForgetNodeRelayWinner`).

- `go test ./...` in `pen/`: all packages pass except two that are not in this change:
  `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` fails the same way on unmodified `origin/goat2` on this Mac, and
  `pen/mobile TestPushClientRelayEndToEnd` failed once with "stale timestamp" and passed 3 of 3 reruns.
- `go test -race -count=3 ./internal/daemon -run 'Tailnet|DirectMode|DirectSet'`: ok.
- `cargo check --workspace --all-targets --locked`: ok. `cargo test --locked -p goat2-contracts -p goat2-mesh -p goat2-host-kit -p goat2-host-ports`: ok.
- Contracts regenerated with `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`.

## Review and delivery

- Review r1 (codex `xai/grok-4.7`, read-only): no P0/P1. P2 fixed in `7fb0abc45b` (status and snapshots read the
  listener and its mode under one lock). Open P3s: a Tailscale `utun` with a non-default MTU is skipped (fails closed);
  `direct` names only the first listener.
- PR #4702 against `goat2` (label `ui-screenshot-waived`), not merged.
- NOT RUN: a live check on a machine running Tailscale, full `cargo test --workspace`, Windows.
