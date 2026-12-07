# 2026-12-07 R4-PQ-1: Ed25519 + ML-DSA-65 dual signature for host updates

Branch `goat2_r4_pq1_updater_dual_sig`, base `91f148c7bcc`. Backlog: `docs/backlog/P0.md` (Update signatures are Ed25519 only).

## Problem

`goat2-host update` trusted a release when one Ed25519 signature (`SHA256SUMS.sig`) verified over `SHA256SUMS`. Stable must
also carry a FIPS 204 ML-DSA-65 signature without breaking installed hosts, which fetch only `SHA256SUMS` and `SHA256SUMS.sig`.

## Design (P, revised after audit round 1)

Artifacts: `SHA256SUMS` and `SHA256SUMS.sig` unchanged. New `SHA256SUMS.mldsa65.sig`: one line of canonical padded
base64 of the 3309-byte ML-DSA-65 signature (pure ML-DSA, FIPS 204 context `goat2-release-sha256sums-v1`) over the same
`SHA256SUMS` bytes, never listed in `SHA256SUMS`. Old hosts never request it, so old -> new updates are unchanged.

Trust anchor: `EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM` in `crates/goat2-host-service/src/update/pq.rs`, compiled into the
binary (None until the owner commits `release-mldsa65-public-key.pem` beside it; a unit test keeps the file and the constant
in agreement). Nothing on disk or in the environment can remove or replace it on a shipped build.

| Build | Built-in key | Rule |
|---|---|---|
| any release build (`channel_of` = Stable/Nightly) | present | Ed25519 AND ML-DSA-65 over one in-memory SHA256SUMS |
| stable | absent | refuse every update |
| nightly | absent | Ed25519 only (nightlies before the key ships) |
| local build (`channel_of` = None) | n/a | `--mldsa65-public-key` / `GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH` replaces the built-in key; release builds refuse an override |

Verifier details: strict SPKI PEM (one block, exact 22-byte DER prefix with OID 2.16.840.1.101.3.4.3.18, no parameters, 0 unused
bits, exactly 1952 key bytes, nothing after); signature file <= 8 KiB, canonical base64 of exactly 3309 bytes plus at most one
newline; `verify_with_context` only. Download fetches the ML-DSA file only when required, with `--max-filesize` 8 KiB and a
post-check (no partial file survives), from the tag-pinned base or by replacing the last path segment of the feed's SHA256SUMS URL
(query/fragment refused). `--archive` mode: sibling `SHA256SUMS.mldsa65.sig` or `--mldsa65-signature`; the per-archive Ed25519
mode (`<archive>.sig`) is refused while ML-DSA is required. Order unchanged: signatures -> archive SHA-256 -> unpack -> staged
binary SHA-256 -> exec.

Crate: RustCrypto `ml-dsa` 0.1.2 (Apache-2.0 OR MIT, MSRV 1.87, deps hybrid-array/module-lattice/shake/keccak/signature/
crypto-common/ctutils; `default-features = false`). Its README says it has not been independently audited; `fips204` 0.5.0 (MIT OR
Apache-2.0, MSRV 1.85, pulls rand_core 0.6 + sha3 0.10) publishes no independent audit either. `ml-dsa` was chosen for fewer new
duplicate deps and wider use; both were named by the owner brief. A verifier bug cannot weaken Ed25519: both must pass.

Release side: `assemble` signs exactly when the committed public key exists, requires the secret
`GOAT2_RELEASE_MLDSA65_PRIVATE_KEY` and that it derives that key, self-verifies like the host does, refuses a secret without the
committed key and a production stable without the key; the workflow ignores a secret set before the key is committed. `prepare`
refuses a production stable release when the release commit lacks the key, before any build. `publish-release.ts` uploads the
file, requires it for stable, and refuses a release without it when the newest published release of the channel had one
(monotonic, zero mutations).

