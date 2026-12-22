# Signed binary delta updates: production wiring (P1-01)

## Goal

A GOAT 2 host that kept the archive of its installed release updates by downloading a small signed
patch, and rebuilds the exact release archive the signed `SHA256SUMS` lists. Anything recoverable
falls back to the full download. Anything that looks like tampering stops the update. Host, Desktop
and release CI use one patch format, `G2DT` version 1.

Work class C4 (release, signing, update security). The lane may push a branch or hand over a bundle.
It may not merge.

## Baseline & Audit Evidence

Baseline `0d6a765007cd3ffe4bef10f4c20489e06bd1ace5` (`origin/goat2`, 2026-12-22).

Observed in the code:

- `evaluate_delta_update_plan` and `apply_delta_file` have no caller outside tests.
- `crates/goat2-host-service/src/update/release.rs` downloads the full archive before it checks the
  signed sums.
- `apps/desktop/src/updates/updateCache.ts` deletes every finished installer at the next start, so
  Desktop never has a base to patch from.
- `scripts/release/verify-release-artifacts.ts` never wrote a `delta` field into a feed. No released
  feed carries a `G2D1` patch.
- The host feed the release writes has no `serial`.

Observed on published nightlies (`goat2-v0.1.0-nightly.20261221.2` to `goat2-v0.1.0-nightly.20261222.2`,
Rust `G2DT` generator, 2026-12-22):

| Artifact | Full size | Patch size | Patch / full |
|---|---|---|---|
| Linux x64 host `.tar.gz` | 294,384,156 | 263,720,018 | 89.6% |
| Windows x64 host `.zip` | 315,302,684 | 242,557,162 | 76.9% |
| macOS Desktop `.dmg` | 427,917,852 | 349,279,262 | 81.6% |
| Windows x64 Desktop installer | 494,817,266 | 433,344,554 | 87.6% |

The release rule drops a patch larger than 70% of the target, so none of these four would be
published. The archives are compressed, and the largest file in them (`goat2-host`, 444 MB
unpacked) changes in every build. See Open Gaps.

## Decisions

D1. **Order of work in a host download.** The small signed files come first: feed or `latest`,
`SHA256SUMS`, signatures. The target policy and the signatures are checked, then the archive is
obtained by patch or by full download. The existing private stage then checks the archive digest again.

D2. **Error classes.** `DeltaError::should_fallback_to_full` decides. A download failure or a non-2xx
answer for the patch is recoverable. A redirect to a disallowed host is `DisallowedUrl` and stops the
update. A 404 for the manifest means "not published". Any other failure to fetch the manifest stops
the update, like the other optional release file (`SHA256SUMS.mldsa65.sig`).

D3. **When a patch is attempted.** Only when a base archive is cached, deltas are not disabled, and the
target is an advance: reinstalling the running version, a downgrade and a channel change never have a
matching patch, so they take the full path without reading the manifest. A local build without a
channel attempts it.

D4. **Serial floor is read, never written, from a delta manifest.** `admit_feed_serial` refuses a host
feed without a serial once its channel has a floor. Host feeds carry none today, so recording the
manifest serial would stop every later update.

D5. **Host base cache.** `<prefix>/delta-base/<version>/<asset>`, folder mode 0700 (owner-only DACL on
Windows). The verified copy already in the private stage is renamed into place after activation, then
other generations are removed. A failure to store is a warning. A symlink or non-regular file at the
cache root, version folder or archive stops the update with the path and the `--no-delta` way out.
With deltas disabled nothing is stored.

D6. **Opt-out.** `goat2-host update --no-delta` or `GOAT2_UPDATE_DISABLE_DELTA=1`. The variable covers
`goat2 update apply` and automatic updates: the host reads it and starts the updater with `--no-delta`,
because neither a transient systemd unit nor a one-shot Windows task inherits the host's environment.

D7. **One TypeScript implementation.** `apps/desktop/src/updates/g2dt.ts` (format and streaming
applier) and `apps/desktop/src/updates/deltaManifest.ts` (validation, canonical bytes, signature
check, plan) use only Node built-ins. `scripts/release/binary-delta.ts` imports them, so the release
proves each patch with the applier Desktop ships.

