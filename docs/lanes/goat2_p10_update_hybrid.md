# Lane goat2_p10_update_hybrid: hybrid release signatures (Ed25519 + ML-DSA-65)

PRD Part 10 crypto gate, P0 (`docs/backlog/P0.md` "Update signatures are Ed25519 only"). Owner decision
**D-2026-12-03-K** (goat2-design `prd-src/decisions.md:178`, Part 6 `health.md:104`): the first Nightly may ship with
Ed25519 alone; the first Stable ships only after the updater verifies Ed25519 **and** ML-DSA-65. This lane is the
verifier. Signing stays in the release pipeline, a later slice the owner approves; no production key is generated here.

## Where the host verifies today (before this lane, `2dc26716a`)

The backlog row still names `crates/goat2-host/src/update.rs`; the W2 split moved the code to `goat2-host-service`.

| What | Where |
|---|---|
| One Ed25519 signature over `SHA256SUMS` (`ring`) | `crates/goat2-host-service/src/update.rs:984` `verify_release_signature_bytes` |
| Downloaded release: read `SHA256SUMS` once, verify, take the archive digest from the verified bytes | `update.rs:1338` `verify_signed_sums_once` |
| Local archive (`--archive`): sibling `SHA256SUMS` + `SHA256SUMS.sig`, or a direct `<archive>.sig` | `update.rs:1385` `stage_and_publish` |
| Downloads `SHA256SUMS` and `SHA256SUMS.sig` (host feed / tag base) | `update.rs:1188`, `update.rs:1241` |
| Trusted key: `--public-key`, `GOAT2_RELEASE_PUBLIC_KEY_PATH`, `GOAT2_RELEASE_PUBLIC_KEY`, then `release-public-key.pem` beside goat2-host | `update.rs:1036` `resolve_public_key_bytes_from` |
| Channel of a build or tag (`goat2-v<x.y.z>` Stable, `-nightly.<date>.<n>` Nightly, else none) | `update/release_source.rs:42` `channel_of` |

Every host update path ends in `stage_and_publish`: `goat2-host update`, the CLI `update_cmd.rs`, and the fleet /
auto updater, so the policy below covers all of them without touching `fleet_updater.rs` (cc-05).

## Scheme (coordinator decision 2026-12-05)

Two detached signatures over the **same `SHA256SUMS` bytes**:

| File | Algorithm | Message | Key beside goat2-host |
|---|---|---|---|
| `SHA256SUMS.sig` (unchanged) | Ed25519 (RFC 8032), base64 | raw `SHA256SUMS` | `release-public-key.pem` (Ed25519 SPKI) |
| `SHA256SUMS.mldsa65.sig` (new) | ML-DSA-65 (FIPS 204, pure, hedged or deterministic), raw 3309 bytes or base64 | raw `SHA256SUMS`, context string `goat2-release-sha256sums-v1` | `release-public-key-mldsa65.pem` (SPKI, OID 2.16.840.1.101.3.4.3.18, RFC 9881) |

A release is **hybrid-verified** only when both verify. `SHA256SUMS.sig` keeps its format so Nightly hosts already in the
field (Ed25519-only verifiers) keep updating. The FIPS 204 context string binds the ML-DSA signature to this one use: a
signature the same key makes for anything else (other context, or none) does not verify here. No IETF composite format
(coordinator): separability is handled by the policy below, not by the encoding.

### Policy

The ML-DSA-65 half is **required** when any of these hold, checked in this order:

1. the running build is Stable (`channel_of(build version) == Stable`);
2. the release being installed is Stable (its tag before download; for a local archive, the version the verified
   staged goat2-host reports, checked before publish);
3. a trusted ML-DSA-65 key is configured or ships beside goat2-host (a build that carries the key never accepts less);
4. this install prefix has already installed a hybrid-verified release (pin file `<prefix>/release-signatures-hybrid`,
   written after the first hybrid verification and before unpacking).

When required, a missing ML-DSA signature, a missing key, an invalid signature or the direct `<archive>.sig` mode
(no `SHA256SUMS`) is refused. When not required (a Nightly or dev build with no ML-DSA key and no pin), Ed25519 alone
is accepted as today. A tampered Ed25519 signature is always refused, whatever ML-DSA says.

One update per prefix at a time (review R1 P1): `stage_and_publish` and `run` hold `<prefix>/.update.lock`
(`File::try_lock`, cross-process) from reading the pin through publication and activation (launchers, service
restart); a second update of the same prefix is refused at once ("another goat2-host update is running"). Without it an
Ed25519-only update that read "no pin" could publish and activate after a concurrent hybrid update pinned the prefix.
An Ed25519-only release also re-reads the pin right before publish.

Known limit (review R1 P2 / R2 P3, fix forward): for a local archive the release's real channel is known only from its
staged goat2-host. With no `--version`, or with a `--version` naming a non-Stable version that the binary then
contradicts, a keyless Nightly host runs that Ed25519-verified binary's `version` before it refuses a Stable one
(nothing is published). A keyless host already accepts any Ed25519-signed Nightly, so this adds no trust; once the
ML-DSA-65 key ships beside goat2-host every release needs both before anything runs.

| Running build | ML-DSA key here | Pin | Release | Result |
|---|---|---|---|---|
| Nightly / dev | none | no | Nightly, Ed25519 only | accepted (D-2026-12-03-K rollout) |
| Nightly / dev | none | no | Stable tag | refused: Stable needs both |
| Nightly / dev | shipped | any | Ed25519 only | refused: downgrade |
| any | any | yes | Ed25519 only | refused: downgrade |
| Stable | none | any | any | refused: Stable build without an ML-DSA key cannot verify |
| any | shipped | any | both valid | accepted, pin written |
| any | any | any | Ed25519 signature tampered | refused |
| any | shipped, or pin | any | ML-DSA-65 signature tampered | refused |
| Nightly / dev | none | no | ML-DSA-65 signature tampered | ignored (cannot be checked without a key; Ed25519 decides, as for an Ed25519-only release) |

