# 2026-12-09 Part 8 TS-6: host code join by MagicDNS name

Lane: goat2 TS-6 host MagicDNS code join. Base: origin/goat2 24ce2b1db0 (after #4744, Pen CONTRACT v1.18).

## Plan (P)

Problem: Pen 1.18 takes `join.code` `address` `<node>.<tailnet>.ts.net:<port>` (feature `join.code.magicdns/1`), but
the host cannot send one: `code_join_start.address` is refused by the wire contract unless it is a canonical IP literal
(`crates/goat2-contracts/src/code_join.rs` `join_address`), and host-core parses an `IpAddr`
(`crates/goat2-host-core/src/core/commands/execute_11_13.rs` CodeJoinStart). The host also forwards any canonical IP
(public, loopback, link-local) and relies on Pen to refuse it.

Class C4 (network/SSRF boundary, wire contract widened).

1. `crates/goat2-host-api/src/code_join_address.rs` (new, pure, no I/O):
   - `CodeJoinTarget::{Ip(IpAddr), MagicDns { name, port }}`, `parse_code_join_address(&str)`.
   - IP form (unchanged shape: bare canonical literal, the host adds the channel's direct port): only Pen's allowed
     ranges, 10/8, 172.16/12, 192.168/16, 100.64/10, fc00::/7, mirroring `validateCodeJoinAddress`; IPv4-mapped IPv6,
     loopback, unspecified, link-local, multicast, public refused (`code_join_address_not_allowed`).
   - Name form: `<node>.<tailnet>.ts.net:<port>` exactly as Pen's `magicdns.SplitHostPort`/`ValidName`: lowercased,
     trailing dot dropped, >= 4 labels, LDH labels 1-63 with no edge hyphen, <= 253 bytes, port 1-65535 written without
     leading zeros, canonical output. Refusal codes: `code_join_address_malformed` (empty, whitespace/control, userinfo
     `@`, path/query/fragment, scheme, brackets, bad port, an IP literal with a port, a name without a port),
     `code_join_address_not_magicdns` (a DNS name not under `.ts.net`, or a name not of the form
     `<node>.<tailnet>.ts.net`), `code_join_address_not_allowed` (IP outside the ranges).
   - `MAGICDNS_FEATURE = "join.code.magicdns/1"`; `pen_features(status: &Value) -> Vec<String>` and
     `check_pen_supports(target, features)` -> `code_join_pen_too_old` (NotAvailable) for a name on a Pen without the
     feature; IP targets need no feature.
   - `CodeJoinAddressError { code(), reason() (InvalidRequest|NotAvailable), message() }`; the command error carries
     `details: {"refusal": <code>}` and an actionable message (e.g. "use the machine's Tailscale IP or update GOAT").
2. Wire contract (`goat2-contracts`): `join_address` keeps refusing at the wire only what can never be an address:
   accepts a canonical IP literal or `<host>:<port>` of 3..=259 bytes from `[A-Za-z0-9.-]` + `:` + 1-5 digits; schema
   regex/length and the doc comment updated; packages/contracts-rs regenerated (`GOAT2_CONTRACTS_BLESS=1`). Strict
   policy and refusal codes stay in host-api so the person gets an actionable command error.
3. `goat2-host-mesh` `CodeJoins::start` takes `CodeJoinTarget`: IP -> `ip:direct_port` as today; MagicDns -> first
   `status` on this machine's Pen, `check_pen_supports`, then `join.code` with `name:port` (canonical). No
   rendezvous for a name (the label needs the peer's Tailscale IPv4; tailscale status here has no DNS names per peer),
   `rendezvous_for` keeps taking an IpAddr. New `CodeJoinError::Refused(CodeJoinAddressError)` variant.
4. host-core: CodeJoinStart parses with host-api, maps `Refused` with details; net lines <= +26 (170287 now).

Tests (red first):
- host-api unit: valid names (case, trailing dot, max lengths), invalid (`evil.com:80`, `ts.net:1`, `a.ts.net:1`,
  `x.y.ts.net` no port, `:0`, `:01`, `:65536`, `user@x.y.ts.net:1`, `x.y.ts.net:1/p`, `http://x.y.ts.net:1`, spaces,
  `x.y.ts.net.evil.com:1`, `x.y.ts.net@evil.com:1`, unicode/punycode-looking, `-a.y.ts.net`, 64-char label, 254-byte name,
  `[fd7a::1]:1`, `100.64.0.1:47021`), IP range policy (127.0.0.1, 169.254.169.254, 0.0.0.0, 8.8.8.8, ::1, ::ffff:10.0.0.1,
  fe80::1, ff02::1 refused; 10/172.16/192.168/100.64/fd7a allowed), feature gating.
- goat2-host-mesh: scripted Pen: name + feature -> `status` then `join.code` with `studio.tail1234.ts.net:47021`; no
  feature -> refused, no `join.code` sent.
- goat2-host integration (`crates/goat2-host/tests/`): host with a scripted Pen control socket in its data dir:
  `code_join_start` with a name forwards it when the feature is listed and refuses with `code_join_pen_too_old` when not;
  a public IP and `evil.com:80` refused with their codes before any Pen connection.
- goat2-contracts: frame roundtrip accepts the name form; still refuses no-port name, whitespace, `@`, `/`.

Out of scope: the web UI entry for a name (the code join gate picks from `tailnet_peers_list`, which gives IPs); a
rendezvous for name targets.

Verification: cargo fmt --check; cargo clippy -p goat2-host-api -p goat2-host-core -p goat2-host -p goat2-host-mesh
-p goat2-contracts --all-targets -- -D warnings; cargo test -p goat2-host-api, -p goat2-contracts (code_join_contract,
generated), -p goat2-host-mesh code_join, -p goat2-host --test tailnet_peers_ws; pnpm check:ratchets;
node scripts/check-discipline.ts origin/goat2 HEAD.

## Audit (A), gpt-6.1-terra xhigh: FAIL, resolved in the plan

- P1: a name cannot be entered in the packaged app (the code join gate sends `tailnet_peers_list` IPs). Not taken in
  this slice: the coordinator scoped it to the Rust host (PR labelled `ui-screenshot-waived`). The host command is
  complete and tested through the host's command path; the UI entry for `<name>.ts.net:<port>` is the follow-up for the
  owner. Nothing in the UI sends a name today, so nothing changes for a person until that lands.
- P2: the wire limit must be 260 (253-byte name, trailing dot, colon, five digits). Done; boundary tested.
- P2: refusal codes the wire would swallow. The wire now refuses only empty, over 260 characters, control and line
  separator characters; everything else reaches the host and gets `details.refusal`.
- P2: feature gate coverage. Absent, null, non-array and mixed lists fail closed; a status error is unavailable; a Pen
  replaced by an older one after status refuses the name itself (test); IPs never ask for status.
- Port policy: any port 1-65535 with a name, as Pen's contract takes it. The name pins the dial to tailnet addresses
  at Pen, and the code on both screens authenticates the machine reached. IPs keep the channel's direct port.

## Build (B)

- `crates/goat2-host-api/src/code_join_address.rs`: `CodeJoinTarget`, `parse_code_join_address`, `CodeJoinRefusal`
  (codes `code_join_address_{malformed,missing_port,bad_port,not_magicdns,not_allowed}`, `code_join_pen_too_old`),
  `check_pen_supports`, `MAGICDNS_FEATURE`.
- `crates/goat2-contracts/src/code_join.rs`: `join_address` bounded shape; schema and packages/contracts-rs regenerated.
- `crates/goat2-host-mesh/src/code_join.rs`: `start` takes a `CodeJoinTarget`, reads Pen `status` before a name,
  `CodeJoinError::Refused`; `rendezvous_for` is None for names.
- host-core: `execute_11_13.rs` and `computer_use.rs`, net 0 production lines (170287 / 170313).
- Failing first: host-api tests did not compile without the module; contracts roundtrip refused the name frame; the
  three `crates/goat2-host/tests/code_join_magicdns_ws.rs` tests failed on the unchanged host (no `details.refusal`,
  `invalid_request` for the older Pen, the name refused); host-mesh tests did not compile against the IP-only `start`.

## Check (C), gpt-6.1-terra xhigh on ee90f267fa: PASS (no P0/P1), P2s fixed forward

- P2: a feature list with non-string entries passed. Now every entry must be a string; tests for `[feature, 3]` and
  `[feature, null]`.
- P2: schema `maxLength` counts characters, the deserializer counted bytes. Both count characters now; 260 and 261
  two-byte characters tested against schema and serde.
- P2: the integration test built `ClientFrame` directly. Its frames are decoded from JSON by the wire contract now and
  checked as refused to phones.

Verification on 8e69bdb192: `cargo fmt --all --check`; clippy `-D warnings` on goat2-host-api, goat2-host-core,
goat2-host, goat2-host-mesh, goat2-contracts (all targets); `cargo test -p goat2-host-api -p goat2-contracts` (all
pass, generated drift included); `cargo test -p goat2-host-mesh --lib` 190 passed; `cargo test -p goat2-host --test
code_join_magicdns_ws --test tailnet_peers_ws --test admission` all pass; `pnpm check:ratchets` exit 0;
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` (goat2-host-mesh) hangs on this Mac also
when run alone; `crates/goat2-host-mesh/src/pen_dial.rs` is unchanged by this slice. Windows/Linux runs, full CI, a
live two-machine tailnet join, the packaged-app UI (no UI change).
