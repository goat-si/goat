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
  [ "$(hostname -s)" = lidge ] || { echo 'Android builds are restricted to lidge' >&2; exit 1; }
  mkdir -p "$root/android/libs"
  gomobile bind -target=android -o "$root/android/libs/goatpen.aar" github.com/goat-si/goat/apps/pen/mobile .
  ;;
 *) echo 'usage: build-pen-mobile.sh ios|android' >&2; exit 2 ;;
esac
