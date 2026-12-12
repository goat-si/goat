# GOAT 2 iOS TestFlight Builds

GOAT 2's iOS app is archived and uploaded from a Mac with Xcode, signed by the GOAT Apple Developer
team (`U9ATA49N28`). [`scripts/mobile-testflight.ts`](../../scripts/mobile-testflight.ts) automates
prebuild, archiving, archive identity verification, TestFlight upload, and external TestFlight
distribution via the App Store Connect REST API v1
([`scripts/lib/asc-testflight.ts`](../../scripts/lib/asc-testflight.ts)). Bundle identifiers, app
names, and Xcode scheme names come from
[`packages/v1/shared/src/mobileAppIdentity.ts`](../../packages/v1/shared/src/mobileAppIdentity.ts).

## App identity

| Variant       | App name         | URL scheme      | iOS bundle ID                   | Xcode name     | Extensions                  | App group                               |
| ------------- | ---------------- | --------------- | ------------------------------- | -------------- | --------------------------- | --------------------------------------- |
| `production`  | `GOAT 2`         | `goat2`         | `si.goat.goat2.mobile`          | `GOAT2`        | `.widgets`, `.sharing`      | `group.si.goat.goat2.mobile`            |
| `preview`     | `GOAT 2 Preview` | `goat2-preview` | `si.goat.goat2.mobile.preview`  | `GOAT2Preview` | `.widgets`, `.sharing`      | `group.si.goat.goat2.mobile.preview`    |
| `development` | `GOAT 2 Dev`     | `goat2-dev`     | `si.goat.goat2.mobile.dev`      | `GOAT2Dev`     | `.widgets`, `.sharing`      | `group.si.goat.goat2.mobile.dev`        |

- **Zero collision with GOAT 1**: GOAT 2 uses the `si.goat.goat2.mobile*` bundle identifier and app
  group namespace, so it installs side-by-side with GOAT 1 (`si.goat.mobile*`) on the same device
  and has a separate App Store Connect record.
- **URL schemes**: GOAT 2 uses `goat2`, `goat2-preview`, and `goat2-dev` (zero collision with GOAT 1
  `goat*` schemes).
- **iOS app icon**: Uses the opaque RGB 1024×1024 icon at
  [`assets/goat2/goat2-ios-1024.png`](../../assets/goat2/goat2-ios-1024.png) (no alpha channel, as
  required by App Store Connect).

## Once per Mac and per app

1. **Signing credentials for team `U9ATA49N28`** (overridable via `GOAT_IOS_TEAM_ID`):
   - Sign in to Xcode with an Apple account in the team (**Xcode > Settings > Accounts > + > Apple
     Account**). The script verifies that the team appears in Xcode's provisioning accounts.
     `xcodebuild archive` and `-exportArchive` always sign with this account by default.
   - Supply an App Store Connect API key (App Manager or Admin role) via `ASC_KEY_PATH` (path to
     the `.p8` file; supports `~/` expansion), `ASC_KEY_ID`, and `ASC_ISSUER_ID` for automatic
     external TestFlight distribution through the App Store Connect REST API. Credentials are
     discovered in precedence order: `process.env` > repository `.env.local` > repository `.env` >
     user-level env file (`ASC_ENV_FILE` if set, otherwise `~/.appstoreconnect/goat2.env`). Keep the
     `.p8` file and env file outside the repository with `chmod 600`.

     ```bash
     mkdir -p ~/.appstoreconnect
     chmod 700 ~/.appstoreconnect
     cat > ~/.appstoreconnect/goat2.env <<'EOF'
     ASC_KEY_PATH=~/.appstoreconnect/AuthKey_XXXXXXXXXX.p8
     ASC_KEY_ID=XXXXXXXXXX
     ASC_ISSUER_ID=00000000-0000-0000-0000-000000000000
     # Optional override for production external TestFlight group (default: "GOAT 2 Beta")
     # ASC_EXTERNAL_GROUP=GOAT 2 Beta
     # Headless Mac without an Xcode account only: sign archive/export with this key
     # GOAT2_XCODEBUILD_USE_ASC_API_KEY=1
     EOF
     chmod 600 ~/.appstoreconnect/goat2.env ~/.appstoreconnect/AuthKey_XXXXXXXXXX.p8
     ```

     The key is not passed to `xcodebuild` unless you opt in with `--xcodebuild-api-key` or
     `GOAT2_XCODEBUILD_USE_ASC_API_KEY=1`. Passing `-authenticationKey*` overrides the signed-in
     Xcode account, and an App Manager key fails `-exportArchive` with `Cloud signing permission
     error`. Opt in only on a headless Mac with no Xcode account, using a key whose role can cloud
     sign (Admin). Opting in without a complete key fails fast.
