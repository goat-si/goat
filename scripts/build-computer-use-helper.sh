#!/usr/bin/env bash
# Build and sign "GOAT 2 Computer Use", the macOS helper that owns computer use's TCC identity and
# runs the pinned cua-driver as its direct child (apps/desktop/native/computer-use-helper/main.swift).
# Port of GOAT v1 scripts/build-computer-use-helper.ts @ 916b5ccc1b2 (see docs/PROVENANCE.md):
# the same layout (Contents/MacOS/<name>, Contents/Resources/cua-driver/{cua-driver,
# cua-cursor-theme}, Contents/Resources/notices), universal swiftc build for macOS 13, signing inside
# out (driver binaries, then the helper with its entitlements), then codesign --verify --strict --deep.
#
#   scripts/build-computer-use-helper.sh [--channel dev]
#
# Prints the built helper's path. Only the dev channel builds today, and it is signed ad-hoc, as v1
# allows for dev only: every ad-hoc build is a new app to macOS, so its Accessibility and Screen
# Recording grants stop applying (v1 AD_HOC_WARNING, #1333). To keep grants across GOAT 2 (Dev)
# rebuilds, the helper is cached by the hash of everything it is built from, in
# ~/.cache/goat2/computer-use-helper/<channel>/<hash>/ (AGENTS.md scratch rules): an unchanged helper
# is reused byte for byte, signature included. The key is this script, the Swift sources, Info.plist,
# entitlements, the icon and the driver binaries; the Swift compiler is left out on purpose, so an
# Xcode update does not rebuild the helper and drop its grants. Developer ID channels wait for docs/gaps/cu-sign.md.
set -euo pipefail

CHANNEL=dev
while [[ $# -gt 0 ]]; do
  case "$1" in
    --channel) CHANNEL="$2"; shift 2 ;;
    *) echo "build-computer-use-helper: unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$(uname -s)" == Darwin ]] || { echo "build-computer-use-helper: the helper builds on macOS only" >&2; exit 1; }
case "$CHANNEL" in
  dev) NAME="GOAT 2 Computer Use (Dev)"; BUNDLE_ID="si.goat.goat2.dev.computer-use" ;;
  *) echo "build-computer-use-helper: channel $CHANNEL needs a Developer ID signature (docs/gaps/cu-sign.md); only dev builds today" >&2; exit 1 ;;
esac

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$REPO/apps/desktop/native/computer-use-helper"
VERSION="$(sed -n 's/^pub const DRIVER_VERSION: \&str = "\(.*\)";$/\1/p' "$REPO/crates/goat2-host/src/cua/pin.rs")"
DRIVER_BIN="$("$REPO/scripts/fetch-cua-driver.sh")" \
  || { echo "build-computer-use-helper: the pinned cua-driver could not be fetched and proved" >&2; exit 1; }
DRIVER_DIR="$(dirname "$DRIVER_BIN")"
for f in cua-driver cua-cursor-theme LICENSE THIRD_PARTY_NOTICES.md; do
  [[ -f "$DRIVER_DIR/$f" ]] || { echo "build-computer-use-helper: the driver release lacks $f" >&2; exit 1; }
done

sources=()
while IFS= read -r f; do sources+=("$f"); done < <(find "$SRC" -maxdepth 1 -name '*.swift' | LC_ALL=C sort)
inputs=("$0" "${sources[@]}" "$SRC/Info.plist" "$SRC/entitlements.plist" "$SRC/icon-1024.png" \
  "$DRIVER_DIR/cua-driver" "$DRIVER_DIR/cua-cursor-theme" "$DRIVER_DIR/LICENSE" "$DRIVER_DIR/THIRD_PARTY_NOTICES.md")
for f in "${inputs[@]}"; do
  [[ -f "$f" ]] || { echo "build-computer-use-helper: missing input $f" >&2; exit 1; }
done
HASH="$( {
  echo "channel=$CHANNEL name=$NAME id=$BUNDLE_ID version=$VERSION"
  shasum -a 256 "${inputs[@]}" | awk '{print $1}'
} | shasum -a 256 | cut -c1-24 )"
CACHE="$HOME/.cache/goat2/computer-use-helper/$CHANNEL"
FINAL="$CACHE/$HASH/$NAME.app"

