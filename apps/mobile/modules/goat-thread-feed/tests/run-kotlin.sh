#!/bin/bash
# Compiles the pure Kotlin core (model, JSON, policies, markdown) with the JVM compiler and runs the
# shared fixtures. Android UI classes need the Android SDK and are not compiled here.
# KOTLINC: a kotlinc binary (default: kotlinc on PATH).
set -euo pipefail
module_dir=$(cd "$(dirname "$0")/.." && pwd)
kotlinc_bin=${KOTLINC:-kotlinc}
scratch=${GOAT_THREAD_FEED_TEST_DIR:-$HOME/.cache/goat2/scratch/goat-thread-feed-kotlin}
rm -rf "$scratch" && mkdir -p "$scratch"
trap 'rm -rf "$scratch"' EXIT
src="$module_dir/android/src/main/java/expo/modules/goatthreadfeed"
"$kotlinc_bin" -nowarn "$src/FeedJson.kt" "$src/FeedModel.kt" "$src/FeedPolicies.kt" "$src/FeedMarkdown.kt" \
  "$module_dir/tests/android/FeedCoreTest.kt" -include-runtime -d "$scratch/feed-tests.jar"
java -cp "$scratch/feed-tests.jar" expo.modules.goatthreadfeed.FeedCoreTestKt "$module_dir/tests/fixtures"
