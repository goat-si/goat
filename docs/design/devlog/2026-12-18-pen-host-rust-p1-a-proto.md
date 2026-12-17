# Pen host Rust migration, lane P1-A: protocol core and Go initiator to Rust responder

## Goal

Fill the host-only protocol modules of `goat2-pen-proto` that the Phase 0 blueprint
(`docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`, row "P1-A proto") assigns to this lane, over the
P1-0 facade (D3), so that later lanes (P1-C CLI, P2 node, P3 relay) build on pure, Go-pinned functions:

- `responder`: a sans-IO responder over `noise::ResponderHandshake` that closes, refuses, explains and confirms exactly as
  Go's `session.respond` (`pen/internal/session/session.go:449-579`), plus the kind and stream dispatch of
  `pen/internal/daemon/accept.go:46-147` as a pure route function.
- `pq`: policy values, `GOAT2_PEN_PQ` parsing, the `--require-pq` flag and the saved `pq-require` marker as one pure
  function (`pen/main.go:65-70`, `pen/internal/session/pq.go:58-72`, `pen/internal/cli/pqflag.go:15-52`).
- `challenge`: the uplink challenge answer (`pen/internal/relay/uplink.go:217-221`).
- `renewal`: `auth:<seq>:<token>` and the relay's `auth-ok` / `auth-no` lines (`pen/internal/wire/authrefresh.go`,
  `pen/internal/relay/uplink.go:560-617`, `pen/internal/relayserver/authrefresh.go:42-110`).
- `node_identity`: `identity.json` `{signSeed, noisePriv}` decoded as Go does (`pen/internal/state/state.go:276-301`),
  derived only through `identity::PenIdentity::from_seeds`.
- `tokens`: invite tokens v1/v2 (`pen/internal/mesh/join.go:19-125`) with Go's `net/url` host rules, bound-invite
  subjects and mint ids (`pen/internal/mesh/bound.go`), service-invite op fields and the PENSVC/1 delivery lines and
  identity lines (`pen/internal/daemon/services.go:54-86,346-485`, `identityline.go`, `clientops.go:440-512`).
- `control`: the control `Request` decoded with `encoding/json`'s rules, bound-invite op detection and validation
  (`pen/internal/daemon/boundinvite.go`), the registration holder ops (`clientops.go`), Go's error shape written as
  `json.Encoder` writes it, the op catalog, and the Rust-only additions of the switch contract.

Class C4 (wire protocol, authentication). Done means the PR is open against `goat2` with the gate below green on its head.

## Baseline & Audit Evidence

