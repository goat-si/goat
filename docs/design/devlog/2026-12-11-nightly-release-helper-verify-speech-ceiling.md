# 2026-12-11: Nightly release blockers: helper verify and the speech engine ceiling

## Goal

Unblock `goat2-release.yml` run 48742324260 (`goat2-v0.1.0-nightly.20261211.2`). It failed on two deterministic
build blockers: `Desktop macOS arm64` (`build-computer-use-helper: the built helper does not verify`) and
`Desktop linux x64` (`Error: speech engine exceeds 60 MB`).

## Evidence and root causes

- Helper (observed with `codesign -d -r-` on a binary signed with the release Developer ID identity): codesign
  prints back the designated requirement from `goat_mac_release_requirement` (`scripts/lib/mac-sign-identity.sh`)
  with each `exists` written as `/* exists */`, and with the plain team ID unquoted. `verify()` in
  `scripts/build-computer-use-helper.sh` only stripped quotes and whitespace before comparing, so the two
  `exists` matches never compared equal. Every team-signed Nightly or Stable helper failed. Dev requirements have
  no `exists` and passed. `codesign --verify -R=` accepted the same signature, so only the text comparison was wrong.
- Speech engine (reported from `npm view`): `@transcribe-cpp/linux-x64-cpu-vulkan@0.4.1` unpacks to 66,597,314 bytes
  (63.5 MiB) against the 60 MiB default in `scripts/stage-speech-engine.sh`; linux-arm64 is 52.4 MiB and win32-x64
  53.6 MiB.

## Decisions

- The comparison moved to `goat_mac_requirement_text` / `goat_mac_requirement_same` in
  `scripts/lib/mac-sign-identity.sh`, so `scripts/test-mac-sign-identity.sh` tests it. Only the exact comment
  `/* exists */` becomes `exists`; any other comment still mismatches.
- `verify()` names the failed check on stderr (`... does not verify: <check>`), for both the cached and the built
  helper; stdout still carries only the helper path.
- The speech engine default ceiling is 80 MiB: room over the 63.5 MiB engine, and a multi-hundred-MB engine is
  still refused. `GOAT2_SPEECH_ENGINE_MAX_MB` still overrides it.

## Proofs (observed)

- RED `673ac56595`: `bash scripts/test-mac-sign-identity.sh` failed "release requirement does not match codesign's
  printout with /* exists */"; GREEN after the fix: "all passed".
- RED (speech test commit before the fix): `node --test scripts/stage-speech-engine.test.ts` 1 pass / 2 fail with
  "speech engine exceeds 60 MB" for the 66,597,314-byte engine; GREEN: 3 pass / 0 fail.
- Live: `scripts/build-computer-use-helper.sh --channel nightly` on a Mac with the release Developer ID identity
  built, signed (team U9ATA49N28, secure timestamp) and verified the Nightly helper; a second run reused the
  cache with an empty stderr; a cached helper with a broken seal printed "does not verify: codesign --verify
  --strict --deep fails" and was rebuilt. `--channel dev` with the same identity also verified.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings; `pnpm check:ratchets`: exit 0; shellcheck on the
  four touched scripts: clean.
- `scripts/test-dev-app-signing-preflight.sh`: every helper case passes; its 5 `build-dev-app.sh` failures (release key
  source, `GOAT2_ELECTRON_RUN_AS_NODE`) are identical on `origin/goat2` `853902ddd3` and are not in this change.

NOT RUN: `goat2-release.yml` itself (the coordinator re-runs the Nightly release after the merge); the Linux x64
staging against the real package on Linux (the test fakes the package at the real size).
