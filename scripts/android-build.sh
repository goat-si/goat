#!/usr/bin/env bash
# GOAT 2 mobile Android build (owner rule 2026-11-30): runs on lidge only, then removes its leftovers.
# Usage (on lidge, from a goat2 worktree root): scripts/android-build.sh [gradle task, default assembleDebug]
# Keeps: the APK/AAB it produced (copied to ~/.cache/goat2/android-out/<sha>/), the Android SDK, the Gradle
# wrapper distribution. Removes after every run (pass or fail): android/build, app/build, .gradle, .cxx in
# apps/mobile and in node_modules native modules, Gradle daemons, Gradle build caches older than 3 days.
set -euo pipefail
host=$(hostname -s)
case "$host" in lidge|lidgeai*) ;; *) echo "android-build: run on lidge only (this is $host)"; exit 2;; esac
task=${1:-assembleDebug}
root=$(git rev-parse --show-toplevel)
sha=$(git rev-parse --short=11 HEAD)
export JAVA_HOME=${JAVA_HOME:-$HOME/opt/jdk-17}
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
export GRADLE_USER_HOME=${GRADLE_USER_HOME:-$HOME/.gradle}
out=$HOME/.cache/goat2/android-out/$sha
cleanup() {
  status=$?
  ( cd "$root/apps/mobile/android" 2>/dev/null && ./gradlew --stop >/dev/null 2>&1 ) || true
  rm -rf "$root/apps/mobile/android/build" "$root/apps/mobile/android/app/build" \
         "$root/apps/mobile/android/.gradle" "$root/apps/mobile/android/.cxx" "$root/apps/mobile/android/app/.cxx"
  find "$root/node_modules" "$root/apps/mobile/node_modules" -type d \( -path '*/android/build' -o -path '*/android/.cxx' -o -path '*/android/.gradle' \) -prune -exec rm -rf {} + 2>/dev/null || true
  find "$GRADLE_USER_HOME/caches" -maxdepth 2 -type d -name 'build-cache-*' -mtime +3 -exec rm -rf {} + 2>/dev/null || true
  rm -rf "$GRADLE_USER_HOME/daemon" 2>/dev/null || true
  ls -d "$HOME"/.cache/goat2/android-out/* 2>/dev/null | head -n -5 | xargs -r rm -rf   # keep the last 5 outputs
  echo "android-build: cleaned leftovers (exit $status); free: $(df -h ~ | awk 'END{print $4}')"
  exit $status
}
trap cleanup EXIT
cd "$root"
pnpm install --frozen-lockfile >/dev/null
( cd apps/mobile && npx expo prebuild --platform android --no-install >/dev/null )
( cd apps/mobile/android && nice -n 10 ./gradlew --no-daemon "$task" )
mkdir -p "$out"
find apps/mobile/android/app/build/outputs -type f \( -name '*.apk' -o -name '*.aab' \) -exec cp {} "$out"/ \;
echo "android-build: outputs in $out"