Baseline `goat2` at `62b313f8f6` (P1-0 scaffold #6279 landed). Observed by reading the files named above on that commit.

- The phone responder (`crates/goat2-mobile-transport/src/pen/noise.rs:988-1240`) holds the Noise state and the ML-KEM
  answer; it takes the PSK and the responder ephemeral as arguments after message 1, so the PSK can come from a callback
  after the payload is read (IKpsk2 mixes the PSK into message 2 only).
- Go's responder order (`session.go:466-511`): size and kind (4400), low-order ephemeral (4400), Noise read (4400), one
  JSON line with `v` 1 (4400), `rekey` absent or 65536 (4400), PQ require without an offer (4400, `PQ_REQUIRED`), then
  admission. A refusal is explained in message 2 only for kind 0x01 with `refusal` 1 and a `*session.Refusal`; every
  refusal then closes with its code (default 4401). The hybrid confirmation is classical record 0 of exactly 1088 bytes,
  then an empty hybrid record 0.
- The phone payload type drops `assertion` and `tempWebGrant` (blueprint, "What the phone's Rust transport already
  covers"); this lane cannot add them (`goat2-mobile-transport` is off limits). The route function therefore admits no
  account-assertion or temporary-web client; that work is the post-X-1 `SessionPayload` PR, then P2-H.
- The phone's `wire::relay_origin` parses with the WHATWG `url` crate, Go's `RelayOrigin` and `relayScheme` with
  `net/url` (`pen/internal/wire/wire.go:126-150`, `mesh/join.go:105-125`). They disagree on hosts such as
  `0x7f.1`, percent-escapes and non-ASCII hosts, so token validation gets its own `net/url` port, pinned by a Go corpus.
- `encoding/json` matches member names case-insensitively, keeps the last duplicate, ignores unknown members, decodes
  `null` into a non-pointer as "unchanged" and replaces invalid UTF-8 in strings; `serde_json` does none of these. The
  control `Request` and `identity.json` decoders therefore walk members in document order with Go's rules.

## Plan

Files (all owned by P1-A; `lib.rs`, `strictjson.rs`, `mesh/**` untouched):

| File | Content |
|---|---|
| `crates/goat2-pen-proto/src/responder.rs` (+ `responder/route.rs`) | `Responder` state machine: `read_message1` -> `Admission` (kind, remote static, payload, raw line, PQ offer, rekey); `decide` with `Admit::{Accept, AcceptJoin(psk), Refuse(code), Explain(reason)}` -> `Outcome::{Send(msg2) + Confirming, Close(code), ExplainThenClose(msg2, 4401)}`; `on_record` for 1 or 2 confirmation records; `HANDSHAKE_TIMEOUT` and `deadline(start)` as values; `raise_queue` (not for kind 0x04). `route(kind, payload, facts)` mirrors `accept.go` |
| `src/pq.rs` | `PqPolicy`, `parse_env`, `saved_marker_requires`, `effective(env, flag, marker)`, marker bytes, env name per channel |
| `src/challenge.rs` | `answer(identity, origin, challenge)` and `verify` for the relay side |
| `src/renewal.rs` | constants, `request`, `parse_request` (relay side), `parse_reply`, `ok_line`, `no_line`, `printable_reason` |
| `src/node_identity.rs` | `IdentityFile` decode with Go's JSON and base64 rules, `to_identity`, Go-shaped encode |
| `src/tokens.rs` (+ `tokens/gourl.rs`, `tokens/service.rs`) | `InviteToken` encode/parse per channel, `valid_relay_list`, `relay_scheme`, `relay_origin` on a `net/url` port; `Subject`, `valid_mint_id`; service invite op validation; PENSVC/1 line 1-3, MAC, identity lines |
| `src/control.rs` (+ `control/gojson.rs`, `control/holder.rs`) | `Request` with Go decode, `is_bound_op`, bound request/ref validation and expiry, holder ops and refusal lines, `error_line`, `unknown_op`, op catalog, `impl`/`continue`/`impl.yield`/`impl_unverified` |
| `crates/goat2-pen-proto/tests/proto_*.rs` | existing vectors 01/02/03/05 + identity/session/servicepair/service/stream/relay/token/login through the facade and the new modules; new `proto-*.json` corpora; live Go initiator to Rust responder |
| `pen/conformance-vectors/host/proto_test.go`, `proto-*.json` | Go generators/checkers under `-update-host-vectors`: responder outcomes of Go-made message 1s, tokens and relay URLs, control request decodes and error lines, PQ parsing, identity files, challenge answers |
| `pen/conformance-vectors/host/cmd/initiator` | Go fixture: `session.InitiateHandshake`/`Confirm` under a chosen policy over length-framed stdio, then records both ways, one JSON result line |

Verification (gate of the brief, run on the PR head):

- `cargo test --locked -p goat2-pen-proto`, `cargo clippy -p goat2-pen-proto --all-targets --locked -- -D warnings`,
  `cargo fmt --all -- --check`.
- `cd pen && go vet ./conformance-vectors/host/... && go test -count=1 ./conformance-vectors/host/...`.
- `python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets`, `check-discipline` on the diff, `git diff --check`.
- T4: Go initiator to Rust responder for kinds 0x01/0x03/0x04, initiator and responder PQ prefer/require/off, rekey on/off,
  refusals `unlisted`, `unregistered`, plain 4401, wrong PSK, PQ mismatch both ways.
- Recorded mutation: one PSK byte flipped in the join transcript is caught by the vector test.
- Independent review: Codex `gpt-6.3-astra` (high, default tier) on the plan and on the code, 0 P0 / 0 P1.

## Decisions

- P1-A-D1. Go is the oracle for every byte; where the phone facade's behaviour differs from Go (relay origin parsing,
  JSON member matching), P1-A ports Go's rule locally rather than editing the phone crate.
- P1-A-D2. Responder vectors compare decisions and close codes on Go-made message 1s, because Go's `session` package
  takes its ephemeral and ML-KEM randomness from `crypto/rand`; byte-exact message 2 is pinned by the existing
  deterministic transcripts (`01-noise-handshake.json`, `session.json`, `servicepair.json`), and the live T4 run proves
  Go accepts every Rust message 2.

### Plan audit round 1 (Codex `gpt-6.3-astra`, high, default tier, on `62b313f8f6`): 0 P0, 4 P1, all accepted

- P1: the frozen `ResponderHandshake` decodes the payload with serde into `SessionPayload` and drops the line, so a
  payload Go would take to admission (case-variant or duplicate members, `port` over 65535, `stream` null or missing)
  closes 4400 in Rust instead of reaching admission (usually 4401 in Go), and `assertion` / `tempWebGrant` are
  invisible. Fix: recorded as a known, fail-closed divergence (P1-A-D3 below) pinned by negative vectors that state both
  outcomes; the route function returns `Route::Client` with a doc rule that client and browser admission (P2-H) must not
  ship before the post-X-1 `SessionPayload` PR. No edit to `goat2-mobile-transport`.
- P1: `PendingResponderSession::confirm` needs both hybrid records before it authenticates the first, while Go rejects a
  bad classical record 0 at once (`session.go:567-579`). Fix: the Noise chaining key depends only on the DH outputs and
  the PSK, all of which the responder holds (its static and ephemeral keys, the initiator's ephemeral from message 1 and
  static from `remote_static`), so `responder` derives the classical receive key itself with HKDF-BLAKE2s, decrypts
  record 0 with the facade's `CipherState` the moment it arrives (4400 on a bad tag or a length other than 1088), and
  hands both records to `confirm` afterwards. The derivation is pinned by the `split*` keys of `01-noise-handshake.json`.
- P1: control coverage. Added: `traffic.report` (strict, five members, none null, `traffic.go:61-98`), the `join.code`
  follow-up lines (`codejoin.go:638-660`), and reply types for every op family, generic over the mesh payload types
  P1-B owns, including `service.dial`'s `ready` / `failed` (+`code`) / `busy` / `refused` envelopes
  (`servicedial.go:95-232`), all written with Go's encoder rules (HTML escaping, sorted map keys).
- P1: pairing QR v1/v2 encoder added to `tokens` (contract "Pairing QR"), round-tripped with the facade decoder over
  every valid payload of `03-relay-protocol.json`.
- P2 fixed forward: `Admit::AcceptJoin` takes the PSK as bytes, and a PSK that is not 32 bytes closes 4401
  (`session.go:535-538`); `Admit::Refuse(code)` carries 4429 and any other code; a receive deadline closes 4408 and a
  crypto failure keeps 4400; T4 gets a rekey-off case at the payload-size boundary (`session.go:338-348`), bounded
  readiness, a scrubbed child environment and no data home (the fixture needs none).
- P1-A-D3. Until X-1 adds the raw line to the facade, non-canonical message 1 payloads differ both ways: seven that the
  phone's `SessionPayload` rejects close 4400 in Rust and reach admission in Go, and five that Go refuses (a case-variant
  member Go reads last, an undecodable `assertion` or `tempWebGrant`) reach admission in Rust; a case-variant `stream`
  routes differently. Only a non-conforming initiator sends them (Go, the phone and the web client marshal canonical
  JSON). Both lists are pinned in `proto-responder.json` / `tests/proto_responder.rs`. Consequence: a node (P2-D) must
  not admit sessions through `responder` until X-1 gives it the raw, Go-decoded payload.