2. **CocoaPods**: Install CocoaPods (`brew install cocoapods`).
3. **Registered device**: Automatic signing archives with a development profile before export
   re-signs for App Store Connect, and Apple generates a development profile only when the team has
   at least one registered iOS device. Connect an unlocked iPhone by cable and trust it; the script
   passes `-allowProvisioningDeviceRegistration` so the first archive registers the device.
4. **App Store Connect app record**: Create the app record in
   [App Store Connect](https://appstoreconnect.apple.com/apps) (**Apps > + > New App**, platform
   iOS, name **GOAT 2**, bundle ID `si.goat.goat2.mobile`, any SKU). The bundle ID appears after the
   first archive registers it through automatic signing, or can be registered manually under
   **Certificates, Identifiers & Profiles > Identifiers**. Uploading to a bundle ID without an app
   record fails.
5. **Rust iOS targets (owner, once per Mac)**: the app links goat-pen-rs (the Rust client core and
   the conversation cache, [`apps/mobile/modules/goat-pen-rs`](../../apps/mobile/modules/goat-pen-rs/README.md))
   only when this Mac can build it: `rustup target add --toolchain 1.95 aarch64-apple-ios aarch64-apple-ios-sim`,
   with no build running. Without them a build leaves goat-pen-rs out and says so (below).

Automatic signing provisions the Apple Distribution certificate and App Store profiles for the app,
widget extension (`.widgets`), share extension (`.sharing`), and their shared app group on the first
archive.

### goat-pen-rs in release builds

Before prebuild, the script decides whether this build links goat-pen-rs, and prints the decision
(also with `--dry-run`):

- Its artifacts (`ios/Vendor/GoatClientCoreFFI.xcframework` and the generated bindings) match the
  current Rust sources: linked.
- They are missing or stale and this Mac has Xcode and the Rust iOS targets: the script runs
  `apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh ios` first. A build that fails fails the
  release.
- They are missing or stale and this Mac cannot build them: the build leaves goat-pen-rs out with a
  warning. The app then runs as it did before goat-pen-rs was linked (no conversation cache switch in
  Settings > Storage). `GOAT_MOBILE_REQUIRE_PEN_RS=1` makes this a failure instead;
  `GOAT_MOBILE_LINK_PEN_RS=0` always leaves it out.

Android Beta builds (`scripts/android-build.sh` on the Linux build box) follow the same rules with
`build-goat-pen-rs.sh android` (owner, once: `rustup target add --toolchain 1.95 aarch64-linux-android
armv7-linux-androideabi i686-linux-android x86_64-linux-android`), and check every native library in the
APKs for Google Play's 16 KB page alignment.

## Local commands

From the repository root:

```bash
node scripts/mobile-testflight.ts                                         # production: archive, verify, upload, and distribute to "GOAT 2 Beta"
node scripts/mobile-testflight.ts --variant preview                       # preview: archive, verify, upload (external distribution off by default)
node scripts/mobile-testflight.ts --no-external                           # upload only; skip external TestFlight distribution
node scripts/mobile-testflight.ts --external-group "GOAT 2 Beta"          # target a specific external group by name or ID
node scripts/mobile-testflight.ts --what-to-test "Pairing & voice fixes"  # set en-US "What to Test" release notes
node scripts/mobile-testflight.ts --distribute-only --build-number 42 --short-version 1.0.0  # distribute an already-uploaded build without rebuilding
node scripts/mobile-testflight.ts --simulator                             # ad hoc signed arm64 simulator Release build
node scripts/mobile-testflight.ts --export-only                           # signed IPA in apps/mobile/.testflight, no upload
node scripts/mobile-testflight.ts --dry-run                               # print prebuild, xcodebuild, and distribution plan (no network calls)
node scripts/mobile-testflight.ts --build-number 42                       # override the default build number
node scripts/mobile-testflight.ts --xcodebuild-api-key                    # headless Mac: sign archive/export with the ASC API key instead of the Xcode account
```

Or via pnpm workspace scripts:

```bash
pnpm --filter @goat/mobile run ios:testflight
pnpm --filter @goat/mobile run ios:simulator-release
```

## Simulator boot gate before every upload (mandatory)

