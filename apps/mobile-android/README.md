# GOAT 2 Native Android (`apps/mobile-android`)

The GOAT 2 Android app: Jetpack Compose and Material 3 on top of the shared Rust client core. It needs Android 7 (API 24). The Rust core
holds the Pen 2 transport, the wire protocol and the conversation cache, and the app reaches it through UniFFI
([`goat2-client-ffi`](../../crates/goat2-client-ffi), built by [`native/goat-pen-rs`](../../native/goat-pen-rs)).

## Build Flavors & Identities

| Flavor | `applicationId` | URL Scheme | `GOAT_PEN_CHANNEL` | Purpose |
|---|---|---|---|---|
| `preview` (default) | `si.goat.goat2.native` | `goat2-native`, `goat2-preview` | `release` | Nightly, installs beside Stable |
| `dev` | `si.goat.goat2.native.dev` | `goat2-native-dev`, `goat2-dev` | `dev` | Local development against dev relay |
| `devCutover` | `si.goat.goat2.mobile.dev` | `goat2-dev` | `dev` | Installs over the retired React Native dev app (give its `debug.keystore` with `-PgoatAndroidDevCutoverKeystoreFile`) |
| `production` | `si.goat.goat2.mobile` | `goat2` | `release` | Stable. Same ID and Play App Signing as the retired React Native app |

Releases go through the [mobile release pipeline](../../docs/operations/mobile-release-pipeline.md).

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

# Build the Rust library and its bindings for the app. Without them the app compiles but cannot connect to a computer
../../native/goat-pen-rs/scripts/build-goat-pen-rs.sh android

# Build debug APK (preview flavor)
./gradlew :app:assemblePreviewDebug

# Build release APK (supply Play App Signing / upload keystore and google-services.json via env or -P properties).
# goatRequireNativeFfi stops a build that lacks the Rust library
GOAT_ANDROID_GOOGLE_SERVICES_FILE=/path/to/google-services.json \
GOAT_ANDROID_KEYSTORE_FILE=... \
GOAT_ANDROID_KEYSTORE_PASSWORD=... \
GOAT_ANDROID_KEY_ALIAS=... \
GOAT_ANDROID_KEY_PASSWORD=... \
./gradlew :app:assemblePreviewRelease -PgoatRequireNativeFfi=true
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

- **Rust core (`si.goat.mobile.core`)**: screens use `GoatCoreClient` (`core/models`). `LiveGoatCoreClient` (`core/rpc`) implements it over the UniFFI bindings in `core/ffi`. Gradle compiles `src/uniffiDirect` when the bindings exist and have every export the app needs, and `src/uniffiStub` with the stand-ins in `src/coreStandIn` otherwise. Such a build runs `UnboundGoatCoreClient`, which reports `CoreConnectionState.Unbound` and never shows fake data.
- **Shared Android libraries (`native/android/libs/*`)**: every build links `goat-terminal-core` (libghostty-vt). The others are opt-in with `-PgoatIncludeSharedNativeLibs=true`.
- **16 KB pages and R8**: `net.java.dev.jna:jna:5.17.0@aar` is pinned, `packaging.jniLibs.useLegacyPackaging` is `false`, and `app/proguard-rules.pro` keeps `GhosttyBridge`, `HighlightsNative`, `com.sun.jna.**` and `expo.modules.goatpenrs.core.**`, the package name the UniFFI bindings still have from the React Native app. All native C/Rust `.so` targets linked into this app must pass `-Wl,-z,max-page-size=16384`.
- **Data of the React Native app (`core/storage`)**: `LegacyExpoSecureStoreMigrator` decrypts `expo-secure-store` entries from `SharedPreferences("SecureStore")` (AES-GCM and the RSA hybrid format, current and legacy key aliases) and writes them idempotently into `EncryptedSharedPreferences`. The live client opens only after that.
- **Process lifecycle and memory (`app/GoatAndroidLifecycleDriver.kt`)**: closes the SQLite stores strictly on `ProcessLifecycleOwner` `ON_STOP`, never on `ON_PAUSE`, because Split-Screen and DeX pause an app that is still visible. `TRIM_MEMORY_UI_HIDDEN` empties WebView and UI caches. `TRIM_MEMORY_RUNNING_LOW` and above, and `onLowMemory`, trim the Rust caches.
