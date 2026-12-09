# Pen LAN address hygiene and diagnostics (W4-6a)

## Goal

With connections on this network turned on (`directMode: lan`), phones and LAN peers get only addresses that can
reach this machine: the real Wi-Fi or Ethernet address (the default route's first), never a WSL, Hyper-V, Docker,
VM, VPN, tunnel, APIPA or unplugged adapter's. A lan listener that nobody on the LAN can reach, or that cannot
bind, says why in status and snapshots with a machine-readable code. The default stays `off`; Windows stays relay
only.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `ae6a3d3094` (2026-12-09).
- Inferred from code at the baseline: `pen/internal/daemon/directaddrs.go` `directCandidates` (the
  `service.invite` answer feeding the pairing QR, and the `addrs` stream) took every `mdnsPrivateAddr` address
  of every up interface except link-local, sorted; `pen/internal/daemon/mdns.go` `mdnsRecord` took the same set
  including link-local, in interface order. Interface names and flags were not consulted (only `tailnetBindIPs`
  skipped virtual bridges). `crates/goat2-mesh/src/pen/invite.rs` `qr_direct_addrs` keeps the answer's order
  within each group and takes 4, so sorted `10.*`/`172.*` bridge addresses displaced the real `192.168.*` one.
- Observed now: a red test using only baseline APIs (`directCandidates`, `mdnsRecord` with vEthernet (WSL),
  Default Switch, docker0, wg0, APIPA and en0) fails on the baseline (four virtual phone candidates, five virtual or
  link-local mDNS addresses) and passes on the branch.

## Decisions

- Coordinator brief (2026-12-09): filter virtual, container, hypervisor, VPN, link-local, down and loopback NICs;
  prefer default-route Wi-Fi/Ethernet; self-probe before advertising; structured `direct_error`; never change the
  `off` default; touch only `pen/` (Rust optional, not needed).
- Link-local leaves the mDNS record too. This narrows the owner rule of 2026-12-04 (mDNS may carry link-local):
  no member dials link-local (`dialable`) and a phone candidate carries no zone, so those entries only took slots.
- The lan warning keeps `direct` as the listener's address and sets `directError` + `directErrorCode`, since the
  listener still serves Tailscale and configured addresses. Windows started with lan now reports `failed` with
  `windows_relay_only` at startup (it reported `off` before).
- Rust untouched: `crates/goat2-mesh/src/pen/snapshot.rs` ignores unknown members and already passes `directError`
  through to `host_status.lanConnections.directError`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4-6a-pen-lan-hygiene` | W4-6a lane | `pen/` LAN hygiene, contract v1.19, docs | see the PR (2026-12-09) |

## Verification Proofs

- `cd pen && go test ./...` -> all packages ok (baseline and branch).
- `GOOS=windows|darwin|linux go vet ./...` in `pen/` -> clean; `gofmt -l pen` -> empty.
- Red-first: the baseline-API red test above, failing on `ae6a3d3094`, passing on the branch.
- New tests in `pen/internal/daemon/lanaddrs_test.go`: mocked Windows, Linux and macOS interface tables, flag
  collection, default-route ranking, probe gate and cache, the real `/v1/node` probe (own node, another node,
  another program, a closed port), listen error codes per OS, `lan_no_address` and `lan_unreachable` in status and
  snapshots, Windows relay-only code.
- NOT RUN: a live lan run on a Windows machine (lan is refused there by rule 3, so only the code and texts change),
  and a phone pairing against a Docker/WSL host; the host and web suites (no Rust or TS change).

## Gate rounds (2026-12-09, codex xai/grok-4.7 xhigh, on 374387cbb5)

- A-Gate r1: one P1. A self-probe under way when the listener closed could store its failure after
  forgetLANProbes cleared the cache, so a new listener on the same port read as lan_unreachable for 45 s. Fixed: the
  cache has an epoch (bumped by forgetLANProbes) and probes take the caller's context; a verdict is stored only while
  both hold. Regression test TestAProbeUnderWayWhenTheListenerClosesStoresNothing fails with the epoch check disabled
  and passes with it. P2s taken: lanProbeFailed honors the TTL; CONTRACT.md op, status and snapshot schemas list
  directErrorCode; the text says mDNS runs no probe of its own and direct.set may answer before the first diagnosis.
  P2s left: host and web rendering of the lan warning (gap 1), default-route UDP dial under the mDNS update lock (a
  local syscall).
- C-Gate r1: test-only failures. The fake "other program" server replied before reading the request (flaky under
  -race), now http.Serve with a 404 handler; a probe stub counted into a map from parallel probes without a lock,
  now locked. Edge probe found overlay and cellular names kept: vxlan, geneve, macvtap, cbr, weave, ipip, vti, proton,
  cilium, wwan, wwp, rmnet now count as virtual. br0 and macvlan stay LAN (a Linux host's LAN address often lives on
  them). Real-NIC probe on a Linux lane VM: an RFC 1918 address on an enp*s* NIC passed.

## Open Gaps

1. Settings › Machines shows `directError` only while `direct` is `failed`, so the lan warning reaches
   `host_status` but is not rendered yet: a small web follow-up.
2. A Pen running inside a WSL2 guest still offers its NAT `eth0` address (nothing in the guest names it virtual).
3. The self-probe cannot see an inbound firewall; `lan_unreachable` covers only what a local probe can prove.