D8. **Encoder.** TypeScript, with the same 64-bit rolling hash and match rules as `diff.rs`. The op
stream is byte-identical to Rust. The compressed bytes may differ because the zlib encoders differ.
Running the freshly built host binary in the job that holds the signing keys was rejected.

D9. **Desktop discovery.** Desktop reads `delta-manifest-<os>-<arch>.json` beside the installer URL of
the signed feed. The manifest version must equal the feed version. The descriptor target digest must
equal the feed's installer digest, so the signed feed stays the authority and no second serial floor
is needed. (A rollback re-signs the feed with a new serial for an older release, whose manifest keeps
its old serial. A floor there would block the rollback.)

One manifest per platform serves host and Desktop, in the host's terms. Desktop maps its own values:

| Field | Manifest | Desktop value |
|---|---|---|
| `toVersion`, `fromVersion` | `goat2-v<version>` | `goat2-v` + feed version, `goat2-v` + app version |
| `platform` | `darwin-arm64`, `linux-x64`, `windows-x64`, ... | `win32` becomes `windows` |
| `channel` | `stable` or `nightly` | derived from the version, never from the feed channel (`latest`, `rc`, `canary`) |

Desktop has the same two error classes. `DeltaFallback` covers a missing manifest or base, network
errors, limits and corrupt or mismatched patches. `DeltaSecurityError` covers an invalid manifest, a bad
or missing required signature, expiry, a wrong version, platform or channel, a disallowed URL or
redirect, and a recorded base that is a symlink or not a regular file. `downloadUpdate` rethrows
`DeltaSecurityError`, so the full installer is never requested after one.

D10. **Desktop base retention.** A verified installer is kept after installation only when its own
release published a manifest with a patch for that installer. The disk cost (about 430 MB) then starts
only on channels that really ship patches. `updates/.delta-base.json` records version, file name and
digest. All three prune sites keep the recorded installer of the running version, so it survives the
download of a newer one that is not installed yet. The next start after an installation drops it. A
manifest read only to decide retention never fails the update.

D11. **Desktop ML-DSA-65.** Same table as the host: with no built-in key Ed25519 alone decides. With a
key, a signature that is present must verify, and stable requires one. The key constant is null, like
the host's, until the owner commits the release key.

D12. **`G2D1`.** The generator is deleted. The reader moves to `legacyDeltaG2d1.ts` and runs only for a
feed whose envelope signature was verified.

D13. **CI.** A step without secrets downloads and verifies the bases, a second step (`assemble`) signs.
A prior release that is missing, unsigned or does not verify is never used, with a workflow warning.
Free disk space is checked before each download, newest prior first. A release never fails because a
prior could not be used. It does fail when a generated patch does not rebuild its target.

D14. **Windows.** `goat2-windows-release.yml` hands its signed files to the `assemble` job, which
generates the Windows patches with the others. That workflow needs no change.

D15. **Name of the rebuilt archive.** The patch writes `reconstructed-<asset>`, which is renamed to
`<asset>` in the same private folder once its digest matches. `SHA256SUMS` lookup and the staged
release kept for offline activation both go by that name.

## Plan

Loop: satisfy the PRD, one work phase (P, A, B, C, D). Non-goals: patching unpacked trees or running
executables, key distribution, mobile, changing how archives are packed. Stop when every acceptance
criterion has fresh proof, or a blocker is reported.