# One build at a time per channel on this machine (worktrees share the cache).
LOCK="$CACHE.lock"
mkdir -p "$(dirname "$LOCK")"
locked=0
for _ in $(seq 1 600); do
  if mkdir "$LOCK" 2>/dev/null; then locked=1; break; fi
  sleep 1
done
[[ $locked == 1 ]] || { echo "build-computer-use-helper: another build holds $LOCK" >&2; exit 1; }
trap 'rmdir "$LOCK" 2>/dev/null || true' EXIT

verify() {
  local app="$1"
  [[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null)" == "$BUNDLE_ID" ]] \
    && codesign --verify --strict --deep "$app" 2>/dev/null \
    && [[ "$(env -i "$app/Contents/Resources/cua-driver/cua-driver" --version 2>/dev/null)" == "cua-driver $VERSION" ]]
}

if [[ -d "$FINAL" ]] && verify "$FINAL"; then
  echo "$FINAL"
  exit 0
fi

echo "==> building $NAME ($BUNDLE_ID, input $HASH)" >&2
STAGE="$CACHE/$HASH.part"
rm -rf "$STAGE" "$CACHE/$HASH"
APP="$STAGE/$NAME.app"
C="$APP/Contents"
mkdir -p "$C/MacOS" "$C/Resources/cua-driver" "$C/Resources/notices" "$STAGE/work"

# Driver: the universal release binary, both slices checked (v1 stageComputerUseDriver).
for slice in arm64 x86_64; do lipo "$DRIVER_DIR/cua-driver" -verify_arch "$slice"; done
install -m 755 "$DRIVER_DIR/cua-driver" "$C/Resources/cua-driver/cua-driver"
install -m 755 "$DRIVER_DIR/cua-cursor-theme" "$C/Resources/cua-driver/cua-cursor-theme"
cp "$DRIVER_DIR/LICENSE" "$C/Resources/notices/cua-driver-LICENSE"
cp "$DRIVER_DIR/THIRD_PARTY_NOTICES.md" "$C/Resources/notices/cua-driver-THIRD_PARTY_NOTICES.md"

# Launcher and service: one universal executable (v1 compileComputerUseLauncher).
for slice in arm64 x86_64; do
  xcrun swiftc -O -target "$slice-apple-macos13.0" -lbsm -o "$STAGE/work/helper-$slice" "${sources[@]}"
done
lipo -create -output "$C/MacOS/$NAME" "$STAGE/work/helper-arm64" "$STAGE/work/helper-x86_64"

# Info.plist (v1 renderHelperInfoPlist): a dev helper serves any parent of this user (ad-hoc has no
# team to check a parent against).
sed -e "s|@APP_NAME@|$NAME|g" -e "s|@BUNDLE_ID@|$BUNDLE_ID|g" -e "s|@VERSION@|$VERSION|g" \
  -e "s|@ALLOW_ANY_PARENT@|<true/>|g" "$SRC/Info.plist" > "$C/Info.plist"
plutil -lint "$C/Info.plist" >/dev/null

# Icon (v1: sips into an iconset, then iconutil).
ICONSET="$STAGE/work/AppIcon.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$SRC/icon-1024.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$SRC/icon-1024.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$C/Resources/AppIcon.icns"
rm -rf "$STAGE/work"

# Inside out: driver binaries, then the helper with its entitlements (v1 signComputerUseHelper).
echo "WARNING: $NAME is signed ad-hoc; a new build of it loses its Accessibility and Screen Recording grants (remove the old rows in System Settings, then allow the new one)." >&2
for bin in cua-driver cua-cursor-theme; do
  codesign --force --options runtime --sign - "$C/Resources/cua-driver/$bin"
done
codesign --force --options runtime --sign - --entitlements "$SRC/entitlements.plist" "$APP"
verify "$APP" || { echo "build-computer-use-helper: the built helper does not verify" >&2; exit 1; }

mkdir -p "$CACHE/$HASH"
mv "$APP" "$FINAL"
rm -rf "$STAGE"
# Keep the two newest builds per channel.
ls -1dt "$CACHE"/*/ 2>/dev/null | grep -v '\.part/$' | tail -n +3 | while IFS= read -r old; do rm -rf "$old"; done
echo "$FINAL"
