#!/usr/bin/env bash
# Builds goat2_client_ffi for this machine and stages everything a desktop JVM needs to run the UniFFI Kotlin bindings
# against the real Rust library: scripts/test-kotlin-ffi.sh, and the Android app's unit tests in their uniffiDirect mode.
#
#   build-host-test-ffi.sh             # Linux or macOS; writes target/goat-pen-rs/host-jvm (git-ignored)
#
#   bindings/expo/modules/goatpenrs/core/goat_client_core.kt   the Kotlin bindings, generated from the library below
#   lib/libgoat2_client_ffi.so (.dylib on macOS)               the Rust library
#   lib/libjnidispatch.so (.jnilib on macOS)                   JNA's own native part, which its Android AAR lacks here
#   jna.jar                                                    the desktop JNA jar the version above comes from
#   jvm.options                                                the two JNA paths, one JVM option per line
#   gradle.env                                                 KEY=value lines that point Gradle and its test JVMs here
#
# In CI, append gradle.env to $GITHUB_ENV before ./gradlew. In a shell, from the repository root:
#   set -a; . target/goat-pen-rs/host-jvm/gradle.env; set +a
# gradle.env replaces a JAVA_TOOL_OPTIONS that is already set. A build with -PgoatIncludeSharedNativeLibs=true reads the
# bindings folder only from -PgoatPenRsBindingsDir=<repo>/target/goat-pen-rs/host-jvm/bindings.
#
# JNA_JAR names a local JNA jar to use instead of the pinned download. It must be the version the app pins
# (apps/mobile-android/gradle/libs.versions.toml), because JNA refuses a native part of another version.
set -euo pipefail

module_dir="$(cd "$(dirname "$0")/.." && pwd)"
repo_root="$(git -C "$module_dir" rev-parse --show-toplevel)"
out="$repo_root/target/goat-pen-rs/host-jvm"
kotlin="expo/modules/goatpenrs/core/goat_client_core.kt"
cache="$HOME/.cache/goat2/scratch"
jna_version="5.17.0"
jna_sha256="b3a9408e7c51e08ef0e3bfcc08f443f6ec0f6191ba8cd7c18d53d2b22e5bdbc0"

die() { echo "build-host-test-ffi: $*" >&2; exit 1; }

case "${1:-}" in
  "") ;;
  -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
  *) echo "usage: build-host-test-ffi.sh" >&2; exit 64 ;;
esac

case "$(uname -s)" in
  Linux) jna_os=linux; library=libgoat2_client_ffi.so; dispatch=libjnidispatch.so ;;
  Darwin) jna_os=darwin; library=libgoat2_client_ffi.dylib; dispatch=libjnidispatch.jnilib ;;
  *) die "unsupported host: $(uname -s)" ;;
esac
case "$(uname -m)" in
  x86_64|amd64) jna_arch=x86-64 ;;
  arm64|aarch64) jna_arch=aarch64 ;;
  *) die "unsupported architecture: $(uname -m)" ;;
esac
# JAVA_TOOL_OPTIONS and a sourced gradle.env both split on whitespace.
case "$repo_root" in *[[:space:]]*) die "the checkout path contains whitespace: $repo_root" ;; esac
command -v unzip >/dev/null 2>&1 || die "unzip not found"

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | awk '{print $1}'
}

mkdir -p "$cache"
scratch="$(mktemp -d "$cache/goat-pen-rs-host-jvm.XXXXXX")"
trap 'rm -rf "$scratch"' EXIT

if [ -n "${JNA_JAR:-}" ]; then
  [ -f "$JNA_JAR" ] || die "JNA_JAR does not exist: $JNA_JAR"
  jna_jar="$JNA_JAR"
else
  jna_jar="$cache/jna-$jna_version.jar"
  if [ ! -f "$jna_jar" ] || [ "$(sha256_of "$jna_jar")" != "$jna_sha256" ]; then
    curl -sSfL --retry 3 -o "$scratch/jna.jar" \
      "https://repo1.maven.org/maven2/net/java/dev/jna/jna/$jna_version/jna-$jna_version.jar"
    [ "$(sha256_of "$scratch/jna.jar")" = "$jna_sha256" ] || die "the downloaded JNA $jna_version jar has the wrong SHA-256"
    mv "$scratch/jna.jar" "$jna_jar"
  fi
fi

"$module_dir/scripts/generate-bindings.sh" --out "$scratch/generated" >/dev/null

stage="$scratch/stage"
mkdir -p "$stage/bindings/$(dirname "$kotlin")" "$stage/lib"
cp "$scratch/generated/$kotlin" "$stage/bindings/$kotlin"
# generate-bindings.sh read the bindings out of this file, so the two always belong together.
(cd "$repo_root" && cp "${CARGO_TARGET_DIR:-target}/debug/$library" "$stage/lib/$library")
cp "$jna_jar" "$stage/jna.jar"
unzip -q -j "$jna_jar" "com/sun/jna/$jna_os-$jna_arch/$dispatch" -d "$stage/lib" ||
  die "$jna_jar has no $dispatch for $jna_os-$jna_arch"
cat >"$stage/jvm.options" <<OPTIONS
-Djna.library.path=$out/lib
-Djna.boot.library.path=$out/lib
OPTIONS
# One option without spaces or quotes: $GITHUB_ENV keeps quotes as part of the value, a shell removes them.
cat >"$stage/gradle.env" <<ENV
GOAT_PEN_RS_BINDINGS_DIR=$out/bindings
JAVA_TOOL_OPTIONS=-XX:VMOptionsFile=$out/jvm.options
ENV

rm -rf "$out"
mkdir -p "$(dirname "$out")"
mv "$stage" "$out"
# mv moves into an existing folder: another run in this worktree staged between the two commands above.
[ ! -e "$out/stage" ] || die "another run staged $out at the same time; run this again"
echo "host-jvm: $out"
