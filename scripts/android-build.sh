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
( cd apps/mobile && CI=1 EXPO_NO_GIT_STATUS=1 APP_VARIANT="${APP_VARIANT-development}" npx expo prebuild --clean --platform android --no-install )
# AGP's SDK download switch also installs NDK/CMake; the owner provisions missing components.
( cd apps/mobile/android && nice -n 10 ./gradlew --no-daemon -Pandroid.builder.sdkDownload=false "$task" )
mkdir -p "$out"
find apps/mobile/android/app/build/outputs -type f \( -name '*.apk' -o -name '*.aab' \) -exec cp {} "$out"/ \;
touch "$out" # a rebuild of an existing commit counts as the newest output
echo "android-build: outputs in $out"
