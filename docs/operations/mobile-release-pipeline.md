# GOAT 2 mobile release pipeline

This pipeline has two permanent native identities. Every run is a dry run unless you turn that off, and every publish step is behind a protected GitHub Environment. As of 2027-01-02 it has not published a release: the Android releases so far, `goat2-mobile-android-v*` and `goat2-native-android-v0.1.0-beta.*`, were not made by it. The Android and iOS workflows are started by hand and are separate from the desktop `goat2-release.yml`.

| Channel | iOS | Android | Distribution |
|---|---|---|---|
| `nightly` | `GOAT2Native`, `Preview.xcconfig`, `si.goat.goat2.native`, App Store Connect App ID `6849753575`, TestFlight group `GOAT 2 Native Beta` | `preview`, `si.goat.goat2.native`, signed split and universal APKs, tag `goat2-native-android-v<version>-nightly.<date>.<n>`, feed `feeds/android-nightly.json` | GitHub release in `goat-si/goat2-releases` and TestFlight beta |
| `stable` | `GOAT2ProductionCutover`, `ProductionCutover.xcconfig`, `si.goat.goat2.mobile`, App Store Connect App ID `6841968709`, TestFlight group `GOAT 2 Beta` | `production`, `si.goat.goat2.mobile`, signed AAB, tag `goat2-android-v<version>`, feed `feeds/android-latest.json` | TestFlight and the App Store review handoff, plus Google Play |

The bundle IDs, application IDs, schemes, flavors, App Store Connect IDs and default TestFlight groups are validated by `scripts/release/mobile-release-config.ts`. A cross-channel ID, malformed tag, non-lowercase 40-character source SHA, or version code at or below the RN floor is rejected.

## Before a release: the checks on the exact commit

Both workflows and both channels start with `resolve_source` on a GitHub-hosted runner. It has no secrets. It runs `scripts/release/mobile-release-gate.ts` and reports every problem at once. No self-hosted runner gets a job until all of this holds for the exact commit.

- The commit is on `goat2`.
- A dispatched `ci.yml` run with `lane=full` passed on it, with every job a desktop release requires.
- A dispatched `native-android.yml` (Android) or `native-ios.yml` (iOS) run passed its full job on it.
- The GitHub Environments of the workflow exist, admit only the branch `goat2` and need the approval of someone other than whoever started the run.
- For a real Stable publish, no Stable hold is active and no `release-blocker` issue is open. A real Android publish also needs the repository variable `GOAT2_RELEASES_PUBLISH` set to `true`.

The publish jobs run the same checks again and read the Stable hold live, because hours can pass before an approval.

```bash
sha=<full 40-character commit on goat2>
scripts/ci-full.sh "$sha"
gh workflow run native-android.yml -R goat-si/goat --ref "ci/full-${sha:0:12}"
gh workflow run native-ios.yml -R goat-si/goat --ref "ci/full-${sha:0:12}"
```

Delete the `ci/full-` branch when the three runs have finished. Then dispatch the release from `goat2` with `-f sha="$sha"`. Without `sha` a run takes the tip of `goat2` at that moment.

## Where the jobs run

| Job | Runner | Secrets |
|---|---|---|
| `resolve_source` | `ubuntu-24.04` | none |
| `build_android` | lidge while `LIDGE_RUNNERS` is `on`, otherwise `ubuntu-24.04` | Android signing key, Firebase file |
| `publish_android`, `promote_play_track` | `ubuntu-24.04` | `goat2-releases` token, Google Play token |
| `build_ios` | mac-studio | Apple signing material, App Store Connect key for the upload |
| `testflight_ios` | `ubuntu-24.04` | App Store Connect key |

On lidge the SDK and the Gradle home come from the slot's own disk (`scripts/ci-lidge-android.sh`), never from GitHub's Actions cache. Gradle gets 4 GB, the Kotlin daemon 6 GB, and the worker count is the slot's share. The release build does not read or write the shared Gradle build cache. Both self-hosted jobs start from an empty workspace and remove their keys and build output at the end. On mac-studio `scripts/release/ios-release-signing.sh` uses a keychain of its own and puts the user's keychain search list back. After a crash, the next iOS release run removes what was left.

Every job takes the release scripts from the commit of the workflow and the app from `sha`, so an older commit is never published with older release rules.

## Nightly to Stable efficiency

There are two independent efficiency levels.

1. A Stable run can set `source_nightly_tag`. The source job verifies that the Nightly tag exists in `goat-si/goat2-releases`, resolves the tag to one immutable commit SHA, and checks the release notes for that SHA. Build jobs check out that SHA. The Apple and Google shells are re-signed for `si.goat.goat2.mobile`, while the Rust FFI bytes stay bound to the source SHA.
2. A Stable run can set `ffi_run_id` to a successful Nightly mobile workflow run. The workflow checks that the run succeeded, was dispatched on `goat2` and holds an artifact for the exact source SHA, downloads the platform FFI artifact, verifies `ffi-manifest.json` and `SHA256SUMS`, and skips `build-goat-pen-rs.sh`. Stable never accepts an artifact whose manifest SHA differs from the resolved source SHA.

