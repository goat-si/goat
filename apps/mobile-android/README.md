# GOAT 2 Native Android (`apps/mobile-android`)

Standalone pure Jetpack Compose + Material 3 Android client for GOAT 2 Native (M2-C scaffold), designed for side-by-side preview (`si.goat.goat2.native`) and zero-data-loss M5 cutover to `si.goat.goat2.mobile`.

## Build Flavors & Identities

| Flavor | `applicationId` | URL Scheme | `GOAT_PEN_CHANNEL` | Purpose |
|---|---|---|---|---|
| `preview` (default) | `si.goat.goat2.native` | `goat2-native` | `release` | Side-by-side internal beta preview |
| `dev` | `si.goat.goat2.native.dev` | `goat2-native-dev` | `dev` | Local development against dev relay |
| `devCutover` | `si.goat.goat2.mobile.dev` | `goat2-dev` | `dev` | In-place cutover over RN Dev (`si.goat.goat2.mobile.dev`; supply RN `debug.keystore` via `-PgoatAndroidDevCutoverKeystoreFile`) |
| `production` | `si.goat.goat2.mobile` | `goat2` | `release` | M5 cutover (Play App Signing continuity) |

## Commands

```bash
# Run unit and Robolectric tests (default preview flavor)
./gradlew :app:testPreviewDebugUnitTest

# Run unit tests across all debug flavors
./gradlew :app:testDebugUnitTest

# The rules of the Threads list are only in Rust. Without the library the commands above leave out the tests that make a list
# (rustListTestPatterns in app/build.gradle.kts). This builds the library for this machine and runs them:
../../native/goat-pen-rs/scripts/build-host-test-ffi.sh
(set -a; . ../../target/goat-pen-rs/host-jvm/gradle.env; set +a; ./gradlew :app:testPreviewDebugRustListUnitTest)

# Build debug APK (preview flavor)
./gradlew :app:assemblePreviewDebug

# Build release APK (supply Play App Signing / upload keystore and google-services.json via env or -P properties)
GOAT_ANDROID_GOOGLE_SERVICES_FILE=/path/to/google-services.json \
GOAT_ANDROID_KEYSTORE_FILE=... \
GOAT_ANDROID_KEYSTORE_PASSWORD=... \
GOAT_ANDROID_KEY_ALIAS=... \
GOAT_ANDROID_KEY_PASSWORD=... \
./gradlew :app:assemblePreviewRelease
```

## Push notifications

Push needs the `google-services.json` of the GOAT Firebase project. It is not in the repository, and Git ignores it here.
Set `GOAT_ANDROID_GOOGLE_SERVICES_FILE` (or `-PgoatAndroidGoogleServicesFile`) to its path. A relative path starts at
`apps/mobile-android`. The file must list the `applicationId` of the flavor you build, for example `si.goat.goat2.native` for
`preview`.

| Build | Without the file |
|---|---|
| Debug and tests | Builds without push. The manifest declares no messaging service. |
| Release | Stops before compiling and says what is missing. |
| Release with `-PgoatAllowReleaseWithoutPush=true` | Builds without push and prints a warning. |

The last row is for shipping a Beta before the file exists. Nobody who installs that build gets notifications through Firebase, so
say so in its release notes. `-PgoatEnableFirebaseMessaging=false` turns push off even when the file is there, and a release then
needs `goatAllowReleaseWithoutPush` as well.

```bash
# Show for each flavor whether this configuration can receive push
./gradlew -q :app:firebasePushReport
```

## Architecture & Cutover Contracts

- **Core FFI Seam (`si.goat.mobile.core`)**: `GoatCoreClient` isolates UI state holders from the Rust UniFFI runtime (`M1-INT`) and shared Expo-free Android libraries (`M2-A` under `native/android/libs/*`, opt-in via `-PgoatIncludeSharedNativeLibs=true`). Until linked, `UnboundGoatCoreClient` reports `CoreConnectionState.Unbound` honestly without fake data.
- **16 KB ELF + JNA/R8 Continuity**: Pins `net.java.dev.jna:jna:5.17.0@aar`, enables `packaging.jniLibs.useLegacyPackaging = false`, and preserves `GhosttyBridge`, `HighlightsNative`, `com.sun.jna.**`, and `expo.modules.goatpenrs.core.**` in `app/proguard-rules.pro`. All native C/Rust `.so` targets linked into this app must pass `-Wl,-z,max-page-size=16384`.
- **Zero-Data-Loss Cutover (`si.goat.mobile.cutover`)**: `LegacyExpoSecureStoreMigrator` decrypts `expo-secure-store` entries from `SharedPreferences("SecureStore")` across both suffixed (`AES/GCM/NoPadding:key_v1:keystoreUnauthenticated`) and legacy unsuffixed (`AES/GCM/NoPadding:key_v1`) AndroidKeyStore aliases plus RSA hybrid fallback, writing idempotently into `EncryptedSharedPreferences`.
- **Process Lifecycle & Memory (`si.goat.mobile.lifecycle`)**: `GoatAndroidLifecycleDriver` quiesces SQLite WAL handles strictly on `ProcessLifecycleOwner` `ON_STOP` (never `ON_PAUSE`, avoiding Split-Screen/DeX false quiescence), routes `TRIM_MEMORY_UI_HIDDEN` to WebView/UI cache eviction, and routes `TRIM_MEMORY_RUNNING_LOW`+ / `onLowMemory` to `ConversationCache.trimMemory()`.
