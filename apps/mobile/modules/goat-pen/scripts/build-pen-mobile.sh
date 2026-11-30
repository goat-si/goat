#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$root/go"
case "${1:-}" in
 ios)
  [ "$(uname -s)" = Darwin ] || { echo 'iOS builds require macOS' >&2; exit 1; }
  mkdir -p "$root/ios/Vendor"
  gomobile bind -target=ios,iossimulator -o "$root/ios/Vendor/GoatPen.xcframework" github.com/goat-si/goat/apps/pen/mobile .
  ;;
 android)
  case "$(hostname -s)" in lidge|lidgeai*|lidge-*) ;; *) echo 'Android builds are restricted to lidge' >&2; exit 1;; esac
  JAVA_HOME=${JAVA_HOME:-$HOME/opt/jdk-17}
  PATH="$JAVA_HOME/bin:$PATH"
  export JAVA_HOME PATH
  mkdir -p "$root/android/libs"
  TMPDIR="$root/android/.gomobile-tmp"
  mkdir "$TMPDIR"
  trap 'rm -rf "$TMPDIR"' EXIT
  export TMPDIR
  gomobile bind -target=android -androidapi=23 -o "$root/android/libs/goatpen.aar" github.com/goat-si/goat/apps/pen/mobile .
  ;;
 *) echo 'usage: build-pen-mobile.sh ios|android' >&2; exit 2 ;;
esac
