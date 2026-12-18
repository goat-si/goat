#!/usr/bin/env bash
# Compiles the generated UniFFI Kotlin bindings + GoatFeedReducerBridge.kt + FeedModel.kt + FeedJson.kt
# against the host goat2_client_ffi cdylib and runs the shared row-batches.json conformance harness on JVM.
# Requires: kotlinc, java, and JNA jar (downloaded once into scratch cache if JNA_JAR is unset).
set -euo pipefail

module_dir="$(cd "$(dirname "$0")/.." && pwd)"
repo_root="$(git -C "$module_dir" rev-parse --show-toplevel)"
kotlinc_bin="${KOTLINC:-kotlinc}"

if ! command -v "$kotlinc_bin" >/dev/null 2>&1; then
  echo "NOT RUN: Kotlin UniFFI conformance (kotlinc not found on PATH)" >&2
  # Exit 77 (autotools/CI skip sentinel) so a skipped run is never mistaken for a passing gate.
  exit 77
fi

scratch="$HOME/.cache/goat2/scratch/goat-pen-rs-kotlin-ffi"
rm -rf "$scratch"
mkdir -p "$scratch"
trap 'rm -rf "$scratch"' EXIT

"$module_dir/scripts/generate-bindings.sh" --out "$scratch/generated" >/dev/null

jna_jar="${JNA_JAR:-$HOME/.cache/goat2/scratch/jna-5.17.0.jar}"
if [ ! -f "$jna_jar" ]; then
  curl -sSfL -o "$jna_jar" "https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.17.0/jna-5.17.0.jar"
fi

thread_feed_src="$module_dir/../goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed"
"$kotlinc_bin" -nowarn -cp "$jna_jar" \
  "$scratch/generated/expo/modules/goatpenrs/core/goat_client_core.kt" \
  "$thread_feed_src/FeedJson.kt" \
  "$thread_feed_src/FeedModel.kt" \
  "$module_dir/android/src/main/java/expo/modules/goatpenrs/GoatFeedReducerBridge.kt" \
  "$module_dir/tests/kotlin/GoatFeedReducerConformanceMain.kt" \
  -include-runtime -d "$scratch/conformance.jar"

java -Djna.library.path="$repo_root/target/debug" \
  -cp "$scratch/conformance.jar:$jna_jar" \
  expo.modules.goatpenrs.GoatFeedReducerConformanceMainKt \
  "$module_dir/../goat-thread-feed/tests/fixtures/row-batches.json"

# Android memory work (weak forwarding listeners, Rust trims): GoatClientCoreBridge and GoatClientCoreSockets need only
# the JVM and the bindings, so they run here against the real library.
pen_rs_src="$module_dir/android/src/main/java/expo/modules/goatpenrs"
"$kotlinc_bin" -nowarn -cp "$jna_jar" \
  "$scratch/generated/expo/modules/goatpenrs/core/goat_client_core.kt" \
  "$module_dir/../goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/NativeFrameIngress.kt" \
  "$pen_rs_src/WeakForwarder.kt" \
  "$pen_rs_src/GoatClientCoreBridge.kt" \
  "$pen_rs_src/GoatClientCoreSockets.kt" \
  "$module_dir/tests/kotlin/GoatMemoryTrimMain.kt" \
  -include-runtime -d "$scratch/memory-trim.jar"

java -Djna.library.path="$repo_root/target/debug" \
  -cp "$scratch/memory-trim.jar:$jna_jar" \
  expo.modules.goatpenrs.GoatMemoryTrimMainKt
