# GOAT 2 Mobile

> [!WARNING]
> GOAT 2 Mobile is in beta. For TestFlight archiving and upload instructions, see
> [GOAT 2 iOS TestFlight Builds](../../docs/operations/mobile-testflight-goat2.md).

## Quickstart

> [!NOTE]
> Uses native modules so using Expo Go is not supported. You need to use the Expo Dev Client.

This app has three GOAT 2 variants, isolated from GOAT 1 (`si.goat.mobile*`) so both apps can be
installed side-by-side:

| Variant       | App name         | URL scheme      | iOS bundle ID                  | Android package                | Xcode name     |
| ------------- | ---------------- | --------------- | ------------------------------ | ------------------------------ | -------------- |
| `development` | `GOAT 2 Dev`     | `goat2-dev`     | `si.goat.goat2.mobile.dev`     | `si.goat.goat2.mobile.dev`     | `GOAT2Dev`     |
| `preview`     | `GOAT 2 Preview` | `goat2-preview` | `si.goat.goat2.mobile.preview` | `si.goat.goat2.mobile.preview` | `GOAT2Preview` |
| `production`  | `GOAT 2`         | `goat2`         | `si.goat.goat2.mobile`         | `si.goat.goat2.mobile`         | `GOAT2`        |

Names, URL schemes (`goat2`, `goat2-preview`, `goat2-dev`, isolated from GOAT 1's `goat*` schemes),
and bundle identifiers live in
[`packages/v1/shared/src/mobileAppIdentity.ts`](../../packages/v1/shared/src/mobileAppIdentity.ts).

Run commands from `apps/mobile`.

GOAT Connect is disabled in every build while `GOAT_CONNECT_ENABLED=false` in
`@goat2/client/goat-connect`, even when public configuration is present. Use direct pairing or
Tailscale for remote access. Dormant Connect configuration belongs in the repository-root `.env` or
`.env.local`, not an `apps/mobile/.env` file.

## Development

Build and run the local iOS dev client:

```bash
vp run ios:dev
```

Build and run the local Android dev client:

```bash
vp run android:dev
```

Start Metro for an already installed dev client:

```bash
vp run dev:client
```

Metro keeps its transform cache between ordinary starts. If the cache itself is causing stale or
invalid output, clear it for one development-client start:

```bash
vp run dev:client:reset
```

Run that reset once after installing or changing the Uniwind dependency patch. Cached transforms
can otherwise reference its previous pnpm package path. Ordinary Metro starts still keep the cache.

After changing a native dependency patch, rerun CocoaPods before rebuilding an existing iOS
project. pnpm gives each patch hash a new package path; Pods can otherwise keep compiling the
previous directory.

If your Xcode account only has a Personal Team, use a bundle identifier you control and opt into the
reduced-capability local build. Personal Team builds omit the widget and share extensions, push
entitlement, and native Sign in with Apple entitlement; builds without this opt-in are unchanged.

```bash
GOAT_IOS_PERSONAL_TEAM=1 \
GOAT_IOS_PERSONAL_TEAM_BUNDLE_ID=com.example.goat2.dev \
vp run ios:dev
```

Build and install a self-contained Release app that does not need Metro:

```bash
vp run ios:release
```

The Personal Team equivalent also needs a unique bundle identifier:

```bash
GOAT_IOS_PERSONAL_TEAM=1 \
GOAT_IOS_PERSONAL_TEAM_BUNDLE_ID=com.example.goat2 \
vp run ios:release
```

Build and run the local iOS preview app:

```bash
vp run ios:preview
```

Inspect the resolved Expo config for a variant:

```bash
vp run config:dev
vp run config:preview
vp run config:prod
```

## TestFlight and Simulator Release Builds

Archive, verify, and upload GOAT 2 to TestFlight (or run an unsigned arm64 simulator Release build)
via [`scripts/mobile-testflight.ts`](../../scripts/mobile-testflight.ts):

```bash
vp run ios:testflight          # node ../../scripts/mobile-testflight.ts
vp run ios:simulator-release   # node ../../scripts/mobile-testflight.ts --simulator
```

You can also invoke the script directly with flags such as `--variant preview`, `--export-only`,
`--dry-run`, or `--build-number <N>`:

```bash
node ../../scripts/mobile-testflight.ts --dry-run
node ../../scripts/mobile-testflight.ts --variant preview --export-only
```

See [GOAT 2 iOS TestFlight Builds](../../docs/operations/mobile-testflight-goat2.md) for signing
setup, App Store Connect prerequisites, and archive verification details.

## EAS Builds

Preview and production variants use Expo fingerprinting so OTA updates only reach binaries with
matching native dependencies, config plugins, and patches. CI uses the `preview:dev` profile to
reuse a compatible native build when possible.

The development variant uses `appVersion` to avoid recalculating the native fingerprint for each
Metro launch manifest. `MOBILE_VERSION_POLICY` can override either default. If you distribute a
custom Release build with the development identity and publish OTA updates to it, set
`MOBILE_VERSION_POLICY=fingerprint` for both its build and updates. Changing the runtime policy
requires a native rebuild for OTA matching; an existing dev client can still load local Metro
bundles.

Clerk and relay EAS variables do not enable Connect while the shared gate is off. EAS builds and
OTA updates require an environment-provided `GOAT_MOBILE_EAS_PROJECT_ID` (and
`GOAT_MOBILE_EAS_OWNER` for EAS builds). Without them the binary ships with updates off.

Create a PR preview dev-client build manually:

```bash
vp run eas:ios:preview:dev
```

Create a cloud dev-client build:

```bash
vp run eas:ios:dev
```

Create a persistent preview build:

```bash
vp run eas:ios:preview
```

Android equivalents:

```bash
vp run eas:android:dev
vp run eas:android:preview:dev
vp run eas:android:preview
```
