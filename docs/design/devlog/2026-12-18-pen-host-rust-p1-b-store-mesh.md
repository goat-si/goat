# Pen host Rust migration, lane P1-B: store + mesh + strictjson, Go and Rust state compatibility

## Goal

Lane P1-B of the Phase 0 blueprint ([2026-12-18-pen-host-rust-migration-phase0.md](./2026-12-18-pen-host-rust-migration-phase0.md),
row "P1-B store + mesh"), on top of the P1-0 scaffold (#6279). Class C4: persisted state, signed records, permissions.

Rust gets Go's `strictjson`, the signed mesh records and the view replayed from them, and the node's data home in Go's
exact shape (D7), with the D7a check that refuses homes holding account or deletion state the Rust daemon cannot honour
yet. Go is the oracle (D4): every vector here is written by Go, and Go production code under `pen/` is unchanged.

## Files (blueprint ownership)

- `crates/goat2-pen-proto/src/strictjson.rs`: a Go-exact JSON reader and writer. Reading keeps member order and
  duplicates and follows `encoding/json` on strings (lone surrogates and bad bytes become U+FFFD), numbers (Go's
  `ParseInt`/`ParseUint` rules), `null` by target type (a plain value is left as it was; a pointer, slice or map is
  cleared; a `json.RawMessage` or `UnmarshalJSON` field sees the `null` itself, so absent and `null` differ), duplicate
  members (applied in order: the last wins, maps merge) and case-folded member names (`SimpleFold` orbits: `ſ` matches
  `s`, `K` matches `k`, `ı` matches nothing). Writing follows `json.Marshal` and `MarshalIndent` (HTML escapes,
  U+2028/2029, `\b\f\n\r\t`, `[]byte` as padded standard base64, map keys sorted). Plus Go's `Keys` (with the
  decoder's `]`/`}` trailing-data quirk), `ExactKeys`, `Unmarshal` and `UnmarshalNested` checks.
- `crates/goat2-pen-proto/src/mesh/**`: `b64` (Go's lenient `RawURLEncoding`: CR/LF skipped, trailing bits accepted,
  padding refused), `gourl` (the `net/url.Parse` subset the login URL and avatar checks read, Go 1.26 strict colons),
  `record` (cards, bodies, `Verify`, opaque records, `SignV`), `owner`, `view` (canonical order, `compute` with forks,
  counters, prev, compromised revokes, account, lock, owner), `lineage` and `shares` (ADR-0026), `set` (Go's in-memory
  `mesh.Store`: merge, pool, caps, shares, append, heads), `check` (`admittedCleanly`), `bound` (`Subject`), `lines`
  (mesh line `Msg` and framing), `sync` (announce, epoch refusal, the session budget).
- `crates/goat2-pen-store/**`: `dirs` (home, channel marker by hard link, other channel's default refused before any
  write, 0700 repair or a protected user DACL, `left`/`down` names), `atomic` (temp file, fsync, rename with the
  Windows 2 s retry, lock-free reads), `lock` (`state.lock`, `daemon.lock`: std `File::lock`, which is `flock` on Unix and
  `LockFileEx` on Windows; std locks the whole file and Go byte 0, and the overlap excludes both ways), `identity`,
  `config`, `mesh_file` (load with verify, save merging the disk set under `state.lock`, `ErrReplaced`/`ErrRemoved`,
  adopt, retire, a D7a save guard), `offers` (with the earlier-form bound invite migration on load), `pending`,
  `forgets`, `versions`, `pq_marker`, `account_state` (the D7a check).
- `pen/conformance-vectors/host/mesh_test.go` writes `mesh-view.json` (520 seeded record sets);
  `state_test.go` writes `testdata/state/` (22 Go homes) and is the Go side of the Rust interop tests (`TestStateHelper`:
  lock holder and prober, Go load-and-save of a home, `state.OpenDir`).

## Plan

1. strictjson + mesh records/view/shares/set, with unit tests beside the code.
2. Go corpus `mesh-view.json` (>= 500 seeded record sets: forks, revokes plain and compromised, epochs 1 and 2,
   shares, owners, accounts, locks, malformed and opaque bodies, Unicode, number and base64 edge cases), checked by
   `crates/goat2-pen-proto/tests/mesh_view_vectors.rs`: each record's decode and verify result, Go's `Compute` view, and
   Go's `Store.Merge` over arrival batches (added records, cap refusals, kept records, bare hashes, view), byte-equal.
   `mesh_protocol_vectors.rs` replays the existing `pen/protocol/vectors/mesh.json` and `owner.json`.
3. Store modules, then `crates/goat2-pen-store/tests/state_go_interop.rs`: every Go home through Rust's load and save
   equals Go's own load and save of it byte for byte (and the two full homes stay unchanged), with Go's `identity --json`
   and offline `ls --json` unchanged; Rust-written homes (v1 and shared epoch) through Go's load and save unchanged and
   read by Go's CLI; `state.lock` and `daemon.lock` both ways; repair, failure and refusals as Go does them.
   `state_d7a.rs`: one fixture per D7a file, refused before any lock, write or socket, negative controls, transitions.
4. Gates, independent review (`gpt-6.3-astra`, high, default tier), one push, PR.

Out of scope here (later lanes): the sync and account session loops over a live link (P2-B, P2-G), the invite book's
burn/cancel/ack operations (P2-B, P2-G), daemon wiring of the D7a check (P1-C `up`, P2-A).

### D7a predicates (after the plan audit)

`goat2_pen_store::account_state::check_home` is a read-only probe of the folder (no `Home::open`, no lock, no write),
run before `daemon.lock`; `check_view`/`check_merge` judge a candidate before it is committed; `MeshFile::save_file` takes
the same rule as a guard on the disk union it would write.

| File | Refused when |
|---|---|
| `account_state.json` | `strings.TrimSpace(accountId) != ""`; malformed or unreadable is refused by name |
| `entitlement.token`, `login.json`, `account-signed-out`, `signout.pending`, `delete_intent.json`, `account-deleted.hold`, `account-room-state.json`, `account-room-key.json`, `temp-web-revocations.json` | anything but a definite not-exist (empty and unreadable included) |
| `pending.json` | a queued request or a denied key as decoded, before card filtering or expiry; malformed refused |
| `joined.json`, `mesh.json` | the verified replay binds an account or has `ExplicitLock` (never the fail-closed default `Locked`); an owner record's `accountId` is not a binding; a file that does not load is refused |

## Decisions

- Go's `json` package is the reference twice: CI builds with Go 1.26 (`pen/go.mod`, v1 engine) and Go 1.27 runs v1 on the
  v2 engine. Every vector and fixture is checked under both (`GOEXPERIMENT=nojsonv2` locally), so CI cannot see
  different bytes.
- `offers.json` order is Go map order (random); Rust keeps the order it read, one of Go's orders, so a load and save of
  an unchanged book is byte-equal; the round trip compares entries as a set where Go rewrote the book from its map.
- Where Go's own load and save changes a file (an empty pending list becomes `null`, a v1 config gains `relays`, an
  earlier-form offers book moves), Rust must write Go's rewrite, not the input.
