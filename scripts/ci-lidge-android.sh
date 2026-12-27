#!/usr/bin/env bash
# Prepares Android builds on a self-hosted lidge slot (native-android.yml): the Android SDK and a Gradle home on the
# slot's own disk, so Android never uses GitHub's shared 10 GB Actions cache.
#
# Each slot has its own persistent HOME and runs one job at a time (ci.yml), so nothing here is shared between jobs that
# run at once. Run it after setup-java and prepare-runner-env.
#
# - SDK: the runner's ANDROID_HOME when it already has every package below, otherwise ~/.cache/goat-ci/android-sdk,
#   installed once per slot from a pinned, checksummed archive.
# - Gradle home: ~/.cache/goat-ci/gradle. Over GOAT_LIDGE_GRADLE_MAX_MB (default 6144) the build cache goes first, then all
#   caches. Below GOAT_LIDGE_MIN_FREE_GB (default 40) free, all caches go, and a missing SDK is not installed.
#   Still below 10 GB, the job stops: a build needs several GB.
set -euo pipefail

TOOLS_URL="https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip"
TOOLS_SHA256="2d2d50857e4eb553af5a6dc3ad507a17adf43d115264b1afc116f95c92e5e258"
# compileSdk and ndkVersion of apps/mobile-android/build.gradle.kts, the default build tools of its Android Gradle Plugin,
# and the CMake that builds libgoatterminal.so.
PACKAGES=("platforms;android-36" "build-tools;35.0.0" "platform-tools" "ndk;27.1.12297006" "cmake;3.22.1")

fail() { echo "::error::lidge Android: $*" >&2; exit 1; }

[ -n "${HOME:-}" ] && [ "$HOME" != "/" ] && [ -d "$HOME" ] && [ -w "$HOME" ] || fail "HOME is not a writable folder"
min_free_gb="${GOAT_LIDGE_MIN_FREE_GB:-40}"
max_mb="${GOAT_LIDGE_GRADLE_MAX_MB:-6144}"
root="$HOME/.cache/goat-ci"
gradle_home="$root/gradle"
mkdir -p "$gradle_home"

free_gb() {
  if [ -n "${GOAT_LIDGE_FREE_GB_OVERRIDE:-}" ]; then echo "$GOAT_LIDGE_FREE_GB_OVERRIDE"; return; fi
  df -Pk "$HOME" | awk 'NR == 2 { printf "%d\n", $4 / 1048576 }'
}
gradle_mb() { du -sm "$gradle_home" | awk '{ print $1 }'; }

action="kept"
if [ "$(free_gb)" -lt "$min_free_gb" ]; then
  rm -rf "$gradle_home/caches"
  action="cleared, low disk"
elif [ "$(gradle_mb)" -gt "$max_mb" ]; then
  rm -rf "$gradle_home"/caches/build-cache-*
  action="build cache cleared"
  if [ "$(gradle_mb)" -gt "$max_mb" ]; then
    rm -rf "$gradle_home/caches"
    action="cleared, over the limit"
  fi
fi

[ "$(free_gb)" -ge 10 ] || fail "less than 10 GB free after clearing the Gradle caches"

# A slot is a share of the box: Gradle would otherwise start one worker per visible core.
if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
  printf 'org.gradle.workers.max=%s\n' "$CARGO_BUILD_JOBS" > "$gradle_home/gradle.properties"
fi

# package.xml is what sdkmanager writes last, so an interrupted install does not count.
has_packages() {
  local package
  for package in "${PACKAGES[@]}"; do
    [ -f "$1/${package//;//}/package.xml" ] || return 1
  done
}

sdk="$root/android-sdk"
if [ -n "${ANDROID_HOME:-}" ] && has_packages "$ANDROID_HOME"; then
  sdk="$ANDROID_HOME"
elif ! has_packages "$sdk"; then
  [ "$(free_gb)" -ge "$min_free_gb" ] || fail "less than ${min_free_gb} GB free, the SDK is not installed"
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  curl -fsSL --retry 3 -o "$work/tools.zip" "$TOOLS_URL"
  echo "$TOOLS_SHA256  $work/tools.zip" | sha256sum -c - > /dev/null || fail "the command line tools have the wrong checksum"
  python3 -m zipfile -e "$work/tools.zip" "$work"
  mkdir -p "$sdk"
  # The zip module drops the executable bit, so sdkmanager runs through sh.
  (yes || true) | sh "$work/cmdline-tools/bin/sdkmanager" --sdk_root="$sdk" --licenses > /dev/null
  sh "$work/cmdline-tools/bin/sdkmanager" --sdk_root="$sdk" --install "${PACKAGES[@]}" > /dev/null
  has_packages "$sdk" || fail "sdkmanager did not install every package"
fi

echo "lidge Android: sdk=$sdk gradle=$gradle_home ($action, $(gradle_mb) MiB) free=$(free_gb) GB"
if [ -n "${GITHUB_ENV:-}" ]; then
  printf '%s\n' "ANDROID_HOME=$sdk" "ANDROID_SDK_ROOT=$sdk" "GRADLE_USER_HOME=$gradle_home" >> "$GITHUB_ENV"
fi
