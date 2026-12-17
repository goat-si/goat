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
  `ParseInt`/`ParseUint` rules), null (leaves the field), duplicate members (the last wins, maps merge) and case-folded
  member names (`strings.EqualFold` orbits: `ſ` matches `s`, `K` matches `k`). Writing follows `json.Marshal` and
  `MarshalIndent` (HTML escapes, U+2028/2029, `\b\f\n\r\t`, `[]byte` as padded standard base64, map keys sorted).
  Plus Go's `Keys`, `ExactKeys`, `Unmarshal` (exact names) and `UnmarshalNested` checks.
- `crates/goat2-pen-proto/src/mesh/**`: `b64` (Go's lenient `RawURLEncoding`: CR/LF ignored, trailing bits
  accepted), `record` (cards, bodies, `Verify`, opaque records, `SignV`), `owner`, `view` (canonical order,
  `compute` with forks, counters, prev, compromised revokes, account, lock, owner), `lineage` and `shares` (ADR-0026),
  `set` (Go's in-memory `mesh.Store`: merge, pool, caps, shares, append, heads), `check` (`admittedCleanly`),
  `bound` (`Subject`), `lines` (mesh line `Msg` and framing), `sync` (announce, epoch refusal, the session cap).
- `crates/goat2-pen-store/**`: `dirs` (home, channel marker by hard link, other channel's default refused before any
  write, 0700 repair or user DACL), `atomic` (temp file, fsync, rename with the Windows 2 s retry), `lock`
  (`state.lock`, `daemon.lock`: flock / `LockFileEx` on byte 0), `identity`, `config`, `mesh_file` (load with
  verify, save merging the disk set under `state.lock`, `ErrReplaced`/`ErrRemoved`/adopt/retire), `offers`,
  `pending`, `forgets`, `versions`, `pq_marker`, `account_state` (the D7a check).
- `pen/conformance-vectors/host/{mesh,state}_test.go`, `testdata/**`, `mesh-*.json`: Go generators and a helper mode
  (lock holder, Go load/save round trip) that the Rust tests drive as a compiled test binary.

## Plan

1. strictjson + mesh records/view/shares/set, with unit tests beside the code.
2. Go corpus `mesh-view.json` (>= 500 seeded record sets: forks, revokes plain and compromised, epochs 1 and 2,
   shares, owners, accounts, locks, malformed and opaque bodies, Unicode and number edge cases), checked by
   `crates/goat2-pen-proto/tests/mesh_*.rs`: each set's verify results, canonical order, view and merge result byte-equal.
3. Store modules, then Go fixture homes under `testdata/state/` and `crates/goat2-pen-store/tests/`: Go home -> Rust
   load/save -> byte-equal files and unchanged Go `identity --json` and offline `ls --json`; Rust-written home -> Go
   load/save -> byte-equal; lock interop both ways; permission repair, failure and other-channel refusal; one D7a fixture
   per listed file, refused before any lock, write or socket.
4. Gates, independent review (`gpt-6.3-astra`, high, default tier), one push, PR.

Out of scope here (later lanes): the sync and account session loops over a live link (P2-B, P2-G), the invite book's
burn/cancel/ack operations (P2-B, P2-G), daemon wiring of the D7a check (P1-C `up`, P2-A).

## Decisions

- Go's `json` package is the reference twice: CI builds with Go 1.26 (`pen/go.mod`, v1 engine) and Go 1.27 runs v1 on the
  v2 engine. Vectors are checked under both (`GOEXPERIMENT=nojsonv2` locally) so CI cannot see different bytes.
- `offers.json` order is Go map order (random); Rust keeps the order it read, which is one of Go's orders, so a load and
  save of an unchanged book is byte-equal, and the round trip test compares entries as a set when Go rewrote it.

## Audits

(pending)

## Verification Proofs

(pending)

## Open Gaps

(pending)
