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
- `--archive` mode: absent only when `symlink_metadata` of the sibling path fails with `NotFound` and no
  `--mldsa65-signature` was given. Any other error, a given path that is missing, an empty file, a symlink (dangling
  too) or a directory is refused;
- the per-archive Ed25519 mode (`<archive>.sig`, no SHA256SUMS) carries no ML-DSA-65 signature: allowed under `prefer`,
  refused under `require`. `--mldsa65-signature` is refused there and on downloads, so a given path is never ignored.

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


## Audit (A)

Terra (gpt-6.1-terra xhigh) plan audit on this memo: REQUEST_CHANGES, no P0. Disposition:

| Finding | Change |
|---|---|
| P1 auto-update loses an opt-in `require`: a transient systemd unit does not inherit the host's environment | `server_update_argv` carries `--mldsa65-policy <policy>` read from the host's `GOAT2_RELEASE_MLDSA65_POLICY` (`pq::policy_from_env`); a malformed value stops the update; test parses the argv back |
| P1 filesystem errors read as absent | `sibling_signature_if_present`: only `ErrorKind::NotFound` is absent; a directory, a dangling symlink, an empty file or an unreadable folder is refused under both policies (tests) |
| P1 an explicit `--mldsa65-signature` silently ignored in direct archive mode | refused unless the signed-SHA256SUMS archive mode is selected, and refused on downloads |
| P2 source precedence | the flag wins over the variable (both land in `Options::mldsa65_policy`); stable refuses `prefer` from either; nightly may lower to `prefer` (owner brief) |
| P2 test matrix | mirror test covers 404, 404 after an allowed redirect, 403, 500, empty, oversized, foreign, off-host redirect, for host feed and release base, under both policies |

Terra code review round 1 on `fdbe479bb`: REQUEST_CHANGES. Disposition:

| Finding | Change |
|---|---|
| P1 `goat2 update apply` (`crates/goat2-host-cli/src/cli/update_cmd.rs`) built `Options` without the policy variable | `execute_apply` reads `pq::policy_from_env` (malformed = `invalid_mldsa65_policy`) and passes it to `execute_apply_with_policy`; test: require refuses on a keyless build, prefer reaches the Ed25519 check |
| P1 keygen's lexical repo check (a `..keys` folder, a symlink into the repo) | parent folder and repo root resolved with `realpath`, whole-segment comparison; tests for both cases |
| note: GOAT 1 `packages/v1/client-runtime/src/connection/outdatedHostUpdate.ts:71` recovers a host blocked by the protocol gate | separate client path, no signature policy; out of scope |

Mutation proof: making `pq::check` skip a present signature under prefer fails 3 tests (`check_applies_the_two_phase_table`,
`a_corrupt_oversized_or_foreign_ml_dsa_signature_is_refused`, `a_pq_host_downloads_the_ml_dsa_signature_under_both_policies`); restored.

Terra code review round 2 on `b7db3b518`: REQUEST_CHANGES. Disposition (fixed without a third round, per the two-round rule):

| Finding | Change |
|---|---|
| P1 the signed manifest pipeline (`goat2-host update --manifest --candidate --target`, `crates/goat2-host-service/src/service/updater.rs`) applied Ed25519-only binaries on stable and under require | `signed_manifest_mldsa_gate` at the top of both `run_signed_cli_update*`: prefer only; `--mldsa65-policy` / the variable parsed into `SignedUpdateCliOptions`; tests through the real entry point (require refuses, target untouched; bad value refused) and the stable/nightly matrix. This was open since R4-PQ-1 (its stable refusal covered only the archive path) |
| P2 the `goat2 update apply` test calls `execute_apply_with_policy`, so it does not prove the variable is read | fix forward: a test of the real entry needs process environment changes (`unsafe set_var` under edition 2024) or a subprocess harness |

## Tests (red -> green)

- `pq_tests.rs`: policy resolution matrix (defaults, opt-in, stable downgrade refused, unknown value), `check` matrix
  (present+valid, tampered sums, tampered signature, wrong key, truncated, malformed, absent) for both policies.
- `pq_stage_tests.rs` end to end through `stage_and_publish_trusting`: valid pair passes in both phases; tampered
  SHA256SUMS, Ed25519 signature, ML-DSA-65 signature, wrong key, truncated signature refused in both and never run the staged
  binary; Ed25519-only release passes `prefer`, refused under `require`.
- `release_tests.rs` over a local mirror: 404 is absent (prefer stages, require refuses), 500 and oversized bodies refused in
  both phases.
- Node signer -> Rust verifier: the existing interop fixture (`update/tests/mldsa65_interop.json`).
