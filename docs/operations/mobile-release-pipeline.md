# GOAT 2 mobile release pipeline

This pipeline has two permanent native identities. Every run starts in dry-run mode and every publish step is behind a protected GitHub Environment.

| Channel | iOS | Android | Distribution |
|---|---|---|---|
| `nightly` | `GOAT2Native`, `Preview.xcconfig`, `si.goat.goat2.native`, App Store Connect App ID `6849753575`, TestFlight group `GOAT 2 Native Beta` | `preview`, `si.goat.goat2.native`, signed split and universal APKs, tag `goat2-native-android-v<version>-nightly.<date>.<n>`, feed `feeds/android-nightly.json` | GitHub release in `goat-si/goat2-releases` and TestFlight beta |
| `stable` | `GOAT2ProductionCutover`, `ProductionCutover.xcconfig`, `si.goat.goat2.mobile`, App Store Connect App ID `6841968709`, TestFlight group `GOAT 2 Beta` | `production`, `si.goat.goat2.mobile`, signed AAB, tag `goat2-android-v<version>`, feed `feeds/android-latest.json` | TestFlight and the App Store review handoff, plus Google Play |

The bundle IDs, application IDs, schemes, flavors, App Store Connect IDs and default TestFlight groups are validated by `scripts/release/mobile-release-config.ts`. A cross-channel ID, malformed tag, non-lowercase 40-character source SHA, or version code at or below the RN floor is rejected.

## Nightly to Stable efficiency

There are two independent efficiency levels.

1. A Stable run can set `source_nightly_tag`. The source job verifies that the Nightly tag exists in `goat-si/goat2-releases`, resolves the tag to one immutable commit SHA, and checks the release notes for that SHA. Build jobs check out that SHA. The Apple and Google shells are re-signed for `si.goat.goat2.mobile`, while the Rust FFI bytes stay bound to the source SHA.
2. A Stable run can set `ffi_run_id` to a successful Nightly mobile workflow run. The workflow checks the run conclusion, workflow path and exact head SHA, downloads the platform FFI artifact, verifies `ffi-manifest.json` and `SHA256SUMS`, and skips `build-goat-pen-rs.sh`. Stable never accepts an artifact whose manifest SHA differs from the resolved source SHA.

If neither optional input is set, the run is an explicitly direct Stable build. It builds FFI at the dispatched immutable SHA and is reported as a direct build rather than a Nightly promotion. When both inputs are set, both must resolve to the same SHA.

## iOS operator commands

Dry-run Nightly validation and archive planning

```bash
gh workflow run mobile-ios-release.yml -R goat-si/goat --ref goat2 \
  -f channel=nightly -f build_number=32 -f beta_group='GOAT 2 Native Beta' \
  -f publish=false -f dry_run=true
```

Stable promotion from a verified Nightly source and reusable FFI run

```bash
gh workflow run mobile-ios-release.yml -R goat-si/goat --ref goat2 \
  -f channel=stable -f build_number=33 -f beta_group='GOAT 2 Beta' \
  -f source_nightly_tag=goat2-native-android-v1.2.3-nightly.20261226.1 \
  -f ffi_run_id=123456789 -f publish=false -f dry_run=true
```

To upload and hand the build to TestFlight, use the same command with `publish=true` and `dry_run=false`. Stable App Store review submission remains an owner-approved handoff after the upload. The legacy `native-ios-promote.yml` workflow continues to accept `goat2-ios-v<version>-b<build>` tags.

## Android operator commands

Nightly APK release validation

```bash
gh workflow run mobile-android-release.yml -R goat-si/goat --ref goat2 \
  -f channel=nightly -f version_code=102 -f version_name=1.2.3 \
  -f play_track=none -f publish=false -f dry_run=true
```

Stable AAB promotion from Nightly

```bash
gh workflow run mobile-android-release.yml -R goat-si/goat --ref goat2 \
  -f channel=stable -f version_code=103 -f version_name=1.2.3 \
  -f play_track=internal \
  -f source_nightly_tag=goat2-native-android-v1.2.3-nightly.20261226.1 \
  -f ffi_run_id=123456789 -f publish=true -f dry_run=false
```

Zero-rebuild Play track promotion uses the existing version code. It does not run Gradle or rebuild FFI.

```bash
gh workflow run mobile-android-release.yml -R goat-si/goat --ref goat2 \
  -f channel=stable -f version_code=103 -f version_name=1.2.3 \
  -f play_track=none -f promote_from_track=internal -f promote_to_track=alpha \
  -f publish=true -f dry_run=false
```

Track promotion is limited to `internal -> alpha -> production`. The helper verifies that the version code exists on the source track and reads it back after the target track update.

## Required GitHub Environments and secrets

Create these protected environments outside this change. Each environment needs required reviewers, self-review prevention and a deployment-ref policy suitable for release runs.

### `goat2-ios-release`

- `ASC_KEY_ID`
- `ASC_ISSUER_ID`
- `ASC_PRIVATE_KEY`
- `ASC_EXPORT_OPTIONS_PLIST`
- `IOS_SIGNING_CERTIFICATE_P12_B64`
- `IOS_SIGNING_CERTIFICATE_PASSWORD`
- `IOS_SIGNING_KEYCHAIN_PASSWORD`
- `IOS_PROVISIONING_PROFILE_B64`

### `goat2-android-release`

- `GOAT_ANDROID_KEYSTORE_B64`
- `GOAT_ANDROID_KEYSTORE_PASSWORD`
- `GOAT_ANDROID_KEY_ALIAS`
- `GOAT_ANDROID_KEY_PASSWORD`
- `GOAT_ANDROID_GOOGLE_SERVICES_JSON`
- `GOAT_ANDROID_NIGHTLY_CERT_SHA256`
- `GOAT_ANDROID_STABLE_CERT_SHA256`
- `GOOGLE_PLAY_ACCESS_TOKEN`
- `GOAT2_RELEASES_TOKEN`

The certificate values are the SHA-256 fingerprints of the configured upload certificates. The workflow reads them from the protected environment and never embeds them in source. The Google Play access token must be scoped to the Android Publisher API for `si.goat.goat2.mobile`.
The Apple certificate and provisioning profile must be valid for the selected App Store Connect identity. The protected export-options plist supplies the matching distribution method and profile names.

Source verification has only read permissions. Signing and publish credentials are absent from source-resolution jobs. `publish=false` or `dry_run=true` performs no App Store Connect, Google Play, GitHub release or feed mutation.

## Verification and failure handling

Run the focused checks from the repository root.

```bash
node --test scripts/release/mobile-*.test.ts scripts/release/native-ios-promote.test.ts
python3 scripts/check-workflow-pins.py
node scripts/check-discipline.ts origin/goat2 HEAD
pnpm check:ratchets
```

The Android helper verifies signed artifact type, package identity, version code, certificate fingerprint, exact FFI manifest and SHA-256 checksums before upload. The iOS workflow asserts the selected bundle ID and runs `check-archive-symbols.sh` against the archive before any App Store Connect handoff.
