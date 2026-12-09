# TS-3: Windows tailnet behind `tailscale serve`, and code join through a relay (option C)

Lane: part8 TS-3 (Tailscale and Pen 2 coexistence, stage 2). Branch `goat2_part8_ts3_win_tailscale_serve_relay_join`
from `origin/goat2` `158998a86c` (#4702, TS-1). Design: [pen-lan-off.md](../pen-lan-off.md), section "Stage TS-3".

## Problem

Windows is relay only (rule 3): Pen never listens beyond loopback, so TS-1's tailnet mode answered `failed` there, and a
code join could never reach a Windows machine (or any machine whose direct listener is off or firewalled): the new
machine had to dial the other one's direct port.

## Decisions

- Pen owns the Windows backend (`pen/internal/daemon/serve.go`): the listener, the `tailscale serve` route and the
  advertised endpoints change together under one lock, so the host only says `tailnet`. Tailscale's CLI runs through
  `hideWindow` (`CREATE_NO_WINDOW`), the same as `pen/internal/cli`.
- Protect existing, reject new: only a free port gets GOAT's route; exactly GOAT's forward is used; anything else on the
  port is refused with a diagnostic and left untouched. Ownership is a file (`tailscale-serve.json`) written before the
  add, so removal never touches a route the person made, even an identical one.
- Option C keys the relay rendezvous by a label both hosts compute from their own `tailscale status` (MagicDNS suffix
  plus the joined machine's Tailscale IPv4); no contract field changes on the host's `code_join_start` and no UI change.
  The rendezvous only delivers the node's nodeId and Noise key and then carries the unchanged code join session, so the
  SAS code, the accept and the confirm are those of a direct join. It admits `join-code` sessions only.
- The Add a machine lease opens the rendezvous on every platform; on Windows it opens nothing else.

## Verification

Failing first: the new Go tests (`serve_test.go`, `codejoin_relay_test.go`) and the Rust tests
(`the_rendezvous_follows_the_leases`, `code_join_relay_sends_the_label_and_reads_open_and_up`,
`both_machines_derive_the_same_rendezvous_label`) did not compile before the change (`undefined: serveConfig`,
`rendezvous_step`, `set_code_join_relay_on`, `own_rendezvous`). Mutation: `portState` answering `servePortFree` for a
foreign handler fails `TestWindowsTailnetNeverOverwritesAForeignServeHandler` in 5 of 7 cases.

- `go test ./...` in `pen/`: every package passes. `go test -race -count=3` on the new and affected daemon tests: ok.
- `cargo fmt --check`; `cargo clippy -p goat2-contracts -p goat2-mesh -p goat2-host-kit -p goat2-host-mesh -p goat2-host-core
  -p goat2-host --all-targets --locked -- -D warnings`: clean.
- `cargo test --locked -p goat2-host-kit -p goat2-mesh -p goat2-host-mesh` (host-mesh with
  `--skip a_short_write_can_be_followed_by_shutdown_at_once`, see below), `-p goat2-host --lib pen_lan`,
  `--test lan_lease_ws --test tailnet_peers_ws`: all pass.
- `pnpm check:ratchets`: no regression (`windows-visible-child` and `unlocked-spawns-and-pipes` unchanged);
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- NOT RUN: Windows (a real `tailscale serve`, its `--tcp=<port> off`, no console window), a real two-machine relay join,
  full `cargo test --workspace`. `goat2-host-mesh` `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once`
  (a Unix socket pair, code this branch does not touch) hangs on this Mac alone too; not checked on the base commit.

## Review

- r1 (codex `xai/grok-4.7`, read-only): no P0. P1 fixed: the owner file named one route and was taken as ownership of
  whatever port was decided next; it now lists routes and decides each on its own
  (`TestWindowsServeOwnershipIsPerPort`, which fails when "owned" means "a file exists"). P2 fixed: Tailscale Services
  handlers count as taken; rendezvous sockets share one pre-hello source. P2 accepted: the read and the change are
  separate CLI calls (a one-call race). P2 open: `d.direct.op` is held across CLI calls (up to 20 s), which delays a
  `direct.set` or shutdown but does not deadlock. P3 fixed: `direct.serve/1` only on Windows; a dot in the machine's
  own MagicDNS name. P3 open: `CodeJoinStarted` does not carry Pen's `path` (a contract change for TS-2).
