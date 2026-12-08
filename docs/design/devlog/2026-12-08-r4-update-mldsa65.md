# 2026-12-08 R4-UPDATE-MLDSA: two-phase ML-DSA-65 policy for host updates

Branch `goat2_r4_update_mldsa65`, base `5e589ef96`. Backlog: `docs/backlog/P0.md` "Update signatures are Ed25519 only".
Builds on R4-PQ-1 ([2026-12-07-pq-updater-dual-sig.md](./2026-12-07-pq-updater-dual-sig.md)), which already ships the
verifier (`crates/goat2-host-service/src/update/pq.rs`), the `SHA256SUMS.mldsa65.sig` format, the compiled-in trust
anchor, release signing (`scripts/release/mldsa65.ts`) and the publish guard.

## Problem

R4-PQ-1 has one fixed rule per build: a build with a built-in ML-DSA-65 key requires both signatures, a stable build without
one refuses every update, and a nightly without one accepts Ed25519 alone. There is no explicit phase switch, so:

- nightlies cannot run the rollout phase the owner asked for (Ed25519 always, ML-DSA-65 checked whenever it is there), and a
  nightly that already trusts a key cannot opt in to the strict phase ahead of stable (or out of it, before stable);
- the download path cannot tell "this release has no ML-DSA-65 signature" (HTTP 404) from a network or server failure,
  because every fetch runs `curl -f`;
- the owner has no keygen helper; RELEASE.md section 6 lists raw `openssl` commands.

## Design

Crate: unchanged, RustCrypto `ml-dsa` 0.1.2 (Apache-2.0 OR MIT, pure Rust, no C/asm, `default-features = false`), already
in `Cargo.lock`. No new Rust or npm dependency. Wire format unchanged: `SHA256SUMS.mldsa65.sig` beside `SHA256SUMS.sig`,
canonical base64 of the 3309-byte FIPS 204 signature, context `goat2-release-sha256sums-v1`. Hosts released before this
slice never request the file.

Policy (`pq::Policy`, resolved once before anything is fetched by `pq::resolve_trust`):

| policy | Ed25519 | ML-DSA-65 key + signature present | key present, signature absent | no key |
|---|---|---|---|---|
| `prefer` (phase 1) | must pass | must also pass (bad, malformed, foreign = refused) | Ed25519 alone accepted | Ed25519 alone accepted |
| `require` (phase 2) | must pass | must also pass | refused | refused before any download |

Where the policy comes from:

| build | default | `GOAT2_RELEASE_MLDSA65_POLICY` / `--mldsa65-policy` |
|---|---|---|
| stable | `require` | `require` accepted; `prefer` refused (no downgrade on stable) |
| nightly | `prefer` | either |
| local build | `prefer` | either |

Unknown values are an error, never a silent default. The trust anchor rules of R4-PQ-1 stay: shipped builds trust only the
compiled-in key and refuse `--mldsa65-public-key` / `GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH`.

"Absent" is narrow on purpose, so a failure never reads as "unsigned":

- download (host feed and release base): only an HTTP 404 on `SHA256SUMS.mldsa65.sig` (at any redirect hop) is absent. Any
  other status, a redirect off the allowed hosts, a curl failure, an empty or oversized body is an error in both phases. The
  optional fetch drops `-f` so curl reports the status, keeps `--max-filesize` 8 KiB and removes the body of a 404;
- `--archive` mode: absent only when nothing exists at the sibling path (`symlink_metadata` fails) and no
  `--mldsa65-signature` was given. A given path that is missing, an empty file, a symlink or a directory is refused;
- the per-archive Ed25519 mode (`<archive>.sig`, no SHA256SUMS) carries no ML-DSA-65 signature: allowed under `prefer`,
  refused under `require`.

Order is unchanged: Ed25519 over the in-memory SHA256SUMS, then ML-DSA-65 over the same bytes, then archive SHA-256, unpack,
staged binary SHA-256, exec.

Tradeoff, stated plainly: under `prefer` a host that trusts a key accepts a genuine Ed25519-signed release whose ML-DSA-65
file was stripped. That is the phase 1 contract (security equals Ed25519 alone, never less), and it keeps nightlies
updating if a release ever ships without the file. R4-PQ-1's nightly behaviour with a built-in key was effectively
`require`; nightlies move to `prefer` by default and can keep the old behaviour with `GOAT2_RELEASE_MLDSA65_POLICY=require`.
Stable keeps `require`, and the release side keeps refusing to drop the signature once a channel shipped it, so in practice
signed channels stay signed.

Release side: signing, self-verify, the stable refusal and the publish guard stay as R4-PQ-1 built them. With no committed
key and no `GOAT2_RELEASE_MLDSA65_PRIVATE_KEY`, nightly assembly signs Ed25519 only (unchanged, covered by
`scripts/release/mldsa65.test.ts`). New: `scripts/release/mldsa65-keygen.ts` writes a fresh ML-DSA-65 keypair offline,
the private key as PKCS#8 PEM with mode 0600 into a file that must not exist yet, the public key as SPKI PEM, and prints
neither key.

Out of scope (R4-PQ-2): desktop electron-updater feeds (Electron's `node:crypto` has no ML-DSA), key rotation, a
"ratchet" that turns a nightly into `require` after its first verified ML-DSA-65 update.

## Tests (red -> green)

- `pq_tests.rs`: policy resolution matrix (defaults, opt-in, stable downgrade refused, unknown value), `check` matrix
  (present+valid, tampered sums, tampered signature, wrong key, truncated, malformed, absent) for both policies.
- `pq_stage_tests.rs` end to end through `stage_and_publish_trusting`: valid pair passes in both phases; tampered
  SHA256SUMS, Ed25519 signature, ML-DSA-65 signature, wrong key, truncated signature refused in both and never run the staged
  binary; Ed25519-only release passes `prefer`, refused under `require`.
- `release_tests.rs` over a local mirror: 404 is absent (prefer stages, require refuses), 500 and oversized bodies refused in
  both phases.
- Node signer -> Rust verifier: the existing interop fixture (`update/tests/mldsa65_interop.json`).