Build 29945313 reached TestFlight with a Hermes crash on the splash screen (#4433, an
`Intl.PluralRules` call in `apps/mobile/src/i18n/safeGT.ts`). Debug builds and Metro did not show
it, because only the Release Hermes bundle ran that code path. Before every TestFlight upload, build the
same head as an ad hoc signed Release simulator app, boot it, and confirm it gets past the splash screen
into the live UI with 0 JS errors. If the gate fails, do not upload.

```bash
(
set -euo pipefail                           # any failed step fails the gate
VARIANT=${VARIANT:-production}              # or VARIANT=preview
case "$VARIANT" in
  production) BUNDLE_ID=si.goat.goat2.mobile ;;
  preview) BUNDLE_ID=si.goat.goat2.mobile.preview ;;
  *) echo "unknown variant: $VARIANT" >&2; exit 1 ;;
esac
BUILD=${BUILD:-$(( $(date +%s) / 60 ))}     # pinned so the output path is known
SIM="GOAT Dev iPhone"                       # or "iPhone 17e"; never create a per-task simulator
OUT="$HOME/.cache/goat2/scratch/${LANE:-release}/sim-gate"   # this lane's own scratch folder
rm -rf "$OUT"; mkdir -p "$OUT"
LOG_PID=""
trap '[ -z "$LOG_PID" ] || kill "$LOG_PID" 2>/dev/null || true; xcrun simctl shutdown "$SIM" 2>/dev/null || true' EXIT
node scripts/mobile-testflight.ts --simulator --variant "$VARIANT" --build-number "$BUILD"
APP=$(find "apps/mobile/.testflight/$VARIANT-$BUILD/DerivedData/Build/Products/Release-iphonesimulator" \
  -maxdepth 1 -name '*.app' -print -quit)
test -n "$APP"                              # this build produced an app
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Info.plist")" = "$BUNDLE_ID"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$APP/Info.plist")" = "$BUILD"
xcrun simctl bootstatus "$SIM" -b           # boots if needed and waits until boot finishes
xcrun simctl uninstall "$SIM" "$BUNDLE_ID" || true   # never launch an older install
xcrun simctl install "$SIM" "$APP"
xcrun simctl spawn "$SIM" log stream --style ndjson \
  --predicate 'subsystem == "com.facebook.react.log" AND (messageType == error OR messageType == fault)' \
  > "$OUT/js-errors.ndjson" &
LOG_PID=$!
sleep 3; kill -0 "$LOG_PID"                 # the error stream is running
xcrun simctl launch "$SIM" "$BUNDLE_ID"
sleep 20                                    # cold Hermes start, then the first screen
xcrun simctl spawn "$SIM" launchctl list > "$OUT/launchctl.txt"
grep -q "UIKitApplication:$BUNDLE_ID" "$OUT/launchctl.txt"   # still running: no crash
xcrun simctl io "$SIM" screenshot "$OUT/release.png"
kill -0 "$LOG_PID"                          # the stream covered the whole run
if grep -q '"subsystem":"com.facebook.react.log"' "$OUT/js-errors.ndjson"; then
  echo "JS errors during boot: $OUT/js-errors.ndjson" >&2; exit 1
fi
echo "simulator gate passed: $OUT/release.png"
)
```

The simulator build is signed ad hoc by Xcode (`CODE_SIGN_IDENTITY=-`, no team or profile), so the app's
entitlements are linked into its executable's simulated entitlements section and Keychain flows (pairing,
paired machines, Pen keys) work in the gate. The script stops the build unless `codesign --verify --deep --strict`
accepts the app, it is signed ad hoc (not only linker-signed), and that section holds a `keychain-access-groups`
entry for the variant's bundle id (#4772). Do not re-sign the app with `codesign --entitlements` afterwards: the
simulator refuses to launch an app whose signature carries `keychain-access-groups`.

The gate passes only when the block prints `simulator gate passed` and the screenshot shows the live
app UI with the splash screen gone. Any failed step (build, app identity, boot, install, launch, a
crash, a dead log stream or a JS error) stops the block with a non-zero exit. Attach the screenshot to
the release PR or the upload report with
`scripts/pr-evidence-upload.sh <pr-number> ~/.cache/goat2/scratch/<lane>/sim-gate/release.png`; never commit it.

The same rule applies to every mobile PR: the PR Evidence check
(`.github/workflows/pr-evidence.yml`) fails a PR that changes production code under `apps/mobile/`
until its description embeds an iOS Simulator screenshot of the current head, taken past the splash
screen and uploaded with `scripts/pr-evidence-upload.sh` from that head (for a fork without push
access, a maintainer boots the head and uploads). Evidence from an older head does not count.

