# Pen host Rust migration, P3-C: relay policy and accounting

## Goal

Port the relay's policy and accounting from Go to `crates/goat2-pen-relay/src/{policy,accounting}/`, as the lane
P3-C of [the P3-0 scaffold](./2026-12-18-pen-host-rust-migration-p3-0-scaffold.md) defines it: components with Go's
wire and behaviour that the relay core (P3-A) calls and wires in. No core, transport, room, tunnel or serving code
changes here.

Class: C4 (authentication and entitlements, revocation and owner-lineage tokens, public HTTP endpoints and their wire
bodies). Go stays the oracle; `pen/**` is untouched (D4).

## Baseline & Audit Evidence

Baseline: `goat2` at `63f13bd1` (P3-0 #6333 merged earlier, at `8f988dd3`), 2026-12-18.

- Observed: P3-C's Go sources are `entitlement.go` (832 lines), `authrefresh.go` (101), `revocation.go` (1246),
  `ownerslot.go` (577), `ws_ticket.go` (442), `meter.go` (513), `meterstate.go` (187), `quota.go` (379),
  `observe.go` (69), `traffic.go` (520), and the parts of `relayserver.go` named below.
- Observed: the policy code mixes decisions with the core's socket walks (`kickSockets`, `kickEntitlements`,
  `hasCompetingOwnerSockLocked` over `Server.socks`), and the meter keeps `*room` pointers. Both stay with P3-A here:
  the core answers a trait, and rooms are named by an id the core chooses.