Desktop: electron-updater feeds stay Ed25519-only (Electron's BoringSSL `node:crypto` has no ML-DSA); this slice protects the host
updater only and makes no product-wide PQ claim. Desktop feed dual signing and key rotation tooling are R4-PQ-2.

## Audit (A)

Terra (gpt-6.1-terra xhigh) round 1 on the first design: REQUEST_CHANGES. Disposition:

| Finding | Change |
|---|---|
| P1 key presence on disk is mutable (deletion downgrade, archive without key) | key compiled in; no on-disk ML-DSA key on shipped builds |
| P1 env/CLI override weakens two-key protection | overrides only on local builds; release builds refuse them |
| P1 workflow once-enabled guard | committed key file (reviewed) drives signing; publish refuses dropping the file after a channel shipped it; prepare refuses stable without key |
| P1 crate not audited | recorded above; dual signature keeps Ed25519 floor |
| P1 Node <-> Rust interop | fixture `update/tests/mldsa65_interop.json`: same seed gives byte-identical SPKI, Node sig verifies in Rust, Rust sig verifies in Node |
| P1 fetch bounds, URL derivation, feed trust | 8 KiB curl cap + post-check; segment replacement; channel/trust never from the feed |
| P2 strict encodings | as above, with negative tests |
| P2 assembly reruns / publish allowlist | sig excluded from SHA256SUMS, stale sig removed, publish allowlist and size bound |
| P2 macOS version reuse compares executables only | the key is inside the executables now |
| P2 desktop scope | stated as host updater only |
| key rotation | not supported yet: documented in RELEASE.md section 6, R4-PQ-2 |

Terra round 2 on `8259adcb6c0` (implementation): REQUEST_CHANGES. Disposition:

| Finding | Change |
|---|---|
| P1 dispatch of an older commit runs that commit's publisher without the guard | `scripts/release/mldsa65-publish-guard.ts`, run in `publish` from `github.workflow_sha` (sparse checkout `trusted-policy/`) right before publishing |
| P1 key continuity: a release under a new key strands hosts pinned to the old one | the gate requires the candidate to verify under the workflow commit's key and the newest published release of the channel to verify under the same key; a channel that shipped the signature cannot turn it off |
| P2 the file/constant agreement is only a unit test | fix forward (R4-PQ-2): check each packaged goat2-host's embedded key in the platform verifier |
| P2 SHA256SUMS/.sig/feed/latest downloaded under the 2 GiB cap | each now has its own curl cap (1 MiB / 64 KiB / feed bound / 1 KiB) besides the post-checks |
| P2 rotation, desktop scope | unchanged: documented, R4-PQ-2 |

Residual: a `goat2-v*` tag push runs the workflow file of the tagged commit; tag creation is admin-only (tag ruleset), so an
old-commit tag is an admin action, not a dispatch input.

## Check (C)

Terra round 3 on `abaca6ec2b5`: **APPROVE** (no P0/P1). P2 fix-forward items for R4-PQ-2: cross-channel and durable key
continuity beyond the newest same-channel release; protect workflow refs (dispatch of a stale workflow ref, old tag pushes)
or pin policy independently; check each packaged binary's embedded key. Done in this PR: the gate bounds the downloaded
previous-release SHA256SUMS / signature sizes, not only the API's reported sizes.

| Command | Result |
|---|---|
| `cargo test -p goat2-host-service` | 403 passed, 0 failed, 1 ignored |
| mutation: drop `pq::verify_sums` in `verify_signed_sums_once` | 2 tests fail (corrupt/foreign sig, download); restored |
| `cargo clippy -p goat2-host-service -p goat2-host-cli --tests -- -D warnings` | clean |
| `cargo check -p goat2-host --tests` | clean |
| `node --test scripts/release/mldsa65.test.ts scripts/release/publish-release.test.ts scripts/release/verify-release-artifacts.test.ts` | all pass |
| `cd apps/desktop && node --test 'src/updates/*.test.ts'` | 175 passed (desktop unchanged) |
| `pnpm check:ratchets`, `node scripts/check-discipline.ts` | pass, 0 findings |

NOT RUN: `cargo test --workspace`, a real release workflow run (needs the owner's key and secret), Windows/macOS host tests.