| Step | Files | Change |
|---|---|---|
| 1 | `crates/goat2-host-kit/src/delta_ota/{mod,fs_guard,manifest,tests}.rs` | `hash_regular_file`, `SignedDeltaManifest::to_canonical_json`, golden interop test |
| 2 | `crates/goat2-host-service/src/update/delta_base.rs` (new) | cache lookup, store, rotation |
| 3 | `.../update/delta_apply.rs` (new) | fetch manifest, plan, fetch patch, apply, fallback |
| 4 | `.../update/{release,run,serial,delta_manifest}.rs`, `update.rs` | split download, typed redirect error, retained stage, `no_delta`, floor reader |
| 5 | `crates/goat2-host-cli/src/cli/update_cmd.rs`, `crates/goat2-host-service/src/service/{updater/cli,updater_fence}.rs`, host README | new option field, flag routing, forwarded variable, docs |
| 6 | `apps/desktop/src/updates/{g2dt,deltaManifest,legacyDeltaG2d1}.ts` (new), `deltaOta.ts`, `updateFeedOffer.ts`, `ElectronUpdaterAdapter.ts`, `desktopUpdateBackend.ts`, `updateCache.ts` | streaming applier, verification, retention, wiring |
| 7 | `scripts/release/binary-delta.ts`, `release-deltas.ts` (new), `fetch-prior-releases.ts` (new), `mldsa65.ts`, `verify-release-artifacts.ts` | encoder, generation, signing, `--delta-base-dir` |
| 8 | `.github/workflows/goat2-release.yml` | fetch step, `DELTA_PRIOR_RELEASES` (default 3, 0 disables, at most 10), longer job limits |

Verifiers: `cargo fmt --check`, Clippy and tests of the three crates, the Desktop and release Node
tests on Node 26.12.1, `tsc` for Desktop, `python3 scripts/check-layers.py --manifests`,
`pnpm check:ratchets`, and a run of the generator on the published archives above.

Every conditional path is driven by a test:

| Path | How the test triggers it | Observable |
|---|---|---|
| patch applied | mirror serves manifest and patch, base cached | archive route never requested |
| 404 manifest, no base, disabled, not an advance | remove route, clear cache, set flag, change version | full archive requested |
| each recoverable error | altered base, patch bytes, target digest, op stream, limits, 404 patch | full archive requested, no scratch file left |
| each hard error | altered Ed25519 or ML-DSA-65 signature, missing required one, expired, low serial, disallowed URL or redirect, symlinked base | error, archive route never requested |
| rotation | two activations | one generation left |
| staged patch update | `--stage-only` with a patch, then activation with the mirror gone | same version published offline |
| Desktop hard error | altered signature, expiry, URL, redirect, symlinked base | installer URL never requested |
| Desktop retention | download, quit before installing, start again, install, start again | base of the running version kept, older one dropped |
| both directions of the format | Rust patch applied in TypeScript, TypeScript patch applied in Rust, manifest signed in TypeScript checked in Rust | exact target bytes |

Field chain for `Options.no_delta`: parsed in `Options::parse`, read in `delta_apply` and `run`, not
serialized (process-local). Bypass record for the 70% rule and signature checks: executed by the
`assemble` job and by each client. A person with the release keys can publish anything the clients
accept, as today.

Rollback: remove the manifest from a release, set `DELTA_PRIOR_RELEASES=0`, or use the opt-out.

