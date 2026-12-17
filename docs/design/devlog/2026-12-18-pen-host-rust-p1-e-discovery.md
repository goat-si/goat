# Pen host Rust migration, lane P1-E: `goat2-pen-discovery` (mDNS, MagicDNS, directaddrs)

## Goal

Port Go's LAN and tailnet discovery leaves to `crates/goat2-pen-discovery` with Go as the oracle (Phase 0 blueprint
[`2026-12-18-pen-host-rust-migration-phase0.md`](./2026-12-18-pen-host-rust-migration-phase0.md), row "P1-E
discovery", class C3): the mDNS DNS-SD codec, advertiser, browser and mesh-filtered cache; MagicDNS name rules, a
Quad100 lookup with its own DNS message codec and the pinned TCP/TLS dial; the `addrs` stream answers. Done means
every packet Rust writes is byte-equal to Go's, Rust decodes Go's corpus to equal values, live multicast works both ways
against a Go child on Linux, and the MagicDNS and `directaddrs` vectors pass. The daemon wiring (direct listener,
LAN addresses, signed `addrs`) stays with P2-F.

## Baseline & Audit Evidence

- Base `goat2` at `62b313f8f6` (P1-0 scaffold #6279 merged; blueprint #6274). Observed: the crate held only owner doc
  comments; `Cargo.toml` already declares every dependency used here, so this lane changes no manifest or lock.
- Ported Go (read in full, at the base): `pen/internal/mdns/wire.go` (742 lines), `discovery.go` (1473),
  `pen/internal/magicdns/{magicdns,resolve,dial}.go` (634), `pen/internal/directaddrs/directaddrs.go` (131), the
  browse schedule and candidate rules of `pen/internal/daemon/mdns.go:18-23,368-420,514-590`, Go's
  `net/udpsock_posix.go:267-280` (multicast loopback off) and `golang.org/x/net/dns/dnsmessage` v0.60.0
  `message.go` (the parser `resolve.go` uses), `encoding/json` `decode.go`/`fold.go`/`encode.go` (Go 1.27).
- File ownership (lane brief): `crates/goat2-pen-discovery/**`, `pen/conformance-vectors/host/discovery_test.go` and this
  entry. `lib.rs` and `Cargo.toml` are unchanged (P1-0 owns the module list), so the modules grow sub-files under
  `src/mdns/`, `src/magicdns/` and `src/directaddrs/`.
- One file outside that list: `scripts/lib/os-side-effect-allowlist.ts` gets two entries, because `pnpm check:ratchets`
  (`os-side-effect-apis`) flags the new wildcard UDP binds and the multicast join, and
  [`os-side-effects.md`](../os-side-effects.md) "How to add a call site" asks for an entry naming the rule and the
  person action behind it (the same as the mobile transport's MagicDNS client entry). The file is in no lane's
  forbidden list; another Phase 1 lane adding its own entry merges as adjacent lines.

## Decisions

- **Vector files live in the crate.** The brief allows only `discovery_test.go` under `pen/`, so Go writes its JSON
  into `crates/goat2-pen-discovery/tests/vectors/discovery-*.json` (path relative to the Go package) and checks it byte for
  byte without `-update-host-vectors`, as `doc.go` describes for the other lanes. The blueprint row lists
  `discovery-*.json` beside the Go file; the stricter brief wins.
- **Go is copied where it is odd.** Examples kept on purpose and pinned by vectors: an upper-case instance name never
  matches a query by name (`FullInstanceName` keeps case, the query is lowercased); `dnsmessage` reads an A body's 4
  bytes and then skips the declared length; a CNAME answer gives `NotFound` because only records owned by the asked
  name count; `strings.EqualFold` lets U+212A match "k"; `encoding/json` member names fold case (and U+017F to "s"),
  the last duplicate wins, `null` leaves `v` unchanged and clears `addrs`.
- **Own JSON reader for `addrs`.** `serde_json` refuses lone surrogates and invalid UTF-8 that Go turns into U+FFFD,
  and cannot see duplicates or case-folded names, so `src/directaddrs/gojson.rs` implements Go's scanner, `unquote`,
  name folding and `appendString` (HTML escaping) for records of at most 1,024 bytes.
- **Multicast socket as Go opens it.** `MulticastTransport` binds 0.0.0.0:5353 with `SO_REUSEADDR` (plus
  `SO_REUSEPORT` on the BSDs), joins 224.0.0.251 and turns multicast loopback off, as `net.ListenMulticastUDP` does.
  Only the live test turns loopback on (both ends, Go through `x/net/ipv4`), so one host hears itself.
- **Shared-socket runtime.** `mdns::Discovery` is the Rust form of the daemon's `mdnsMux` plus `mdnsBrowseLoop`: one
  reader hands queries to the advertiser and responses to the browser; browse query at start and every 2 s + 30 s;
  re-announce at TTL/2; requery after a goodbye at most every 250 ms. `direct_candidate_urls` keeps the 8-URL cap.
- **Known differences from Go, recorded:** TXT-derived strings are Rust `String`s, an invalid UTF-8 byte becoming one
  U+FFFD (what Go's JSON output shows); two peers whose TXT differs only in invalid bytes would share a cache key here.
  The default TLS roots are Mozilla's (`webpki-roots`, chosen by P1-0) where Go uses the system pool. `std::net` has
  no zones, so zoned inputs do not exist on the Rust side. Go's `Context` cancellation is dropping the future.

## Port map

| Go | Rust | Constants |
|---|---|---|
| `mdns/wire.go` | `src/mdns/wire.rs` | port 5353, group 224.0.0.251, TTL 120, ≤ 8 questions, ≤ 32 TXT / 2048 bytes, legacy TTL ≤ 10, ≤ 128 records, ≤ 16 pointer jumps |
| `mdns/discovery.go` records, parser | `src/mdns/record.rs` | TTL clamp 240 s, ≤ 8 addresses, ≤ 16 caps, ≤ 256 peers |
| `Cache` | `src/mdns/cache.rs` | goodbye hold 1 s |
| `Advertiser`, rate limiter | `src/mdns/advertiser.rs` | burst 4, refill 2/s, 256 sources, re-announce TTL/2 ≥ 1 s |
| `Browser`, daemon schedule | `src/mdns/browser.rs`, `runtime.rs` | window 2 s, passive 30 s, requery gap 250 ms, 8 candidate URLs |
| on-link checks, `net.Interfaces` | `src/mdns/source.rs` | prefix cache 5 s; `getifaddrs` (Unix), `GetAdaptersAddresses` (Windows) |
| `ListenMulticastV4`, `MemoryBus` | `src/mdns/transport.rs` | |
| `magicdns.go` | `src/magicdns/name.rs` | 100.64.0.0/10, fd7a:115c:a1e0::/48, Quad100 100.100.100.100:53 |
| `resolve.go` + `dnsmessage` | `src/magicdns/resolve.rs`, `message.rs` | lookup 5 s, resend 1 s, name ≤ 254, ≤ 10 pointers |
| `dial.go` | `src/magicdns/dial.rs` | connect 5 s per address, TLS 1.2 minimum |
| `directaddrs.go` | `src/directaddrs.rs`, `directaddrs/gojson.rs` | ≤ 16 addresses, ≤ 1,024 bytes |

## Verification (observed on the lane's Linux host)

- `cd pen && go vet ./conformance-vectors/host/... && go test -count=1 ./conformance-vectors/host/...`: ok;
  `TestDiscovery{MDNS,Cache,Advertiser,MagicDNS,TLS,DirectAddrs}Vectors` pass, `TestDiscoveryLiveHelper` skips outside
  the live test. Corpus: 432 mDNS packets (32 hand-made malformed or edge cases, 400 seeded mutations), 44 build cases,
  12 cache scenarios (1,508 operations), 20 advertiser cases, 31 name cases, 26 lookups, 19 dials, and 27 + 10 + 548
  `addrs` cases (valid, encode, decode).
- `cargo test --locked -p goat2-pen-discovery`: 18 unit, 11 vector, 1 runtime and 5 timing tests pass; the 2 live
  tests are ignored.
- `cargo test --locked -p goat2-pen-discovery --test discovery_live -- --ignored`: 2 passed (Go advertiser → Rust
  browser and goodbye; Rust runtime → Go browser and goodbye, over real 224.0.0.251:5353).
- Mutations caught (each applied alone, then reverted): no HTML escape of `<`, goodbye hold 1.5 s, no U+212A folding,
  no TTL clamp in the parser, known-answer threshold TTL/2 + 1 (vectors); SNI left off for a caller config and a
  `null` element clearing a reused slot (vectors, after review); no one-second re-announce floor and a serve loop
  that outlives its last handle (timing tests).
- `cargo clippy -p goat2-pen-discovery --all-targets --locked -- -D warnings` and `cargo fmt --all -- --check`: clean.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings; `git diff --check origin/goat2...HEAD`: clean;
  `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `--manifests`: ok, 0 violations;
  `node scripts/check-ratchets.ts` (what `pnpm check:ratchets` runs): exit 0, no regression.
- NOT RUN: live multicast on macOS (no macOS host in this lane); it is `#[ignore]` and opt-in on any Unix.
  The compact-netmask read it would exercise is bounded by construction (copy at most `sa_len` bytes into a zeroed
  local), and Linux cannot produce a compact netmask.
- NOT RUN: a Windows build of `src/mdns/source.rs` (`GetAdaptersAddresses`): no Windows target with a C toolchain here
  (`ring`'s build script needs MinGW); the code follows windows-sys 0.61.2's signatures.
- NOT RUN: CI opt-in labels (`ci:rust-test`, `ci:rust-full`, `ci:pen`); the brief leaves labels to the coordinator.

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `62b313f8f6..6da399b84c`: CHANGES REQUESTED, 0 P0 and 2 P1,
both accepted and fixed:

- P1: `src/mdns/source.rs` read whole `sockaddr_in`/`sockaddr_in6` structs from `getifaddrs`, but Darwin hands out
  compact netmasks of only the rounded `sa_len` (Apple Libinfo `getifaddrs.c`). Now each structure is copied, at most
  `sa_len` bytes on the BSDs, into a zeroed local of its family's size; the netmask is read in the address's family;
  a non-contiguous mask is skipped, as Go's `ParsePrefix` of `IPNet.String` skips it.
- P1: the Windows path walked the buffer after three `ERROR_BUFFER_OVERFLOW` results. Now only a buffer that
  `GetAdaptersAddresses` filled successfully is walked, exhaustion returns no prefixes, and a unicast address is read
  only when `iSockaddrLength` covers its family's struct.

P2 and P3 fixed forward in the same pass: a failed or cancelled `Advertiser::start` clears the running mark; the
serve loop holds the advertiser weakly, so dropping every handle ends it; a dropped `Discovery` stops its reader;
receive loops pause 10 ms after a socket error instead of spinning; a repeated `addrs` member reuses Go's slice
(`null` keeps the old element, growth doubles); `dial_tls` always sends SNI, even for a caller config with
`enable_sni = false`, and the TLS test now reads the server's ClientHello; the scripted resolvers' wrong ids are the
query id's complement, never a fixed id that could match; new timing tests isolate the rate limiter, the 8-URL cap,
the UDP resend and the re-announce interval. Kept as recorded differences: decoded mDNS names are Go-lossy text
(equal to Go after `NormalizeName`, which every comparison applies); a handler's send is not interrupted by `stop`
(UDP and memory sends do not block).

Round 2, same reviewer, on `3aa73ffb5a`: APPROVE, 0 P0 and 0 P1; both unsafe-read fixes verified. Its two P3s were
taken before the push (the resend test asserts at least three sends; each TLS case reads its ClientHello within a
bound). Open P2s, fix forward: a concurrent `stop` and restart of one `Advertiser` could let an earlier start clear a
later run's mark (a generation counter would close it); a pending send can delay shutdown by its own duration; the
invalid UTF-8 label bytes noted above.

## CI fix: Go-version-independent vectors (2026-12-18)

`PR Pen (Go) (opt-in)` on `585deed00e` (run 50158608419, Go 1.26.0 from `pen/go.mod`) failed
`TestDiscoveryMDNSVectors`: `discovery-mdns.json differs`. Observed cause: the lane machine wrote the vectors with Go
1.27.4, and `encoding/json` writes a string's invalid UTF-8 bytes differently by version (the escape `\ufffd` with Go
1.26.0, the raw U+FFFD character with Go 1.27.4). `GOTOOLCHAIN=go1.26.0` regeneration changed exactly the 63 lines whose
strings came from malformed packets (`Bad\xffName`, fuzzed labels and TXT). Fix: the Go test turns every string it
writes into valid UTF-8 itself (`discoveryText`: one U+FFFD per invalid byte, TXT keys taken in raw key order), so
`encoding/json` never sees invalid UTF-8. The vector files are unchanged byte for byte, and Go 1.26.0 and Go 1.27.4
now write the same bytes. The run's earlier `PR Fast Gate` failure (run 50158262919) was its Fast jobs being
`cancelled` when the labelled run superseded it.

- `GOTOOLCHAIN=go1.26.0 go test -count=5 ./conformance-vectors/host/...` and the same with Go 1.27.4: ok.
- The CI job's commands with Go 1.26.0 in `pen/`: `gofmt -l .` empty, `go vet ./...` ok, `go test -count=1 ./...` ok.