### Build numbers and archive verification

- `CURRENT_PROJECT_VERSION` (`CFBundleVersion`) defaults to minutes since the Unix epoch. Two runs
  in the same minute receive the same number; pass a higher `--build-number <N>` when retrying an
  upload because App Store Connect rejects duplicate build numbers.
- Before exporting or uploading, the script inspects the `.xcarchive` and refuses to proceed if the
  app bundle ID, extension bundle IDs (`.widgets`, `.sharing`), `CFBundleVersion`, or embedded
  `EXConstants.bundle/app.config` (`name`, `scheme`, `ios.bundleIdentifier`) do not match the target
  GOAT 2 variant and build number.
- `ExportOptions.plist` sets `manageAppVersionAndBuildNumber` to `false` (preserving the prebuilt
  build number across app and extensions) and `uploadSymbols` to `true`.

After upload, App Store Connect processes the build for a few minutes before it appears in
TestFlight (**TestFlight > Internal Testing** requires no Beta App Review).

### Automatic external TestFlight distribution

When `scripts/mobile-testflight.ts` runs in upload mode (or `--distribute-only`), it automates
external TestFlight distribution via App Store Connect REST API v1 using pure Node (`node:crypto`
ES256 JWT + `fetch`, zero extra dependencies):

- **Defaults by variant**:
  - `production`: distributes automatically to `ASC_EXTERNAL_GROUP` or `"GOAT 2 Beta"` unless
    `--no-external` is passed.
  - `preview`: external distribution is disabled by default unless `--external-group <name-or-id>`
    is passed explicitly.
- **Release notes**: `--what-to-test <text>` sets the `en-US` `betaBuildLocalizations` `whatsNew`
  text (defaults to `"GOAT 2 mobile beta (build <buildNumber>)."`).
- **What the API step does**:
  1. Resolves the App Store Connect app by bundle ID and polls the matching iOS build until
     `processingState === "VALID"` (minting a fresh <=15-minute ES256 JWT on each request).
  2. Upserts `en-US` `betaBuildLocalizations` (`whatsNew`).
  3. Enables `autoNotifyEnabled: true` on `buildBetaDetail` before attaching the build to the target
     external beta group (refusing internal groups).
  4. Re-reads `buildBetaDetail` and drives the external state transition: submits
     `betaAppReviewSubmissions` when review is needed, triggers `buildBetaNotifications` when
     `BETA_APPROVED` with `autoNotifyEnabled: false`, succeeds idempotently when already
     `IN_BETA_TESTING`, in review, or `BETA_APPROVED` with `autoNotifyEnabled: true` (for example an
     open Public Link group with zero individual testers), and fails with diagnostics on export
     compliance, rejection, or expiry errors.
- **No-key fallback**: If Xcode account signing is used without `ASC_KEY_PATH`, `ASC_KEY_ID`, and
  `ASC_ISSUER_ID`, upload still succeeds and exits `0` while printing an actionable notice showing
  how to configure `~/.appstoreconnect/goat2.env` or run `--distribute-only --build-number <N>`
  later. Partial API key configuration (setting only one or two of the three variables) fails fast.
- **`--distribute-only`**: Skips `expo prebuild`, `GoatPen.xcframework`, archive, export, and upload,
  and runs only the App Store Connect external distribution step. Requires an explicit
  `--build-number <N>`, explicit build identity (`--short-version <X.Y.Z>` or
  `--asc-build-id <id>`), and complete ASC API credentials.

## EAS `testflight` profile

Cloud builds and submissions are configured in [`apps/mobile/eas.json`](../../apps/mobile/eas.json)
and [`apps/mobile/app.config.ts`](../../apps/mobile/app.config.ts):

- The `testflight` build profile extends `production` and sets `GOAT_MOBILE_VERSION: "1.0.0"`.
- `GOAT_MOBILE_EAS_PROJECT_ID` is **environment-only** (not hardcoded in the repository). Without
  `GOAT_MOBILE_EAS_PROJECT_ID` (and `GOAT_MOBILE_EAS_OWNER` for EAS builds), OTA updates stay
  disabled. Set `GOAT_MOBILE_UPDATES_ENABLED=0` to explicitly disable updates even when a project ID
  is present.

See [`apps/mobile/README.md`](../../apps/mobile/README.md) for local development, Personal Team
builds, and additional EAS profiles.