- Observed: `ws_ticket.go` rate-limits with `pushBucket` and `takeKeyed` from `push.go` (P3-D's file). P3-C keeps its
  own copy (`policy/ws_ticket.rs` `Bucket`, `take_keyed`) so the lanes share no file.
- Observed: Go 1.26 has strict RFC 3339 parsing switched off (`time/format_rfc3339.go:168-171`, `case true: return t,
  nil`): what the fast reader refuses falls back to `time.Parse(time.RFC3339, s)`, which takes a one-digit hour, a
  comma before the fraction and zone offsets up to 24:60. Found by the parity test (below), ported in `gotime.rs`.
- Observed: `time.Time.UnmarshalJSON` reads the raw bytes between the quotes and never decodes escapes, so
  `"...0\u0030Z"` is refused. The decoder hands `time.Time` fields their raw bytes (`gojson.rs` `Raw`).

## Decisions

- **Files** (`policy/`): `entitlement.rs` (claims, scopes, signing, header extraction), `verifier.rs` (verification and
  the three bounded revocation tables), `admission.rs` (upgrade-time entitlement checks, the JWT, revocation and
  owner-lineage step, the post-join re-check, in-band renewal, entitlement revocation), `jwt.rs` (HS256 and EdDSA
  revocation JWTs, bearer rules), `revocation.rs` (event, normalization, store, subscribers), `revstream.rs` (push and
  stream endpoints, `revoke_jwt`), `ownerslot.rs`, `ws_ticket.rs`, `proxy.rs` (trusted proxies, source keys),
  `core.rs` (`Policy`), `sockets.rs` (`SocketKicks`), `http.rs` (Go's `http.Error` and JSON answers, capped body
  reads, `url.ParseQuery`), `gojson.rs`, `gostr.rs`, `gotime.rs` (the Go `encoding/json`, `strings` and `time`
  behaviour the rest depends on). `accounting/`: `meter.rs`, `meterstate.rs`, `quota.rs`, `observe.rs`, `traffic.rs`.
- **Seams for P3-A.** `Policy::new(PolicyConfig, tunnel_enabled, clock, PolicyHandles)` holds the policy half of Go's
  `Server`; the core implements `SocketKicks` (`kick_sockets`, `kick_entitlements`, `has_competing_owner_socket`, Go's
  three socket walks, clients before uplinks) and passes it to revocations, owner-slot changes and the endpoints. The
  core keeps one `accounting::RoomBilling` per room and calls `MeterBook` (`bind_room_account`, `admit`,
  `may_forward`, `charge_forwarded`, `sibling_rooms`), `QuotaBook` (`bind_room`, `allow_frame`, `allow_session`),
  `Traffic` and `SessionTally`; the books decide, the core ends sessions. `EntitlementCounters::count` is
  `countEntitlement` without its `trafficStart`, which the core calls with it.
- **Endpoints.** `handle_revocation_push`, `handle_revocation_stream`, `handle_owner_slot_claim`, `_transfer`, `_get`,
  `handle_ws_ticket` and `EntitlementCounters::handle` answer as Go's handlers: `http.Error` text bodies with
  `nosniff`, `json.Encoder` bodies with Go's member order and escaping, bodies read through `LimitReader(max+1)`, and
  the WS ticket body under `MaxBytesReader` with `DisallowUnknownFields`. The stream is a task feeding a channel body;
  `Policy::close` ends every stream (Go's `revStop`).
- **JSON.** Decoding follows `encoding/json` over `goat2_pen_proto::strictjson`: exact member names first, then Go's
  case folding; the last repeated member wins and a repeated object merges; `null` keeps plain fields; numbers parse
  with Go's integer and float rules. Encoding writes Go's member order, `omitempty`, HTML escapes and Go's `float64`
  form (`go_float`: `33554432`, `1e+21`, `1.5e-7`).
- **Clocks.** Every TTL, lease, ticket and meter time reads the crate's `Clock` (Go's `Server.Now` and traffic clock);
  an `EntitlementVerifier` with its own `now` is Go's `Entitlements.Now`. `GoTime` keeps Go's seconds-since-year-1
  form, so `time.Unix` wraps and `Add` saturates as in Go (an `exp` of `i64::MAX` is expired in both).
- **Deterministic where Go uses map order**: the revocation snapshot's reason when one event's keys carry different
  reasons (jti, then subject, then node), owner-slot pruning order, meter-state account order (sorted by key). Go's
  order there is random; tests compare Go's output sorted.

## Lane ownership

Only `crates/goat2-pen-relay/src/{policy,accounting}/**`, `crates/goat2-pen-relay/tests/p3c_*` and this entry changed.
No manifest, lockfile, crate root or other lane folder changed; no new dependency.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p3-c-relay-policy` | P3-C lane | `policy/`, `accounting/`, `tests/p3c_*`, this entry | see PR (2026-12-18) |

## Verification Proofs

On `feat/p3-c-relay-policy` over `63f13bd1`, Linux x86_64 (the PR carries the exact head):

- `cargo test --locked -p goat2-pen-relay` -> exit 0: lib 55 passed (P3-0's 17 and P3-C's 38), `p3c_admission` 6,
  `p3c_go_parity` 1 (195 cases, all equal to Go), 0 failed, 0 ignored.
- `p3c_go_parity` runs `go test -overlay` with `tests/p3c_oracle/oracle_test.go` added to
  `pen/internal/relayserver` (Go 1.26.11 through `GOTOOLCHAIN=auto`), with a cleared environment. It compares:
  entitlement verification on 62 hand-built tokens (case-folded, repeated and `null` members, escapes, invalid
  scopes and ids, skew edges, `exp` of `i64::MAX`, bad headers, kids, signatures and base64, a newline inside a
  segment, repeated `scopes` arrays that reuse or free earlier elements) with Go's error text and the scope flags; entitlement and JWT signing byte for byte; 28 JWT verifications
  and the control-route bearer rules; 23 `time.Time` JSON values; 26 floats (shortest-digit ties included); 13 source keys; 12 subprotocol and query
  cases (Go's 10,000-field query limit included); and 38 step sequences: the revocation push (auth, 405, 413, bad JSON, empty and expired events, escapes,
  clamps), the stream's catch-up chunk (cursors by header and query, other epochs, SSE, a stale cursor, auth, 500 for
  equal tokens), observe, a full store (507), owner slots (claim, refresh, conflict, stale, tombstones, expiry,
  transfer with a repeated `next`, get with non-UTF-8 and over-limit queries, capacity), WS tickets (CORS, origins, methods, query refusal, bearer, scopes,
  proxy claims, media types, strict bodies, the size cap, minting, single-use consumption, node and origin binding,
  expiry, per-account cap, per-source rate, disabled tunnel), client and uplink admission in open, required,
  single-mesh and verifier-less relays, entitlement revocations by jti, account and node, metering (allowance, cap,
  4429 and 4430, entitlement caps and `ultra`, month roll, drop), 20 meter-state restores (repeated `accounts` arrays included) and writes, quotas, and the
  traffic log (session lines, rate limit, node and relay lines with observe, control-over, stop).
- Fail-first: the parity test's first run against the first implementation failed 15 of 187 cases: 8 `time` cases
  (the Go 1.26 fallback above, a real porting bug, and the oracle marshalling times in their own zone where production
  marshals UTC) and 7 source keys (a harness bug that blanked header values). Both fixed; the next run passed.
- `cargo clippy --locked -p goat2-pen-relay --all-targets -- -D warnings` -> exit 0. `cargo fmt --all --check` -> exit 0.
  `gofmt -l crates/goat2-pen-relay/tests/p3c_oracle` -> nothing.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked | python3
  scripts/check-layers.py` -> `check-layers: ok, 74 crates, 0 without a layer, 0 layer violations` (both).
- `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)`. `git diff --check` -> clean. Largest new file 824
  lines; no `.unwrap()`, `.expect(`, `todo!` or `unimplemented!` outside tests in `policy/` or `accounting/`.

NOT RUN: `pnpm check:ratchets` (needs `node_modules`, not installed in the scratch clone; the two ratchets this diff
touches, file length and production unwraps, were checked by hand as above). NOT RUN: macOS and Windows builds. NOT
RUN: G3 (needs P3-A's core and P3-D's `relay serve`).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `95881e15`: REQUEST CHANGES, 1 P0 and 4 P1, all fixed. Each fix
has a test that fails on the code before it (checked by putting the old code back) and passes after:

- P0 `admission.rs` `recheck_joined` read the clock once for the revocation lookup, the JWT expiry and the lineage check;
  Go reads it for each (`relayserver.go:791-798`). Now each check reads it. Test `p3c_recheck_reads_the_clock_for_each_check`
  (a clock that moves a second per read). In practice the readings differ by nanoseconds; the order now matches Go.
- P1 `traffic.rs` collected live bytes outside the summary lock, so Close's last summary could run while a timer summary
  held taken bytes (lost from the log). Now `summarize_from` collects under the lock, as Go's `Summarize`
  (`traffic.go:43-45,396-419`); the timer and `stop` use it. Test `close_waits_for_a_summary_holding_taken_bytes`.
- P1 `revstream.rs` sends were not raced against Close, and a catch-up went out as one unbounded chunk. Each chunk now
  races `revStop` and is one event line. Test `p3c_close_ends_a_stream_whose_client_stopped_reading`.
- P1 repeated `accounts` arrays (and `scopes`): Go decodes into the slice's backing array, so elements a shorter array cut
  off come back with a longer one. Modelled by `gojson::GoSlice` (freed by `[]` or `null`, `decode.go` `array`). Parity
  cases `restore_reuse_accounts` (Go `used=42`), `restore_reuse_cleared`, `ent_scopes_reuse`, `ent_scopes_cleared`.
- P1 `go_float` used Rust's formatter, which picks the other shortest decimal on an exact tie (`1000000000000000.25`: Go
  `.2`, Rust `.3`), changing signed payloads. Digits now come from `serde_json`'s shortest
  formatter (`zmij` in the locked version) in Go's notation. Parity cases
  `floats` (ties added) and `sign_float_tie`.
