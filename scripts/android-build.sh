#!/usr/bin/env bash
# GOAT 2 mobile Android build (owner rule 2026-11-30): runs on lidge only, then removes its leftovers.
# Usage (on lidge, from a goat2 worktree root): scripts/android-build.sh [gradle task, default assembleDebug]
# Keeps: the APK/AAB it produced (copied to ~/.cache/goat2/android-out/<sha>/), the Android SDK, the Gradle
# wrapper distribution. Removes after every run (pass or fail): android/build, app/build, .gradle, .cxx in
# apps/mobile and in node_modules native modules, Gradle daemons, Gradle build caches older than 3 days.
set -euo pipefail
host=$(hostname -s)
case "$host" in lidge|lidgeai*|lidge-*) ;; *) echo "android-build: run on lidge only (this is $host)"; exit 2;; esac
task=${1:-assembleDebug}
case "$task/${APP_VARIANT:-development}" in
  *[Rr]elease*|*[Bb]eta*|*/production|*/preview)
    export GOAT_MOBILE_REQUIRE_CLIENT_CORE=1
    ;;
esac
root=$(git rev-parse --show-toplevel)
sha=$(git rev-parse --short=11 HEAD)
export JAVA_HOME=${JAVA_HOME:-$HOME/opt/jdk-17}
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.1.12297006}
export PATH="$HOME/go/bin:$PATH"
export GRADLE_USER_HOME=${GRADLE_USER_HOME:-$HOME/.gradle}
out=$HOME/.cache/goat2/android-out/$sha
# shellcheck source-path=SCRIPTDIR source=lib/android-outputs.sh
. "$root/scripts/lib/android-outputs.sh"
cleanup() {
  status=$?
  ( cd "$root/apps/mobile/android" 2>/dev/null && ./gradlew --stop >/dev/null 2>&1 ) || true
  rm -rf "$root/apps/mobile/android/build" "$root/apps/mobile/android/app/build" \
         "$root/apps/mobile/android/.gradle" "$root/apps/mobile/android/.cxx" "$root/apps/mobile/android/app/.cxx"
  rm -f "$root/apps/mobile/modules/goat-pen/android/libs/goatpen.aar" "$root/apps/mobile/modules/goat-pen/android/libs/goatpen-sources.jar"
  rm -rf "$root/apps/mobile/modules/goat-pen-rs/android/src/main/jniLibs" "$root/apps/mobile/modules/goat-pen-rs/android/goat2_client_ffi.stamp.json"
  rm -rf "$root/apps/mobile/modules/goat-pen-rs/android/bindings" "$root/target/goat-pen-rs/apk-check"
  find "$root/node_modules" "$root/apps/mobile/node_modules" -type d \( -path '*/android/build' -o -path '*/android/.cxx' -o -path '*/android/.gradle' \) -prune -exec rm -rf {} + 2>/dev/null || true
  find "$root/apps/mobile/modules" -type d \( -path '*/android/build' -o -path '*/android/.cxx' -o -path '*/android/.gradle' \) -prune -exec rm -rf {} + 2>/dev/null || true
  find "$root/node_modules" -type d \( -path '*/expo-gradle-plugin/*/build' -o -path '*/expo-gradle-plugin/.gradle' -o -path '*/@react-native/gradle-plugin/*/build' -o -path '*/@react-native/gradle-plugin/.gradle' \) -prune -exec rm -rf {} + 2>/dev/null || true
  rm -f "$root/apps/mobile/node_modules/expo-widgets/bundle/build/ExpoWidgetsLayoutRegistry.bundle"
  find "$GRADLE_USER_HOME/caches" -maxdepth 2 -type d -name 'build-cache-*' -mtime +3 -exec rm -rf {} + 2>/dev/null || true
  rm -rf "$GRADLE_USER_HOME/daemon" 2>/dev/null || true
  prune_android_outputs "$HOME/.cache/goat2/android-out" 5 "$out" || true # keep the newest 5 outputs (by mtime)
  echo "android-build: cleaned leftovers (exit $status); free: $(df -h ~ | awk 'END{print $4}')"
  exit $status
}
trap cleanup EXIT
cd "$root"
pnpm install --frozen-lockfile >/dev/null
apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh android
# Debug can omit the library. Distribution builds require every packaged ABI.
pen_rs=apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh
pen_rs_mode=$(node apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs mode)
pen_rs_linked=0
if [ "$pen_rs_mode" = off ]; then
  echo "android-build: goat-pen-rs left out (GOAT_MOBILE_LINK_PEN_RS=0)"