### Build notes (2026-12-18)

- The responder reproduces every transcript of `01-noise-handshake.json`, `session.json` and `servicepair.json` byte for
  byte through `responder::read_message1` / `Message1::answer_with` / `Confirming::on_record`, and
  `responder_split_keys` (chaining key only) equals each transcript's `splitKey*` values, which is what lets a hybrid
  record 0 be authenticated on arrival.
- `proto-responder.json` (171 Go cases) matches Rust in close code, message 2 presence and message 2 length for every
  case except the seven non-canonical payloads of P1-A-D3, which Rust refuses with 4400; the test fails if that list
  grows or shrinks.
- Work split: Codex `gpt-6.1-terra` (xhigh) took `tokens` and `control`. The `control` slice stopped twice with a
  partial result (scanner, encoder, bound-op detection, iterative drop); the rest went to a native subagent of the lead's
  own model, because Terra could not finish it in two attempts (AGENTS.md: say why when another model is used).

### Code review round 1 (Codex `gpt-6.3-astra`, high, default tier, on `e33d463b6e`): 0 P0, 6 P1, all accepted

- P1 responder payload decoding: besides the payloads Rust refuses, some non-canonical payloads reach admission in Rust
  and close 4400 in Go (a case-variant `V` or `Port` Go reads last, an `assertion` or `tempWebGrant` Go cannot decode),
  and a case-variant `stream` routes differently. The frozen facade exposes no raw line, so this cannot be closed in
  P1-A. Fixed by stating it as a blocker: P1-A-D3 and the `responder` module doc now say the difference goes both ways
  and that P2-D must not admit sessions through this responder before X-1; `proto-responder.json` gained the seven
  payloads, and `tests/proto_responder.rs` pins both lists (`RUST_REFUSES`, `RUST_ANSWERS`) exactly.
