# Part 4 PQ Stage 1 (C4): audit of the landed hybrid exchange, secret wiping, Stage 2 plan

Status: Check green, C-Gate APPROVE (Terra gpt-6.1-terra xhigh, no P0/P1; P2/P3 fixed in the same branch). Branch from `origin/goat2` @ `d0ae3f4e672`.
Class: C4 (crypto). Brief: Part 4 PQ Cryptography Stage 1, `X25519 + ML-KEM-768` hybrid KEM combiner.

## Audit (clean `origin/goat2` @ `d0ae3f4e672`)

- Toolchain: `pen/go.mod` says `go 1.26.0`; lidge runs go1.27.4. `crypto/mlkem`, `crypto/mlkem/mlkemtest` and
  `crypto/hkdf` are in the standard library at 1.26, so no new module is needed.
- **Stage 1 already landed** in #4411 (`59e994b7410`, devlog `2026-12-08-r4-pq-mlkem768-pen2.md`):
  `pen/internal/session/pq.go` and `session.go` run X25519 (Noise IK / IKpsk2 via `flynn/noise`) plus ML-KEM-768
  inside the Noise transcript, combine them with HKDF-SHA256 (`ikm = ss || k_i2r || k_r2i`, `salt = h`,
  `info = P + "/1 pq mlkem768" || ct`), and roll out in two phases (`GOAT2_PEN_PQ` = prefer / require / off, unknown
  value reads as require). Contract `pen/protocol/CONTRACT.md` v1.14 and the `ikHybrid` vector in
  `pen/protocol/vectors/session.json` pin it. Classical peers keep the handshake byte for byte (`ik`, `ikpsk2`).
- A separate `pen/internal/pqkem` combiner package was therefore **not** built: it would be a second, unwired
  combiner next to the one the daemon and the phone library already run (AGENTS.md: zero built-but-unwired stubs).
- Decision id `D-2026-12-03-K` does not exist in the repository (`rg` over the tree; `docs/DECISIONS.md` has no PQ
  entry). The PQ requirement is recorded as P0-04.4 in `docs/prd/catchup/P0.md` and row 8 of
  `docs/prd/catchup/catchup-audit.md`.

### Gap check against the brief

| Brief item | State on `origin/goat2` |
|---|---|
| FIPS 203 ML-KEM-768 | stdlib `crypto/mlkem`; encapsulation key checked with `NewEncapsulationKey768` (FIPS 203 modulus check) |
| Domain-separated HKDF-SHA256 combiner | yes: protocol name, `/1 pq mlkem768` and `ct` in `info`, transcript hash `h` as salt |
| Fail closed | yes: exact-form accept, ciphertext size, implicit rejection caught by the hybrid confirmation, 4400 on every mismatch, require refuses classical |
| Constant time | ML-KEM decapsulation (stdlib `crypto/mlkem`) and ChaCha20-Poly1305 (`golang.org/x/crypto/chacha20poly1305`, used by `flynn/noise`) are written to be constant time on the supported platforms; the protocol compares no secret with `bytes.Equal` (the accept-form check compares public bytes) |
| Deterministic vectors | yes: `ikHybrid` (fixed seed and encapsulation randomness) |
| No wire break | yes: v1.14 coexistence, vectors `ik`/`ikpsk2` unchanged |
| gomobile | the phone library calls `session` internally and exports no PQ symbol; `TestExportedSymbolsAreGomobileCompatible` passes |
| **Explicit zeroization** | **missing**: the shared secret, the HKDF input/output and the copied Noise keys stayed on the heap. Fixed here. |
| Phone policy | phones always run `prefer` (no setting); Stage 2 item |

## Build (this change)

- `pen/internal/session/pq.go`: `hybridKeys` wipes its copies of the Noise split keys, `ikm` and `okm`;
  `hybridCiphers` consumes the ML-KEM shared secret (zeroed on every return, initiator and responder) and wipes the
  derived key arrays after `UnsafeNewCipherState` copied them. Derivation and wire bytes are unchanged.
- `pen/internal/session/pq_test.go`: `TestHybridCiphersWipeTheSharedSecret` (same key as before, secret zeroed).
- `pen/internal/session/vectors_test.go`: the vector KEM keeps its own copy of the secret it records.
- `encapsulate` now hands its shared key to the handshake (documented on `kemSource`); the initiator also clears it when the KEM result is refused.
- Limits: Go gives no guarantee against copies the runtime or the compiler makes (stack moves, GC), and
  `mlkem.DecapsulationKey768` and `noise.CipherState` expose no wipe; their keys live until collected. Go's
  experimental `runtime/secret` is not used (GOEXPERIMENT only).
- `pen/go.mod`, `go.sum`: unchanged. No new dependency.

## Stage 2 plan: `pq-kem/1` negotiation

1. **Name the capability.** Advertise `pq-kem/1` (meaning: contract v1.14 hybrid exchange, `mlkem768`) in the
   node's signed descriptor / control status so hosts and the UI can show which peers are hybrid before a session
   exists, and so a later KEM (`pq-kem/2`, e.g. ML-KEM-1024) gets a new value instead of a silent change.
   The in-band offer (`"pq":"mlkem768"`) stays the authority; the capability is informational and never weakens it.
2. **Per-session visibility.** Surface `Secure.Hybrid` through the daemon control socket to `goat2-host-mesh` so
   Settings > Machines can show hybrid or classical per link (prerequisite for phase 2).
3. **Phone policy.** Add a `pen/mobile` setter (gomobile-safe `string` in, `error` out) mapping to
   `session.ConfigurePQ`, so phones can move to `require` together with the desktop.
4. **Phase 2 gate.** Flip the default to `require` only when every node in the owner's mesh reports `pq-kem/1` and
   the browser client (`packages/v1/pen-protocol`, classical initiator only) is either upgraded or retired.
5. **Signatures (separate track).** Ed25519 + ML-DSA-65 identities need `crypto/mldsa`, present in go1.27 but not at
   the module's `go 1.26.0`: raising the `go` directive is an owner decision (it touches `pen/go.mod` and every
   builder's toolchain) and must come first.

## Check (this commit)

- `gofmt -l pen/` empty; `go vet ./...` (pen) clean.
- `go test -race -count=1 ./internal/session/ ./mobile/`: ok; `TestExportedSymbolsAreGomobileCompatible` PASS.
- Mutation proof: removing `defer clear(ss)` makes `TestHybridCiphersWipeTheSharedSecret` fail; vectors
  (`ikHybrid`, `ik`, `ikpsk2`) reproduce unchanged with the wipe.
- `pnpm check:ratchets` 0; `python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: `go test ./...` over packages this change does not touch; live mixed-version mesh; phone device build.