Process note: the loop's command-line tool is not installed on this machine, so phase evidence is kept
here. No separate architect consultation was held. The PRD supplied the design, and the plan goes to
an independent audit.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p1-01-delta-ota-wiring` | P1-01 lane | everything above | see the pull request |

## Audit log

Plan audit round 1 (independent reviewer, 2026-12-22): three P1 findings, all folded in. Desktop version,
platform and channel mapping (D9), the opt-out variable in automatic Linux updates (D6), and Desktop
hard errors that the existing catch-all would have turned into a full download (D9). P2 findings on the
rebuilt archive's name (D15) and Desktop retention (D10) were folded in as well.

Encoder check before implementation: on the published Linux archives above, the TypeScript and Rust op
streams have the same SHA-256. Encoding took 31 s and applying 2.7 s with Node 26.12.1.

Plan audit round 2 (same reviewer): PASS, no open P0 or P1. Its P2 notes on keeping two base records,
the Windows one-shot task's opt-out and an interrupted full download were taken into the build.

Diff review round 1 (a second independent reviewer) of `c921bc5854`: no way found to get an unsigned or
altered manifest or patch accepted. One P1, on the host stopping when the manifest cannot be fetched,
is behavior the requirements ask for (gap 2). Fixed after it: a custom feed whose sums have another name
could no longer update (the new test failed first), patches are skipped when the disk is short, a Desktop
test ties its ML-DSA-65 key to the committed file, and the opt-out has tests.

## Verification Proofs

Diff review round 2 of `a2e29db06d` (same reviewer): PASS, no open P0 or P1. It read the requirements and
now rates the manifest question P2, for the owner. Its P3 notes are gaps 6 and 7.

Linux x64, Node 26.12.1, on the code of `a2e29db06d` unless a line says otherwise:

| Check | Result |
|---|---|
| Clippy, `goat2-host-service`, all targets, warnings denied | exit 0 |
| Clippy, `goat2-host-kit` and `goat2-host-cli`, same flags, before `c921bc5854` was committed | exit 0 |
| `cargo test -p goat2-host-kit --lib delta_ota` | 11 passed |
| `cargo test -p goat2-host-service --lib -- update` | 390 passed, 1 ignored |
| `cargo fmt --all --check`, `check-layers.py --manifests` | exit 0 |
| Desktop `src/updates` tests and `tsc` | 360 passed, 1 skipped, `tsc` exit 0 |
| `scripts/release` tests | 287 passed, 9 skipped, 1 failed (below) |

- The failing release test is `signpath-workflows.test.ts`, "split cross-build". It replaces `HOME`, and
  rustup then finds no default toolchain on this machine. An export of the baseline fails the same way.
- `pnpm check:ratchets` cannot finish here: it needs `oxc-transform-react`, and `apps/web` has no installed
  packages. `scripts/disk-preflight.sh` refuses this machine (kache and OpenSSL headers missing), so
  nothing was installed. With the two React Compiler ratchets left out by a scratch hook, that run
  found `os-side-effect-apis` at 2 of 0 and unsorted translation keys. Both came from this change and
  are fixed: the rule's analyzer reports nothing for the file and the translation tests pass 7 of 7.
  Every other ratchet was within its cap. No cap or allowlist changed.
- Comparing the two URL checks showed that Desktop accepted `https://[::ffff:0.0.0.0]/`, which the Rust reader refuses.
  The new test failed on that address before the fix.

NOT RUN: `react-compiler-bailouts`, `react-compiler-unlisted-bailouts` (no React source changed).
NOT RUN: macOS and Windows, live update of an installed app, the release workflow on GitHub.

## Open Gaps

1. Current release archives do not produce patches under the 70% rule (table above). Repacking the
   Linux host archive with `gzip --rsyncable` gives 65.3%. Diffing the uncompressed tar gives
   149,814,364 bytes, 50.9% of the full download, with 2,965,281 ops (limit 1,000,000) and a different
   reconstruction contract. Packaging is outside this lane.
2. Decision for the owner: a delta manifest answered with anything but 200 or 404 (a 403 from a mirror, a
   503, a body over 256 KiB) stops a host update and names the opt-out. The requirements ask for this.
   Desktop, for which they name no rule, downloads the full installer. The diff review would fall back on
   both, because a server that can answer 500 can also answer 404. Automatic updates leave a release to a
   person after 3 failures (`crates/goat2-fleet/src/auto_update.rs`).
3. The 256 MiB patch limit would still exclude the measured macOS and Windows Desktop patches if only the
   70% rule changed. The Windows installer is at about 92% of the 512 MiB file limit.
4. A new manifest field or `schemaVersion` must use a new file name: older clients refuse unknown ones and
   stop the update. A server that answers a missing manifest with a 200 HTML page has the same effect.
5. Desktop shows no progress while a patch downloads and is applied.
6. Reading the opt-out variable from the environment, and the lines that use it in `update.rs`,
   `update_cmd.rs`, `auto_update_detached.rs` and `desktopUpdateBackend.ts`, have no test. Parsing its value
   and passing `--no-delta` do.
7. The release checks free space in its own folder, but rebuilds each patched file in the system temporary
   folder. On a separate small disk that could still fail the release.