- P1 secrets in `Debug` and unwiped copies: `Admit`'s PSK is `Zeroizing` and redacted; `IdentityFile` redacts and
  wipes its keys and `node_identity::decode` wipes the parsed key strings; invite token secrets, pairing QR secrets,
  service keys and the control credentials (`token`, `key`, `code`, `deviceCode`, `userCode`, `verifyCode`,
  `joinChallenge`, `signature`, the invite PSK, answer-side codes and room keys) are redacted, with tests.
- P1 repeated slice members: `GoSlice` keeps Go's backing array and logical length (`["a","b"]`, `["c"]`,
  `[null,null]` gives `["c","b"]`), pinned by eleven new Go request lines.
- P1 token error texts: `ParseToken`, `ValidRelayList`, `relayScheme`, `RelayOrigin` and `net/url` errors now print Go's
  exact text, compared for every refused relay and token in `proto-tokens.json`; non-UTF-8 relay bytes are now handled as
  Go does (U+FFFD), leaving only a token Go accepts with such a relay as a refused difference.
- P1 reply surface: `watch.snapshot` (with the Rust `impl` marker first in every frame) and every remaining `do()` reply
  family (`control.go:345-590`) added, generic over P1-B's mesh types, with 70 Go-generated reply vectors.
- P1 checks that could not catch drift: `proto-pq.json` now takes the saved marker from `cli.SavePQRequire` and the note
  from `pen/internal/cli/up.go`; `proto_vectors` checks Go's handshake timeout and 4408 against `responder`'s
  `HANDSHAKE_TIMEOUT`, `deadline` and `timeout_close`; every successful identity case pins Go's Noise public key too.
- P2 fixed: the Go fixture delivers frames and the close on one ordered channel; the T4 harness reaps the child without
  holding it while waiting; holder decoding no longer recurses or clones; the scanner's UTF-8 work is linear; the renewal
  parser requires the `auth:` prefix.

### Code review round 2 (same reviewer, on `0f755629ea`): 0 P0, 2 P1, both accepted

