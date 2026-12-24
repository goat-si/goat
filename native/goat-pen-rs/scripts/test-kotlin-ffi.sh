#!/usr/bin/env bash
# Builds and stages the host goat2_client_ffi library with its Kotlin bindings (build-host-test-ffi.sh), then compiles
# the bindings + GoatFeedReducerBridge.kt + FeedModel.kt + FeedJson.kt against them and runs the shared row-batches.json
# conformance harness and the memory-trim harness on this machine's JVM.
#
#   test-kotlin-ffi.sh [--fetch-kotlinc]
#
# Requires java and kotlinc (KOTLINC names another binary). Without kotlinc the library is still staged and the script
# exits 77. --fetch-kotlinc downloads the pinned compiler into ~/.cache/goat2/scratch when none is installed.
set -euo pipefail

module_dir="$(cd "$(dirname "$0")/.." && pwd)"
repo_root="$(git -C "$module_dir" rev-parse --show-toplevel)"
host_jvm="$repo_root/target/goat-pen-rs/host-jvm"
kotlinc_bin="${KOTLINC:-kotlinc}"
# The Kotlin version of the Android app (apps/mobile-android/gradle/libs.versions.toml) and its published SHA-256.
kotlin_version="2.2.21"
kotlin_sha256="a623871f1cd9c938946948b70ef9170879f0758043885bbd30c32f024e511714"
fetch_kotlinc=0

die() { echo "test-kotlin-ffi: $*" >&2; exit 1; }

case "${1:-}" in
  "") ;;
  --fetch-kotlinc) fetch_kotlinc=1 ;;
  -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
  *) echo "usage: test-kotlin-ffi.sh [--fetch-kotlinc]" >&2; exit 64 ;;
esac

cache="$HOME/.cache/goat2/scratch"
mkdir -p "$cache"
scratch="$(mktemp -d "$cache/goat-pen-rs-kotlin-ffi.XXXXXX")"
trap 'rm -rf "$scratch"' EXIT

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | awk '{print $1}'
}

fetch_kotlin_compiler() {
  local home="$cache/kotlin-compiler-$kotlin_version" zip="$scratch/kotlin-compiler.zip"
  if [ ! -x "$home/bin/kotlinc" ]; then
    curl -sSfL --retry 3 -o "$zip" \
      "https://github.com/JetBrains/kotlin/releases/download/v$kotlin_version/kotlin-compiler-$kotlin_version.zip"
    [ "$(sha256_of "$zip")" = "$kotlin_sha256" ] || die "the downloaded Kotlin $kotlin_version compiler has the wrong SHA-256"
    unzip -q "$zip" -d "$scratch/kotlin"
    # The rename is the last step, so an existing folder is a complete compiler from a run that finished first.
    [ -d "$home" ] || mv "$scratch/kotlin/kotlinc" "$home"
  fi
  kotlinc_bin="$home/bin/kotlinc"
}

"$module_dir/scripts/build-host-test-ffi.sh"

if ! command -v "$kotlinc_bin" >/dev/null 2>&1; then
  if [ "$fetch_kotlinc" -eq 1 ]; then
    fetch_kotlin_compiler
  else
    echo "NOT RUN: Kotlin UniFFI conformance (kotlinc not found on PATH; --fetch-kotlinc downloads it)" >&2
    # Exit 77 (autotools/CI skip sentinel) so a skipped run is never mistaken for a passing gate.
    exit 77
  fi
fi

jna_jar="$host_jvm/jna.jar"
bindings="$host_jvm/bindings/expo/modules/goatpenrs/core/goat_client_core.kt"

# The kotlinc launcher defaults to a 256 MB heap, too little for the generated bindings.
compile_kotlin() {
  JAVA_OPTS="${JAVA_OPTS:--Xmx3g}" "$kotlinc_bin" "$@"
}

# run_harness <jar> <main class> [args...]
# jna.nounpack keeps JNA from unpacking the native part inside jna.jar, so this proves the staged one works: it is the
# only one an Android unit test has, because the app depends on JNA's AAR.
run_harness() {
  local jar="$1" main="$2"
  shift 2
  java -XX:VMOptionsFile="$host_jvm/jvm.options" -Djna.nounpack=true -cp "$jar:$jna_jar" "$main" "$@"
}

# The app's shared Expo-free Kotlin sources.
libs="$repo_root/native/android/libs"
thread_feed_src="$libs/goat-thread-feed-core/src/main/java/si/goat/mobile/threadfeed"
pen_core_src="$libs/goat-pen-core/src/main"

# harness_source <name>: a copy of tests/kotlin/<name>.kt whose imports name the packages above. The harnesses still
# import the module packages these sources had before they moved to native/android/libs (#6425).
harness_source() {
  local copy="$scratch/$1.kt"
  sed -e 's/^import expo\.modules\.goatthreadfeed\./import si.goat.mobile.threadfeed./' \
    -e 's/^import expo\.modules\.goatnativecontrols\./import si.goat.mobile.platform./' \
    -e 's/^package expo\.modules\.goatpenrs$/&; import expo.modules.goatpenrs.core.*/' \
    "$module_dir/tests/kotlin/$1.kt" >"$copy"
  echo "$copy"
}

compile_kotlin -nowarn -cp "$jna_jar" \
  "$bindings" \
  "$thread_feed_src/FeedJson.kt" \
  "$thread_feed_src/FeedModel.kt" \
  "$pen_core_src/ffi-java/expo/modules/goatpenrs/core/GoatFeedReducerBridge.kt" \
  "$(harness_source GoatFeedReducerConformanceMain)" \
  -include-runtime -d "$scratch/conformance.jar"

run_harness "$scratch/conformance.jar" expo.modules.goatpenrs.GoatFeedReducerConformanceMainKt \
  "$repo_root/crates/goat2-client-core/tests/fixtures/row-batches.json"

# Android memory work (weak forwarding listeners, Rust trims): GoatClientCoreBridge and GoatClientCoreSockets need only
# the JVM and the bindings, so they run here against the real library.
compile_kotlin -nowarn -cp "$jna_jar" \
  "$bindings" \
  "$libs/goat-platform-core/src/main/java/si/goat/mobile/platform/NativeFrameIngress.kt" \
  "$pen_core_src/java/si/goat/mobile/pen/WeakForwarder.kt" \
  "$pen_core_src/ffi-java/expo/modules/goatpenrs/core/GoatClientCoreBridge.kt" \
  "$pen_core_src/ffi-java/expo/modules/goatpenrs/core/GoatClientCoreSockets.kt" \
  "$(harness_source GoatMemoryTrimMain)" \
  -include-runtime -d "$scratch/memory-trim.jar"

run_harness "$scratch/memory-trim.jar" expo.modules.goatpenrs.GoatMemoryTrimMainKt
echo "test-kotlin-ffi: both harnesses passed against $host_jvm"