- P2: `Subprotocols`' `Debug` hides the ticket; the oracle compares integers exactly; `write_meter` streams through a
  buffer and sorts outside the book's lock; `QuotaBook::acquire` documents Go's prune threshold.

Round 2, same reviewer and settings, on `502eda81`: REQUEST CHANGES, 0 P0 and 1 P1, fixed; the five round-1 fixes
confirmed (the reviewer also compared 343 more repeated-array combinations and 215,506 floats with Go: no difference).

- P1 query strings: Go's `url.ParseQuery` answers an empty map past 10,000 `&`-separated fields (`net/url/url.go:941-962`,
  the `urlmaxqueryparams` default), and keeps values as bytes. `http::query_pairs` now counts fields first and returns
  bytes; `GET /owner-slot` treats an id that is not UTF-8 as no match (it had matched a slot claimed for U+FFFD).
  Parity cases `owner_slot_queries`, `sp_query_over_limit`, `sp_query_at_limit`; both fixes fail with the old code.
- P2: the stream encodes snapshot lines one at a time as it sends them; the quota prune comment says what Go does; the
  parity harness bounds its wait for the catch-up's `synced` marker; devlog counts and the formatter name corrected.

Round 2's reviewer declined a third round under the two-round cap (AGENTS.md "Review rules"). A fresh independent
review, Codex `gpt-6.3-astra` (high, default tier), of the exact head `b905acaa`: APPROVE, 0 P0 and 0 P1 (it reran the unit,
behaviour and parity tests, Go 1.26.11 included). Its P2 and P3 items fix forward (Open Gaps 4). Only this entry changed
after that review.

