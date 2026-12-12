#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$root/go"
case "${PEN_CHANNEL-release}" in
 release) test_ldflags='' channel='' ;;
 dev) test_ldflags='-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev' channel=dev ;;
 *) echo 'PEN_CHANNEL must be release or dev' >&2; exit 2 ;;
esac
# The binds drop the Go symbol table and DWARF (-s -w): smaller AAR/xcframework and app, same panic stack traces.
bind_ldflags="-s -w${test_ldflags:+ $test_ldflags}"
# The Go linker ignores -X for a symbol that does not exist, so a renamed channel variable would silently give a
# Dev bind the release list. pen/mobile's test checks Channel() against PEN_TEST_CHANNEL with the same ldflags.
(cd "$root/../../../../pen" && PEN_TEST_CHANNEL="$channel" go test -count=1 -ldflags "$test_ldflags" -run '^TestNodeAndIdentityInputs$' ./mobile) ||
 { echo "pen/mobile is not linked for channel '${channel:-release}'; check the -X path in build-pen-mobile.sh" >&2; exit 1; }
case "${1:-}" in
 ios)
  [ "$(uname -s)" = Darwin ] || { echo 'iOS builds require macOS' >&2; exit 1; }
  mkdir -p "$root/ios/Vendor"
  gomobile bind -ldflags "$bind_ldflags" -target=ios,iossimulator -o "$root/ios/Vendor/GoatPen.xcframework" github.com/goat-si/goat/apps/pen/mobile .
  printf '%s\n' "${channel:-release}" > "$root/ios/Vendor/GoatPen.channel"
  ;;
 android)
  if [ -z "${JAVA_HOME:-}" ] && [ -d "$HOME/opt/jdk-17" ]; then
   JAVA_HOME="$HOME/opt/jdk-17"
  fi
  if [ -n "${JAVA_HOME:-}" ]; then
   PATH="$JAVA_HOME/bin:$PATH"
   export JAVA_HOME PATH
  fi
  mkdir -p "$root/android/libs"
  TMPDIR="$root/android/.gomobile-tmp"
  mkdir "$TMPDIR"
  trap 'rm -rf "$TMPDIR"' EXIT
  export TMPDIR
  # -androidapi matches minSdkVersion in app.config.ts.
  # NDK r27 defaults to 4 KiB ELF alignment on Android API 24. Align libgojni.so for 16 KiB devices too.
  android_ldflags="$bind_ldflags -extldflags=-Wl,-z,max-page-size=16384,-z,common-page-size=16384"
  gomobile bind -ldflags "$android_ldflags" -target=android -androidapi=24 -o "$root/android/libs/goatpen.aar" github.com/goat-si/goat/apps/pen/mobile .
  ;;
 *) echo 'usage: build-pen-mobile.sh ios|android' >&2; exit 2 ;;
esac