If neither optional input is set, the run is an explicitly direct Stable build. It builds the commit named by `sha`, with its own FFI. When `source_nightly_tag` and `sha` are both set, both must name the same commit. The Android Nightly release is the source record for both platforms, so an iOS Stable run takes the same `goat2-native-android-v…` tag.

## iOS operator commands

Dry-run Nightly validation and archive planning

```bash
gh workflow run mobile-ios-release.yml -R goat-si/goat --ref goat2 \
  -f sha="$sha" -f channel=nightly -f build_number=32 -f beta_group='GOAT 2 Native Beta' \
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
  -f sha="$sha" -f channel=nightly -f version_code=102 -f version_name=1.2.3 \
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

With `dry_run=true` it prints the plan and changes nothing. Both track inputs are needed. Track promotion is limited to `internal -> alpha -> production`. The helper verifies that the version code exists on the source track and reads it back after the target track update.

People who sign up at https://trygoat.ai/android/ are on a closed track of their own, `web-signup`. The workflow does not update it. After every Alpha update, put the same version code on it with the Play Developer API or in Play Console. Otherwise these testers stay on the old version.

## Required GitHub Environments and secrets

An owner creates these environments. Until they exist with these rules every run, dry runs included, stops in `resolve_source`. Each one needs required reviewers, self-review prevention and a deployment rule for the branch `goat2` and no other rule. The gate checks all three. The reviewer is what protects the secrets: `goat2` has no branch protection, so everyone who can push to this repository could change these workflows. Look at the workflow files of the commit before approving.

### `goat2-ios-release`

- `ASC_KEY_ID`
- `ASC_ISSUER_ID`
- `ASC_PRIVATE_KEY`
- `ASC_EXPORT_OPTIONS_PLIST`
- `IOS_SIGNING_CERTIFICATE_P12_B64`
- `IOS_SIGNING_CERTIFICATE_PASSWORD`
- `IOS_SIGNING_KEYCHAIN_PASSWORD`
- `IOS_PROVISIONING_PROFILE_B64`
- `GOAT2_STABLE_HOLD_READ_TOKEN` (Stable only, the token the desktop pipeline uses)

### `goat2-android-release`

- `GOAT_ANDROID_KEYSTORE_B64`
- `GOAT_ANDROID_KEYSTORE_PASSWORD`
- `GOAT_ANDROID_KEY_ALIAS`
- `GOAT_ANDROID_KEY_PASSWORD`
- `GOAT_ANDROID_GOOGLE_SERVICES_JSON`
- `GOAT_ANDROID_NIGHTLY_CERT_SHA256`
- `GOAT_ANDROID_STABLE_CERT_SHA256`

### `goat2-android-publish`

The build job never names this environment, so GitHub does not give these to lidge.

- `GOOGLE_PLAY_ACCESS_TOKEN`
- `GOAT2_RELEASES_TOKEN`
- `GOAT2_STABLE_HOLD_READ_TOKEN` (Stable only)

The certificate values are the SHA-256 fingerprints of the configured upload certificates. The workflow reads them from the protected environment and never embeds them in source. The Google Play access token must be scoped to the Android Publisher API for `si.goat.goat2.mobile`.
The Apple certificate and provisioning profile must be valid for the selected App Store Connect identity. The protected export-options plist supplies the matching distribution method and profile names.

Source verification has only read permissions. Signing and publish credentials are absent from source-resolution jobs. `publish=false` or `dry_run=true` performs no App Store Connect, Google Play, GitHub release or feed mutation.

## Verification and failure handling

mac-studio needs `xcodegen` and the Rust targets `aarch64-apple-ios` and `aarch64-apple-ios-sim`. An owner installs them. The job names what is missing before it builds.

GitHub keeps one waiting run per platform and channel. A newer dispatch replaces the waiting one and never stops a running one. An older Android run that is started again refuses to replace a newer feed. App Store Connect refuses a build number it already has.

Run the focused checks from the repository root.

```bash
node --test scripts/release/mobile-*.test.ts scripts/release/native-ios-promote.test.ts
python3 scripts/check-workflow-pins.py
node scripts/check-discipline.ts origin/goat2 HEAD
pnpm check:ratchets
```

The Android helper verifies signed artifact type, package identity, version code, certificate fingerprint, exact FFI manifest and SHA-256 checksums before upload. The iOS workflow asserts the selected bundle ID and runs `check-archive-symbols.sh` against the archive before any App Store Connect handoff.