else
  pen_rs_preflight=0
  "$pen_rs" preflight android || pen_rs_preflight=$?
  if [ "$pen_rs_preflight" -eq 0 ]; then
    "$pen_rs" android
    pen_rs_linked=1
    export GOAT_MOBILE_REQUIRE_PEN_RS=1
    unset GOAT_MOBILE_LINK_PEN_RS
  elif [ "$pen_rs_preflight" -eq 3 ] && [ "$pen_rs_mode" = auto ]; then
    echo "android-build: goat-pen-rs left out of this build (see the reason above); set GOAT_MOBILE_REQUIRE_PEN_RS=1 to fail instead"
    export GOAT_MOBILE_LINK_PEN_RS=0
    unset GOAT_MOBILE_REQUIRE_PEN_RS
  else
    echo "android-build: goat-pen-rs jniLibs and fingerprint are required but cannot be built here (preflight exit $pen_rs_preflight)" >&2
    exit 1
  fi
fi
if [ "${GOAT_MOBILE_REQUIRE_CLIENT_CORE:-}" = 1 ]; then
  node apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs release android
fi
( cd apps/mobile && CI=1 EXPO_NO_GIT_STATUS=1 APP_VARIANT="${APP_VARIANT-development}" npx expo prebuild --clean --platform android --no-install )
# AGP's SDK download switch also installs NDK/CMake; the owner provisions missing components.
( cd apps/mobile/android && nice -n 10 ./gradlew --no-daemon -Pandroid.builder.sdkDownload=false "$task" )
mkdir -p "$out"
find apps/mobile/android/app/build/outputs -type f \( -name '*.apk' -o -name '*.aab' \) -exec cp {} "$out"/ \;
# Play's 16 KB page rule (Android 15+) for every native library in the APKs and AABs: libgoat2_client_ffi.so must pass
# (and, when goat-pen-rs is linked, be packaged for every ABI the output carries); the others are reported (#5590 tracks
# libgojni.so).
so_check="$root/target/goat-pen-rs/apk-check"
for apk in "$out"/*.apk "$out"/*.aab; do
  [ -f "$apk" ] || continue
  rm -rf "$so_check"
  mkdir -p "$so_check"
  # An APK keeps its libraries in lib/<abi>/, an AAB in base/lib/<abi>/.
  unzip -q -o "$apk" 'lib/*' 'base/lib/*' -d "$so_check" 2>/dev/null || true
  [ -d "$so_check/base/lib" ] && mv "$so_check/base/lib" "$so_check/lib"
  [ -d "$so_check/lib" ] || continue
  echo "android-build: 16 KB check of $(basename "$apk")"
  find "$so_check/lib" -name '*.so' -print0 | xargs -0 node apps/mobile/modules/goat-pen-rs/scripts/elf-page-align.cjs || true
  while IFS= read -r -d '' rust_so; do
    node apps/mobile/modules/goat-pen-rs/scripts/elf-page-align.cjs "$rust_so" >/dev/null ||
      { echo "android-build: $(basename "$apk"): libgoat2_client_ffi.so is not 16 KB aligned" >&2; exit 1; }
  done < <(find "$so_check/lib" -name 'libgoat2_client_ffi.so' -print0)
  if [ "$pen_rs_linked" -eq 1 ]; then
    for abi_dir in "$so_check"/lib/*/; do
      [ -f "$abi_dir/libgoat2_client_ffi.so" ] ||
        { echo "android-build: $(basename "$apk") has no libgoat2_client_ffi.so for $(basename "$abi_dir")" >&2; exit 1; }
    done
  fi
done
rm -rf "$so_check"
touch "$out" # a rebuild of an existing commit counts as the newest output
echo "android-build: outputs in $out"