## Fix forward

Branch `feat/p3-c-fix-forward` over the PR head `2609b184` (#6385) takes the final review's P2 and P3 items:

- `ws_ticket.rs` reads `Content-Type` as bytes (`mime.ParseMediaType` keeps values as bytes): two different non-UTF-8 quoted
  values of one parameter now conflict (415), the same one repeated does not, and a non-UTF-8 media type fails. Byte
  fixtures in `media_types_parse_as_go`; with the old lossy read put back, the conflicting pair passes and the test fails.
- `revocation.rs` keeps keys and reasons as shared `Arc<str>`; a snapshot holds the store's lock only to prune, filter by
  event id and copy handles (`matching_since`), and sorts and merges after the store and subscriber locks are released
  (`merge`). The stream builds a resync snapshot on a blocking thread. Behaviour unchanged (parity 195/195).
- `meter.rs` keeps each account's rooms on the account (Go's `rooms` and `roomSet`, under the book's lock), so
  `sibling_rooms(&acct, exclude: Option<RoomId>)` reaches the rooms of the account the caller captured, and account rooms
  pass no room (`accountroom.go:396,404`). Test `siblings_follow_the_captured_account`.
- `traffic.rs`'s lock test asserts from inside each collector that it runs with the summary lock held, instead of a fixed
  sleep (`summaries_collect_under_the_summary_lock`); with collection moved before the lock, it fails.

Review, Codex `gpt-6.3-astra` (high, default tier), one round on `f6873775`: APPROVE, 0 P0 and 0 P1. Its two items are
fixed here, each with a test that fails on the code before it:

- P2: the stream's resync waited for its snapshot job without watching Close or the client; with the blocking pool
  busy a closed stream kept its subscription. The wait now races `revStop` and the client (Go's select,
  `revocation.go:1204-1221`), a job not started is dropped, and the job reads the clock when it runs. Test
  `p3c_close_ends_a_stream_waiting_for_a_resync_snapshot` (one blocking thread, held busy).
- P3: a media-type token took DEL (0x7f); Go's `isTokenChar` stops below it (`mime/grammar.go`). Fixtures in
  `media_types_parse_as_go`.

Proofs on the fix-forward head: `cargo test --locked -p goat2-pen-relay` -> lib 56, `p3c_admission` 7, `p3c_go_parity` 1 (195
cases equal to Go), 0 failed; clippy `--all-targets -D warnings`, `cargo fmt --all --check`, `check-layers.py --manifests` and
`git diff --check` clean. The two items above were changed after that review and checked by these tests only.

## Open Gaps

1. Wiring (P3-A): the core implements `SocketKicks`, builds `Policy`, `MeterBook`, `QuotaBook`, `Traffic` and
   `EntitlementCounters`, routes `route::AdminRoute` and `Route::WsTicket` to the handlers, and calls the admission,
   renewal, re-check and accounting methods where Go's `relayserver.go` does. Behaviour that needs live sockets
   (renewal swap and expiry re-arm, `kickAccountRoomEntitlements`) is tested here through a recording `SocketKicks`
   only.
2. Known differences, all outside what a well-formed peer sends: meter-state errors that wrap an `encoding/json` error
   say `meter state: invalid JSON` (Go prints its JSON error text; the version, account and range messages match);
   header bytes that are not UTF-8 are read as Go reads them where the result can differ
   (tokens, tickets, bearer schemes), and through `String::from_utf8_lossy` where it cannot (proxy headers, cursors).
3. `p3c_go_parity` needs `go` on the test machine (as the other Pen oracle tests do) and fails, never skips, without it.
4. The final review's P2 and P3 items are taken in "Fix forward" above (`feat/p3-c-fix-forward`).
