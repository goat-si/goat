#!/bin/bash
# Compiles the Android sources (everything except the Expo module DSL file) against the Android 35
# platform jar and the AndroidX libraries the module declares, with tests/android/stubs standing in for
# the three Expo view classes. Downloads the jars once into a scratch cache (needs network).
# KOTLINC: a kotlinc binary (default: kotlinc on PATH).
set -euo pipefail
module_dir=$(cd "$(dirname "$0")/.." && pwd)
kotlinc_bin=${KOTLINC:-kotlinc}
deps=${GOAT_THREAD_FEED_ANDROID_DEPS:-$HOME/.cache/goat2/scratch/goat-thread-feed-android-deps}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
mkdir -p "$deps"
fetch_aar() { # path/name/version/name-version
  local name
  name=$(basename "$1")
  [ -f "$deps/$name.jar" ] && return
  curl -sSfL -o "$out/$name.aar" "${2:-https://dl.google.com/android/maven2}/$1.aar"
  unzip -q -o "$out/$name.aar" classes.jar -d "$out/$name"
  mv "$out/$name/classes.jar" "$deps/$name.jar"
}
if [ ! -f "$deps/android.jar" ]; then
  curl -sSfL -o "$out/platform.zip" https://dl.google.com/android/repository/platform-35_r02.zip
  unzip -q -j "$out/platform.zip" '*/android.jar' -d "$deps"
fi
fetch_aar io/github/erweixin/ratex-android/0.1.15/ratex-android-0.1.15 https://repo.maven.apache.org/maven2
fetch_aar androidx/recyclerview/recyclerview/1.3.2/recyclerview-1.3.2
fetch_aar androidx/webkit/webkit/1.11.0/webkit-1.11.0
fetch_aar androidx/core/core/1.13.1/core-1.13.1
[ -f "$deps/annotation.jar" ] || curl -sSfL -o "$deps/annotation.jar" \
  https://dl.google.com/android/maven2/androidx/annotation/annotation-jvm/1.8.0/annotation-jvm-1.8.0.jar
classpath=$(ls "$deps"/*.jar | tr '\n' ':')
sources=()
for file in "$module_dir"/android/src/main/java/expo/modules/goatthreadfeed/*.kt; do
  [ "$(basename "$file")" = "GoatThreadFeedModule.kt" ] || sources+=("$file")
done
while IFS= read -r stub; do sources+=("$stub"); done < <(find "$module_dir/tests/android/stubs" -name '*.kt')
"$kotlinc_bin" -no-jdk -nowarn -cp "$classpath" "${sources[@]}" -d "$out/classes"
echo "Android sources compile: ok (${#sources[@]} files)"