- Go's `choosePrev` walks children in map order when more heads exist than a record may name; Rust walks them by hash,
  one of Go's orders. Vectors never depend on that choice.
- The corpus is 3.7 MB: 520 sets keep about 4,000 records; smaller sets would test less per case.

## Audits

Plan audit, Codex `gpt-6.3-astra` (high, default tier), on `62b313f8f6` plus the plan: REQUEST CHANGES, 0 P0, 4 P1, all
accepted: (1) D7a as an effect-free probe plus a precommit guard that sees the under-lock disk union; (2) `null` and
duplicate semantics by target type; (3) the earlier-form bound invite migration belongs to P1-B; (4) the gate also
replays `pen/protocol/vectors/{mesh,owner}.json`, runs Rust-written homes through Go, and records native lock and DACL
proofs. P2 items taken: the PQ marker test, cross-channel and lenient-base64 vectors, Go-rewritten expected bytes for
state edge cases, `offers.json` compared as entries where Go wrote it from its map, `left`/`down` names, a narrow Go
helper (the shared black-box harness stays P1-C's).

Mutation checks (each injected bug, then reverted): compromised revokes treated as plain, case-variant members
accepted, `=` skipped by the base64 decoder (caught after adding padded and line-broken key spellings to the corpus),
`relaysOff` always written, `pending` never `null`, `pool` left out of mesh.json: every one fails a vector or round
trip test.

## Verification Proofs

(pending)

## Open Gaps

(pending)