## Algorithm and library

- **ML-DSA-65** is fixed by D-2026-12-03-K (NIST FIPS 204, security category 3; public key 1952 bytes, signature
  3309 bytes). Ed25519 stays the classical half.
- **Library: RustCrypto `ml-dsa` 0.1.2** (default features off, verification only in production code). The
  coordinator preferred `aws-lc-rs` with `ml-dsa` >= 0.1.2 as the fallback. `aws-lc-rs` 1.19.0 exposes ML-DSA-65
  verification only with an **empty context string** (its `src/signature.rs` docs: "Signing and verification use the
  'pure' ML-DSA mode with an empty context string"; `pqdsa/signature.rs` passes no context), so it cannot verify the
  agreed FIPS 204 context without raw `aws-lc-sys` FFI. `ml-dsa` 0.1.2 has `VerifyingKey::verify_with_context`, is
  pure Rust (no cmake/NASM on Windows, no change to the Linux glibc 2.28 floor) and adds 8 small crates.
  Known history: pre-0.1.2 prereleases had a timing side channel (GHSA-hcp2-x6j4-29j7) and accepted repeated hint
  indices (GHSA-5x2r-hc65-25f9); both are fixed by 0.1.2. It has no independent audit and is not a FIPS 140-3 module.
  Verification handles only public data, so timing side channels do not apply here. The Ed25519 half keeps `ring`.
- Sources: FIPS 204 (https://csrc.nist.gov/pubs/fips/204/final), RFC 9881 ML-DSA in X.509
  (https://www.rfc-editor.org/rfc/rfc9881), aws-lc-rs 1.19 `signature` docs
  (https://docs.rs/aws-lc-rs/latest/aws_lc_rs/signature/index.html), RustCrypto signatures
  (https://github.com/RustCrypto/signatures), advisories above.

## Tests (deterministic fixtures, throwaway keys built inside the tests)

Ed25519 keys from fixed seeds (`ring::Ed25519KeyPair::from_seed_unchecked`), ML-DSA-65 keys from fixed seeds
(`SigningKey::from_seed`, `sign_deterministic`). No key is committed.

- `update/release_signature_tests.rs` (every OS): both valid; Stable without the ML-DSA half refused (no signature, no
  key); tampered Ed25519 / ML-DSA / SHA256SUMS refused; a wrong-context or empty-context ML-DSA signature refused;
  wrong key refused; shipped key or pin refuses Ed25519 only (downgrade); Nightly without key accepts Ed25519 only;
  key and signature encodings.
- `update.rs` tests (unix, through `stage_and_publish`): a hybrid local release stages and pins, then an Ed25519-only
  release into the same prefix is refused; a Stable build refuses an Ed25519-only release; a Stable-tagged archive on a
  Nightly host needs both; the host feed download fetches `SHA256SUMS.mldsa65.sig` and refuses when it is missing.

## What the release pipeline must add next (separate slice, owner approval)

1. Generate the ML-DSA-65 release key offline (owner), keep the private key as a release secret beside
   `GOAT2_RELEASE_ED25519_PRIVATE_KEY`, commit `apps/desktop/resources/release-public-key-mldsa65.pem`.
2. `scripts/release/verify-release-artifacts.ts:858`: sign `SHA256SUMS` with ML-DSA-65 and context
   `goat2-release-sha256sums-v1` into `SHA256SUMS.mldsa65.sig`, self-verify against the bundled key (Node 24+ with
   OpenSSL 3.5 `crypto.sign` ML-DSA, or `openssl pkeyutl -pkeyopt context-string:`); `publish-release.ts:341` uploads it.
3. `package-platform-release.ts:454` / `release-types.ts` required server archive entries: ship
   `release-public-key-mldsa65.pem` beside goat2-host. From that release on, hosts require both (policy 3).
4. `scripts/build-dev-app.sh` signing preflight: refuse Stable without the ML-DSA key.

## Follow-ups (other Ed25519-only verifiers, not this slice)

| Verifier | Where | Needs |
|---|---|---|
| Desktop app update manifest (Electron) | `apps/desktop/src/updates/updateIntegrity.ts:129` `verifyDetachedSignatureFile`, keys from `desktopUpdateBackend.ts:292` | ML-DSA-65 half with the same policy before Stable |
| Signed-manifest updater (`--signed-update`) | `crates/goat2-host-service/src/service/updater.rs:178` `verify_manifest_signature` | hybrid keyring or retire the path |

The `--signed-update` route (`config.rs:125-136`, `service/updater.rs:178-201`) stays Ed25519-only: it is a separate
Stable gate (review R1) and must be upgraded or disabled for Stable builds before the first Stable.
GOAT 1 parity (review R1): v1 `scripts/install.sh:196-203` also knows a `preview` channel; GOAT 2's `channel_of`
(`update/release_source.rs:42`) knows Stable and Nightly only, so a future preview channel must decide its signature rule.
| Install scripts | `scripts/install-goat2-server.sh`, `.ps1` (no signature check today) | verify both, or verify via the installed goat2-host |
| Pipeline self-check / signer | `scripts/release/release-types.ts:521` `signEd25519Base64`, `verify-release-artifacts.ts:858` | the signer slice above |

## Status

See the READY / LANDED lines below as they happen.

