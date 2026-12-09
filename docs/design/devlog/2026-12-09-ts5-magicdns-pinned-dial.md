# 2026-12-09 Part 8 TS-5: MagicDNS pinned dial (Pen)

Lane: goat2_part8_ts5_magicdns_pinned_dial. Base: origin/goat2 d57f890b24.

## Plan (P)

Problem: Pen's direct and code join dials accept only IP literals. A tailnet peer is often known by its MagicDNS name
(`studio.tail1234.ts.net`), and resolving that name with the system resolver can send the lookup to a public or LAN
DNS server and be answered with a public, LAN or loopback address (DNS rebinding), which turns the join into an SSRF.

1. `pen/internal/magicdns` (new):
   - `ValidName`: lowercase, trailing dot dropped, at least `<node>.<tailnet>.ts.net`, LDH labels 1-63, <= 253 bytes.
   - `Tailnet(ip)`: 100.64.0.0/10 or fd7a:115c:a1e0::/48, after Unmap, no zone.
   - Lookups only through Tailscale's resolver 100.100.100.100:53 (Go resolver with `Dial` forced there); a down
     tailnet fails the lookup, nothing falls back to system DNS.
   - Every answer must be a tailnet address; one outside address fails the whole lookup (rebinding refused). An empty
     answer fails.
   - `Dialer.DialContext` dials the checked IP literal, tries the answers in order, each bounded by a timeout, and
     returns ctx's error on cancel.
   - `Dialer.DialTLSContext`: pinned dial, then TLS with `ServerName` = the MagicDNS name (SNI and certificate
     check on the name); the conn is closed on a failed handshake.
2. Code join wiring (`pen/internal/daemon`): `join.code` `address` may be `<name>.<tailnet>.ts.net:<port>`.
   `/v1/node` and the client WebSocket both dial through the pinned dialer (new `relay.DialDirectVia`), so the
   WebSocket never resolves the name with the system resolver. IP literals keep today's rules. `status` lists
   feature `join.code.magicdns/1`; CONTRACT.md "Code join" and "Versions" updated.
3. Hosted Web HTTPS origin contract (`https://<node>.<tailnet>.ts.net`): proposed not applicable now. The host's HTTP
   guard is loopback only and the hosted web reaches the host as `http://goat2.pen` through Pen's E2EE session
   (`apps/web/src/hosted/hostedHttp.ts`). A ts.net origin allowlist in the guard would widen it while no surface
   serves the hosted web over tailnet HTTPS. Left to the slice that adds such a surface; no Rust crate touched.

Out of scope: `crates/goat2-host-core/**`, goat2-memory, goat2-host-memory, `apps/web/src/host/**`,
`packages/goat2-client/**`, and the GOAT host sending names in `code_join_start` (the Rust contract keeps refusing
names; follow-up).

Verification plan: `go vet ./...`; `go test -race -count=3` on magicdns, daemon (code join), relay;
`pnpm check:ratchets`; `node scripts/check-discipline.ts origin/goat2 HEAD`.

## Audit (A), gpt-6.1-terra xhigh: FAIL, resolved in the build

- P1: `net.Resolver` with PreferGo and a custom Dial may read the hosts file before DNS and applies search
  suffixes. Resolved: the build has no `net.Resolver`; `magicdns.Resolver` sends absolute A/AAAA queries to
  100.100.100.100:53 itself (UDP with resend, TCP when truncated, `golang.org/x/net/dns/dnsmessage`), checks id and
  question, fails on any query error (no partial answers) and has no fallback server.
- P1: not reachable from GOAT. `crates/goat2-contracts/src/code_join.rs` refuses names,
  `crates/goat2-host-core/src/core/commands/execute_11_13.rs` parses an `IpAddr`. host-core is outside this lane's
  boundary, so this slice ships as the Pen side prerequisite: the `join.code` op, its contract text and feature
  `join.code.magicdns/1`, which a host checks before sending a name. Host wiring is the follow-up.
- P2: resolve once and pin every socket. Done: `Dialer.Pinned` serves the `/v1/node` read and the client socket
  (`relay.DialDirectVia`), only for exactly `name:port`, and checks the addresses again.
- P2: DNS policy failures. An answer outside the tailnet ends the join without the rendezvous; an unreachable resolver
  or listener still falls back. The rendezvous label is the host's, never derived from the name.
- Unit 3 not applicable: the reviewer agrees (`hostedHttp.ts` uses `http://goat2.pen` through Pen; the guard is
  local). A future Serve HTTPS surface takes an exact configured origin, never a blanket `*.ts.net`.

## Build (B)

- `pen/internal/magicdns`: `magicdns.go` (names, ranges), `resolve.go` (DNS client), `dial.go` (Dialer,
  Pinned, DialTLSContext with SNI = the name).
- `pen/internal/daemon/codejoin.go`: names in `validateCodeJoinAddress`, resolve-once pinned `codeJoinDirect`,
  no rendezvous after `ErrNotTailnet`. `daemon.go`: `magicDNS` test hook. `boundinvite.go`: feature.
- `pen/internal/relay/socket.go`: `DialDirectVia`.
- `pen/protocol/CONTRACT.md`: "By MagicDNS name (v1.18)" and the v1.18 row.
- Failing first: the four daemon tests in `codejoin_magicdns_test.go` failed on the unwired code with
  "address must be an IP address and port" and pass after the wiring.



## Check (C), gpt-6.1-terra xhigh on 11233ee10a: FAIL, resolved

- P1: an `ErrNotTailnet` in one family could be lost behind the other family's error and let the join try the
  rendezvous. Fixed: `Resolver.Lookup` waits for both queries and `ErrNotTailnet` wins; test in
  `TestLookupErrors` (failed on 11233ee10a, passes now).
- P2: a truncated TCP answer was accepted. Fixed in `parseAnswer`; test in `TestLookupTruncatedFallsBackToTCP`
  (failed before, passes now).
- P2: a cancel could be undone by a later read deadline. Fixed: UDP checks `ctx.Err()` after every deadline it
  sets; TCP registers the cancel cut after its deadline.
- P1 "app wiring missing": not taken as a blocker, recorded for the owner. The Rust `code_join_start` contract still
  refuses names, so the GOAT app cannot send one until the host slice changes it; that is the switch. The host slice
  needs `crates/goat2-host-core/src/core/`, which this lane may not touch. The Pen op is complete, tested and in the
  contract (feature `join.code.magicdns/1`), not a stub. Follow-up: contracts + host-core accept a MagicDNS address
  when the node lists the feature.
- GOAT 1 also advertises a Tailscale Serve HTTPS MagicDNS endpoint (`apps/desktop/src/backend/tailscaleEndpointProvider.ts`
  on `origin/dev`); that is the Hosted Web surface judged not applicable in unit 3.