The reviewer accepted the round-1 P1 on payload decoding for this lane ("Accepted for this unwired protocol lane ... This
acceptance does not extend to node integration") and confirmed every other round-1 fix.

- P1: the early-access control reply type carried the entitlement JWT, which Go's daemon clears before replying
  (`pen/internal/daemon/account.go:1497-1498`). Fixed: the member is gone from the reply type, the Go oracle builds the
  sanitized daemon reply, and a test checks that neither the encoded reply nor `Debug` holds the credential.
- P1: credentials still lived in plain `String`s and `debug_redacted` built plaintext JSON copies. Fixed with
  `control::Secret` (wiped on drop and on replacement by a repeated member, Go decoding rules, encoded as a plain string,
  `Debug` prints `<redacted>`) for every credential member of requests, answers and replies (including the code-join
  `rendezvous` and `label`, which carry key material, `codejoin_relay.go:61-66`); `debug_redacted` is deleted;
  `node_identity` decodes keys straight into wiped buffers.
- P2 fixed: `proto-responder.json` records whether Go reached admission and the stream it routed on, and the Rust test
  checks the stream for every case both admit (the two case-variant `stream` payloads are pinned in
  `ROUTES_DIFFERENTLY`); the T4 harness kills and reaps its child on every exit path through a guard.
- A third, confirmation-only round goes past the two-round default in AGENTS.md because the brief requires the reviewer to
  confirm 0 P0 / 0 P1 before the PR, and round 2 still had P1s.

### Code review round 3 (confirmation, same reviewer, on `76f18a0d11`): APPROVE, 0 P0, 0 P1

All four round-2 fixes confirmed; 75 Rust tests and the Go conformance suite passed in the reviewer's run. The approval
covers the unwired P1-A protocol lane; the X-1 blocker on using `responder` for node admission stays in force.

### CI fix: Go 1.26.0 is the oracle (2026-12-18)

`PR Pen (Go) (opt-in)` (run 50166090996, Go 1.26.0 from `go-version-file: pen/go.mod`) failed `TestProtoControl` and
`TestProtoTokens`: the corpora had been written with a local Go 1.27.4. Reproduced with
`GOTOOLCHAIN=go1.26.0 go test ./conformance-vectors/host/...`. Three toolchain behaviours differ, and release and CI
build goat2-pen with Go 1.26.0, so the Rust port had followed the wrong Go in all three:

- `strconv.IsPrint` table (Unicode 15.0.0 in 1.26.0, 17.0.0 in 1.27.4): 711 against 741 ranges.
- `unicode.ToLower` table: 1433 against 1488 pairs; the Rust side used rustc's own `char::to_lowercase`.
- `url.parseHost`: Go 1.26.0 applies strict colons to every scheme but `postgres` (`wss://a:b:443` is `invalid port`),
  and takes the last `[` wherever it is; Go 1.27 is strict only for http(s) and refuses a `[` after the start
  (`invalid IP-literal`).

Fix: `gourl::parse_host` follows Go 1.26.0 (where 1.26.0 would panic on a `]` before the last `[`, Rust refuses with
`missing ']' in host`); `control::goquote::PRINT_RANGES` and the new `tokens::golower::GO_LOWER` are Go 1.26.0's tables
(`pq` uses the same lowercase); the vectors are regenerated with Go 1.26.0. `proto_test.go` now reads the Go version
from `pen/go.mod`: it writes vectors only on that toolchain (`-update-host-vectors` refuses elsewhere) and compares byte
for byte there; on another Go it leaves out only the toolchain-dependent parts (the two tables and the URLs and tokens the
`parseHost` rules touch) and logs how many.

Proof: `GOTOOLCHAIN=go1.26.0 go test -count=5 ./conformance-vectors/host/...` -> ok; `go test -count=5` on Go 1.27.4 ->
ok (logs "compared without the toolchain-dependent parts"); `cargo test --locked -p goat2-pen-proto` -> 75 passed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/846c6f6a` | P1-A lane | this entry and the files above | base `62b313f8f6`; reviewed head `76f18a0d11` (APPROVE); PR head is the next commit, devlog only (2026-12-18) |

## Verification Proofs

On head `e33d463b6e` (base `62b313f8f6`), macOS arm64, Go 1.27.4, rustc 1.95:

- After code review round 2: `cargo test --locked -p goat2-pen-proto` -> 75 passed, 0 failed. After round 1: 72 passed,
  0 failed; T4 load proof on an idle Mac Studio (load about 2 on 16 cores, then 4 busy loops = cores/4, `RUST_TEST_THREADS=4`):
  `proto_go_initiator` 50 runs in a row -> `load-proof: 50 passed, 0 failed of 50` (the binary was rebuilt by the
  concurrent control and tokens fixes during the series; the T4 test itself did not change after run 1).
- First head: `cargo test --locked -p goat2-pen-proto` -> 66 passed, 0 failed, 0 ignored, across lib (22), `facade` (1),
  `proto_codecs` (3), `proto_control` (12), `proto_go_initiator` (8, about 15 s), `proto_protocol_vectors` (5),
  `proto_responder` (1), `proto_tokens` (9) and `proto_vectors` (6).
- Existing vectors: `proto_vectors` runs `01`, `02`, `03`, `05` (every `01` transcript through `responder`);
  `proto_protocol_vectors` runs `session`, `servicepair`, `identity`, `relay`, `stream`, `login`; `proto_tokens` runs
  `token` and `service`.
- T4 (`proto_go_initiator`): Go `cmd/initiator` to the Rust responder for kinds 0x01 (tcp, mesh, service), 0x03 (join,
  service-pair) and 0x04 (account, account-phone); initiator and responder PQ prefer, require and off in every pairing,
  including both mismatches; explained `unlisted` and `unregistered`, plain 4401 when not asked, 4401 and 4429 refusals, a
  wrong join PSK (Go: bad message 2, 4400), a 31-byte PSK (4401); rekey dropped and PQ dropped at the payload cap;
  66,000 records each way across the 65,536 rekey, classical and hybrid; Go and Rust handshake hashes equal.
- Recorded mutation: `psk_mutation_is_caught_by_the_join_vector` flips PSK byte 0 in `ikpsk2Join`; the vector check fails
  at "responder split i2r key" (`44702fb2...` against Go's `e14cc220...`) and the Go-side initiator rejects the mutated
  message 2 with `BadMessage2` (4400).
- New Go corpora (`proto_test.go`, all regenerate byte for byte without `-update-host-vectors`): `proto-responder.json`
  (171 cases), `proto-pq.json`, `proto-identity.json`, `proto-challenge.json`, `proto-control.json` (318 request
  lines, error and quote corpora, traffic, bound, holder, follow-up and reply cases, plus a check that its copies of
  unexported daemon helpers still equal production), `proto-tokens.json` (354 relay URLs, 256 tokens, subjects, mint ids,
  temp-web origins and lines).
- `cargo clippy -p goat2-pen-proto --all-targets --locked -- -D warnings` -> clean; `cargo fmt --all -- --check` -> clean.
- `cd pen && go vet ./conformance-vectors/host/... && go test -count=1 ./conformance-vectors/host/...` -> ok.
- `python3 scripts/check-layers.py --manifests` -> `ok, 72 crates, 0 without a layer, 0 layer violations`.
- `pnpm check:ratchets` -> exit 0 (`rust-production-unwrap-expect` 1943 / 1943 after the encode and HMAC paths were made
  panic-free).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`; `git diff --check` -> clean.

NOT RUN: Windows and Linux runs (this lane adds no OS-specific code; the brief forbids adding CI labels, so
`ci:rust-test` / `ci:pen` are left to the coordinator); `cargo test --workspace` (only `goat2-pen-proto` changed).

## Open Gaps

1. `assertion` / `tempWebGrant` admission and the seven non-canonical payloads of P1-A-D3 wait for X-1 (raw line in the
   facade) and the post-X-1 `SessionPayload` PR; until then `Route::Client` must not admit clients (P2-H).
2. Known, tested differences: an invite token Go accepts whose relay bytes are not UTF-8 (Rust refuses it,
   `pen/internal/mesh/join.go:52-78`; relay checks themselves match Go); a non-boolean `continue` member (Rust-only member of the switch contract: Rust
   answers `bad request`, Go ignores the member); Go `int` decoded as `i64` (64-bit platforms only).
3. Not ported here: `PathLine` / `relayLabel` (`servicedial.go:283-306`, `DialReply` takes the path line) and
   `InstallCommand` (`InviteReply` takes the commands); P2-E and P2-B port them with the daemon.
4. Toolchain coupling: the `net/url` port and the print and lowercase tables follow Go 1.26.0 (`pen/go.mod`). When
   `pen/go.mod` moves to a newer Go, regenerate with that toolchain (`GOTOOLCHAIN=go<version> go test
   ./conformance-vectors/host -update-host-vectors`) and update `gourl::parse_host`, `PRINT_RANGES` and `GO_LOWER` until
   the Rust tests pass again.
5. `proto_test.go` reaches the unexported `daemon.tempWebIdentityLine` through `go:linkname` (test-only); a rename in
   `pen/internal/daemon/identityline.go` stops the Go test from linking.
6. Process note: the first Terra `tokens` task posted twice with `board.post` while reporting its partial result, which
   this lane's brief does not allow; later subagents were told not to use board, origin or thread messaging.
