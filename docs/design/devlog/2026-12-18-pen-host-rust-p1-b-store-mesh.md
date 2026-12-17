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
   Go's `Store.Merge` over arrival batches and a replay batch (added records, cap refusals, kept records, bare hashes,
   view), byte-equal.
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
- The corpus is 4.0 MB: 520 sets with replays keep about 4,400 records; smaller sets would test less per case.

## Audits

Plan audit, Codex `gpt-6.3-astra` (high, default tier), on `62b313f8f6` plus the plan: REQUEST CHANGES, 0 P0, 4 P1, all
accepted: (1) D7a as an effect-free probe plus a precommit guard that sees the under-lock disk union; (2) `null` and
duplicate semantics by target type; (3) the earlier-form bound invite migration belongs to P1-B; (4) the gate also
replays `pen/protocol/vectors/{mesh,owner}.json`, runs Rust-written homes through Go, and records native lock and DACL
proofs. P2 items taken: the PQ marker test, cross-channel and lenient-base64 vectors, Go-rewritten expected bytes for
state edge cases, `offers.json` compared as entries where Go wrote it from its map, `left`/`down` names, a narrow Go
helper (the shared black-box harness stays P1-C's).

Code review, same reviewer and settings: round 1 on `5812dae773`, REQUEST CHANGES, 0 P0, 4 P1: the Windows ACE
constant did not compile (windows-sys 0.61 has it only under `SystemServices`; now a documented local `u8`); the save
guard judged the raw disk union instead of what the next load keeps (now `StoreFile::into_set(..).compute_view()`); shared
merges verified before the duplicate check, unlike Go (now Go's order, see Open Gaps); JSON nesting recursed (parse, clone,
drop and write are now iterative, 10000 levels on a 256 KiB stack). P2/P3 fixed with them: repeated `[]string` members keep
earlier elements for `null`, `[]byte` takes CR/LF and number arrays, `assertion: null` is kept on mesh lines, D7a
presence files by metadata only, redacted `Debug` on secret-bearing types, offers compared by raw entry bytes, a bounded
ready-line wait, a pending fixture with a verified and a tampered card, pool-eviction, 17-lock and replay batches in the
corpus, `selfN` overflow refused, an empty clearing marker skipped. Round 2 on `25d603ff8f`: 0 P0, 1 P1: after a
drop-only shared merge Go keeps the cached view, and `check_merge` read it; it now judges a freshly computed view, with a
warm/cold regression test that fails on the old code. Round 3 on `96733ec9b3`: APPROVE, 0 P0, 0 P1. Rounds 2 and 3 go past
the two-round default because round 2 still found a P1.

Mutation checks (each injected bug, then reverted): compromised revokes treated as plain, case-variant members
accepted, `=` skipped by the base64 decoder (caught after adding padded and line-broken key spellings to the corpus),
`relaysOff` always written, `pending` never `null`, `pool` left out of mesh.json, verify-before-dedup in shared merges,
the cached view in `check_merge`: every one fails a vector, round trip or D7a test.

## Verification Proofs

On `96733ec9b3` (macOS, Go 1.27.4):

- `cargo test --locked -p goat2-pen-store -p goat2-pen-proto`: 27 passed, 0 failed (520 seeded mesh cases with replay
  batches, the two protocol vector files, 22 Go homes Go -> Rust -> Go, Rust homes through Go, both locks both ways,
  permissions, 19 D7a fixtures, transitions, deep nesting).
- `cargo clippy --locked -p goat2-pen-store -p goat2-pen-proto --all-targets -- -D warnings`: clean.
  `cargo fmt --all -- --check`: clean. `git diff --check`: clean.
- `cd pen && go vet ./conformance-vectors/host/... && go test -count=1 ./conformance-vectors/host/...`: ok, also with
  `GOEXPERIMENT=nojsonv2` (the v1 engine Go 1.26 uses).
- `python3 scripts/check-layers.py --manifests`: ok, 72 crates, 0 violations. `pnpm check:ratchets`: exit 0.
  `node scripts/check-discipline.ts origin/goat2`: 0 findings.

Native Linux (lidge, uid 1000, Go from the module cache offline), on `25d603ff8f`: the same cargo test set (26 then),
clippy, Go vet and tests all passed; a Rust home is 0700 with 0600 files. Native Windows (DESKTOP-7ITA50E, cargo only),
on `96733ec9b3` applied to `62b313f8f6`: clippy `-D warnings` clean (the first compile of the DACL code), the store
and proto library tests and `state_d7a` passed; `icacls` shows one ACE for the user, `(OI)(CI)(F)` on the home folder
and `(I)(F)` on `identity.json`, no other entries.

NOT RUN: Go <-> Rust lock interop and the Go home round trips on native Windows (no reachable Windows machine has Go;
installing toolchains is owner-only); Go 1.26 itself (CI's version; vectors are checked under the v1 engine instead);
the cannot-restrict permission case as root (it needs a non-root user; Linux and macOS ran as non-root).

## Open Gaps

1. D4, for the Pen owner: Go's `mergeShared` (`pen/internal/mesh/shares.go`) checks a record's stored hash before
   verifying it, so a freshly decoded copy of a stored record competes for a share place again and can push another
   record out; and the merge that only drops records keeps the cached view and change count (`Merge` invalidates only
   when something was added). Rust does both as Go does (the corpus pins it). D7a checks are safe (they replay fresh), but
   later lanes must not read `RecordSet::view()` after a drop-only merge for security decisions until Go is fixed and the
   vectors regenerate.
2. `mesh-view.json` is 4.0 MB; no case fills the 3840/4096-record caps (a full set would add about 2.5 MB).
3. The shared black-box harness, the `identity` verb and wiring `check_home` into `up` are P1-C's; the sync and account
   session loops and the invite book operations are P2-B and P2-G's.
4. The native Windows Go interop proof waits for coordinator item C-2 (a Windows CI job with Go).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/aa3acf02` | lane P1-B | this devlog's files | see PR (2026-12-18) |
