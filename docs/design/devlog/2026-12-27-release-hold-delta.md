# Stable hold and signed archive deltas

Base `ec552f629f58270a248a636c8b0fc0f9b07bf389` on `origin/goat2`. Branch
`feat/release-stable-hold-guard-and-rsyncable-delta-ota`.

## Plan and audit

- Trace Stable cuts, preflight, prepare, promotion planning, execution and publication. Block if either hold is active or malformed. Keep rollback writing the canonical variable and preserve Nightly and release dry runs. Check policy before minting write credentials even for older candidates.
- Exercise the Linux host packager, signed manifest, patch budget and byte reconstruction. Use the same archive policy for Linux Desktop and macOS host. Preserve ownership, metadata exclusions and full downloads when rsyncable compression is unavailable.
- Inspected `scripts/release/release-deltas.ts`, `crates/goat2-host-service/src/update/delta_apply.rs` and `crates/goat2-host-kit/src/delta_ota/format.rs`. Both sides already use G2DT v1 for .g2dt. G2D1 belongs to a separate Desktop compatibility reader.
- Run negative cases before changes, then release suites, Rust updater and codec checks, formatting, ratchets, discipline and independent review. Deliver a local bundle only.

## Implementation and proof

- On the base, five new hold tests failed. The packager also skipped the patch for a 317-byte insertion because it exceeded 1,105,045 bytes on a 1,578,785-byte target. The gzip fallback probe and compressor assertions failed as well.
- `c4bc8c3521927082084671b0c7f87e2946e75dc7` checks both names with one inactive-value list. Missing Actions bindings fail closed. The pre-token publish check uses the workflow's trusted policy, even for an older candidate.
- `097a3bcfd9fd4a8e05b4601a0f8708eaf61e644c` changes all three updatable tar writers. Only an unavailable gzip capability selects ordinary compression. A packaging error propagates. The existing patch budget and signed target verification stay in force. Synthetic cross-build tests select a foreign architecture so version verification scans the fixture instead of executing an ELF header.
- At the implementation tip, `node --test scripts/release/*.test.ts scripts/goat2-release.test.ts` passed 447 with 9 reported skips and zero failures. Used Node 26.12.1 and Bash with startup files disabled so local shell settings could not displace the cross-build test's command fixtures. The signed Linux patch was 46,831 bytes for a 1,592,628-byte archive. Both manifest signatures verified and the reconstructed bytes matched.
- `cargo test --locked -p goat2-host-service -p goat2-host-kit` passed with one ignored test, including the cross-language vectors, signed archive application and base rotation. `node scripts/check-discipline.ts origin/goat2 HEAD` found zero issues. A supplemental strict TypeScript comparison reported identical diagnostics on base and candidate.
- NOT RUN: actionlint (unavailable), platform-specific skipped checks, live release, hosted CI and native signing. See the delivery report for the final commit's checks and review.

## Live recheck after review

- Review of `097a3bcfd9fd4a8e05b4601a0f8708eaf61e644c` identified that Actions variable bindings can be older than a hold. Two new regressions failed on `c68b3c7cd77caad22dd356145e16fd86ec5f0b6f` for the workflow call sites and the real promotion write port.
- Both workflows now read the live source variable list before creating a write token and again at publication. A failed request or incomplete list blocks the write. The runbook covers legacy holds and read access. The preflight, promotion and publish suites passed 43 tests, including a second-page hold, a canonical hold, denied access and incomplete pagination.
- NOT RUN: live repository variable reads or credential configuration. Tests use controlled responses.

## Local CLI variable access

- The second independent review confirmed the workflow and runbook fixes at `728f9d44075c6b09effdb1c52496fc56d9a1b163`. It flagged that both local CLI ports still accepted an ambiguous HTTP 404 as an absent variable.
- Two local tests reproduced the bypass before the correction. Both CLI ports now use the same complete, paginated collection validation as the workflow. The targeted cut and promotion suites passed 37 tests, including HTTP 404, incomplete results, verified absence and a second-page legacy hold.
- The coordinator will inspect this last commit directly under the two-round limit. NOT RUN: third independent review.
