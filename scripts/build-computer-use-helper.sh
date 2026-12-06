#!/usr/bin/env bash
# Build and sign "GOAT 2 Computer Use", the macOS helper that owns computer use's TCC identity and
# runs the pinned cua-driver as its direct child (apps/desktop/native/computer-use-helper/main.swift).
# Produces Contents/MacOS/<name>, Contents/Resources/cua-driver/{cua-driver,cua-cursor-theme}, and
# Contents/Resources/notices, supports universal or target-arch (arm64|x86_64) builds for macOS 13+,
# signs inside-out (driver binaries, then the helper with entitlements), and verifies with
# codesign --verify --strict --deep.
#
#   scripts/build-computer-use-helper.sh [--channel dev|nightly|stable]
#       [--arch arm64|x86_64|universal] [--identity <id> | --ad-hoc]
#
# Prints the built helper's path. Automatically uses GOAT's Developer ID Application identity
# (team U9ATA49N28) when available in the login keychain (or explicitly via --identity /
# GOAT2_MAC_SIGN_IDENTITY), with designated requirement pinning bundle id + team so rebuilds keep
# Accessibility and Screen Recording grants. Before compiling, a Developer ID build proves this session
# can sign (scripts/release/mac-runner-preflight.sh --signing: keychain unlocked, one real codesign;
# SSH sessions cannot use the login keychain). "auto" (the default) falls back cleanly to ad-hoc only on
# dev, when the Developer ID cert is missing or cannot sign here; nightly and stable then stop with an
# error and never ship an ad-hoc helper. An explicit identity never falls back. --ad-hoc /
# GOAT2_MAC_SIGN_IDENTITY="-" is dev-only.
# Cached by the hash of everything it is built from (including arch and signing mode) in
# ~/.cache/goat2/computer-use-helper/<channel>/<hash>/.
set -euo pipefail

GOAT_TEAM_ID="U9ATA49N28"
CHANNEL=dev
ARCH="${GOAT2_HELPER_ARCH:-universal}"
SIGN_EXPLICIT="${GOAT2_MAC_SIGN_IDENTITY:-}"
FORCE_AD_HOC=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --channel) CHANNEL="${2:-}"; shift 2 ;;
    --arch) ARCH="${2:-}"; shift 2 ;;
    --identity) SIGN_EXPLICIT="${2:-}"; shift 2 ;;
    --ad-hoc) FORCE_AD_HOC=1; SIGN_EXPLICIT="-"; shift ;;
    -h|--help)
      echo "Usage: scripts/build-computer-use-helper.sh [--channel dev|nightly|stable] [--arch arm64|x86_64|universal] [--identity <id> | --ad-hoc]"
      exit 0
      ;;
    *) echo "build-computer-use-helper: unknown argument $1" >&2; exit 2 ;;
  esac
done

case "$ARCH" in
  arm64|x86_64|universal) ;;
  *) echo "build-computer-use-helper: unknown arch $ARCH (expected arm64, x86_64, or universal)" >&2; exit 2 ;;
esac

[[ "$(uname -s)" == Darwin ]] || { echo "build-computer-use-helper: the helper builds on macOS only" >&2; exit 1; }
case "$CHANNEL" in
  dev) NAME="GOAT 2 Computer Use (Dev)"; BUNDLE_ID="si.goat.goat2.dev.computer-use" ;;
  nightly) NAME="GOAT 2 Computer Use (Nightly)"; BUNDLE_ID="si.goat.goat2.nightly.computer-use" ;;
  stable) NAME="GOAT 2 Computer Use"; BUNDLE_ID="si.goat.goat2.computer-use" ;;
  *) echo "build-computer-use-helper: unknown channel $CHANNEL (expected dev, nightly, or stable)" >&2; exit 2 ;;
esac

# Resolve signing identity: explicit --ad-hoc / "-", explicit --identity, or auto-detect team U9ATA49N28.
SIGN_IDENTITY="-"
SIGN_TEAM=""
SIGN_AUTO=0
if [[ $FORCE_AD_HOC == 1 || "$SIGN_EXPLICIT" == "-" ]]; then
  if [[ "$CHANNEL" != "dev" ]]; then
    echo "build-computer-use-helper: channel $CHANNEL requires a Developer ID signature; --ad-hoc is dev-only" >&2
    exit 1
  fi
  SIGN_IDENTITY="-"
elif [[ -n "$SIGN_EXPLICIT" && "$SIGN_EXPLICIT" != "auto" ]]; then
  IDENTITIES="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  MATCH_LINE="$(printf '%s\n' "$IDENTITIES" | awk -v want="$SIGN_EXPLICIT" '
    match($0, /^[[:space:]]*[0-9]+\)[[:space:]]+([0-9A-Fa-f]{40})[[:space:]]+"([^"]+)"/) {
      line = substr($0, RSTART, RLENGTH)
      sub(/^[[:space:]]*[0-9]+\)[[:space:]]+/, "", line)
      hash = toupper(substr(line, 1, 40))
      name = substr(line, 43)
      sub(/^"/, "", name); sub(/"$/, "", name)
      if (name == want || hash == toupper(want)) { print name; exit }
    }
  ')"
  if [[ -z "$MATCH_LINE" ]]; then
    echo "build-computer-use-helper: requested signing identity '$SIGN_EXPLICIT' was not found in the keychain" >&2
    exit 1
  fi
  SIGN_IDENTITY="$MATCH_LINE"
  SIGN_TEAM="$(printf '%s' "$SIGN_IDENTITY" | sed -n 's/.*(\([A-Z0-9]\{10\}\))$/\1/p')"
  if [[ -z "$SIGN_TEAM" ]]; then
    echo "build-computer-use-helper: signing identity '$SIGN_IDENTITY' has no Team ID" >&2
    exit 1
  fi
else
  SIGN_AUTO=1
  IDENTITIES="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  MATCH_LINE="$(printf '%s\n' "$IDENTITIES" | sed -n "s/^[[:space:]]*[0-9][0-9]*)[[:space:]]*[0-9A-Fa-f]\{40\}[[:space:]]*\"\(Developer ID Application: [^\"]*(${GOAT_TEAM_ID})\)\".*/\1/p" | head -n 1)"
  if [[ -n "$MATCH_LINE" ]]; then
    SIGN_IDENTITY="$MATCH_LINE"
    SIGN_TEAM="$GOAT_TEAM_ID"
  elif [[ "$CHANNEL" != "dev" ]]; then
    echo "build-computer-use-helper: channel $CHANNEL requires a Developer ID Application identity for team $GOAT_TEAM_ID" >&2
    exit 1
  else
    SIGN_IDENTITY="-"
  fi
fi

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$REPO/apps/desktop/native/computer-use-helper"

# Developer ID signing needs the login keychain, which SSH sessions cannot use: prove it with one real
# codesign (mac-runner-preflight.sh --signing, on stderr: stdout carries only the helper's path) before
# compiling. Dev with "auto" falls back to ad-hoc here; nightly, stable and explicit identities stop.
# Returns 0 with SIGN_TEAM/SIGN_IDENTITY unchanged, or 0 after switching to ad-hoc (dev auto only).
ensure_signing_works() {
  [[ -n "$SIGN_TEAM" ]] || return 0
  local args=(--signing --identity "$SIGN_IDENTITY")
  [[ $SIGN_AUTO == 1 ]] || args+=(--any-team)
  if bash "$REPO/scripts/release/mac-runner-preflight.sh" "${args[@]}" >&2; then
    return 0
  fi
  if [[ $SIGN_AUTO == 1 && "$CHANNEL" == "dev" ]]; then
    echo "WARNING: Developer ID signing does not work in this session for $NAME; falling back cleanly to ad-hoc signing (dev only)." >&2
    SIGN_TEAM=""
    SIGN_IDENTITY="-"
    return 0
  fi
  echo "build-computer-use-helper: channel $CHANNEL needs Developer ID signing with '$SIGN_IDENTITY', and this session cannot sign (see FAIL above). SSH sessions cannot use the login keychain: run the build from the logged-in GUI session on this Mac (e.g. a GOAT 2 thread there) or log in at its console." >&2
  exit 1
}

if [[ -n "${GOAT2_HELPER_SIGNING_CHECK_ONLY:-}" ]]; then
  # Test hook (scripts/test-dev-app-signing-preflight.sh): resolve and prove the signing mode, then stop
  # before the driver fetch, the compile and the cache.
  ensure_signing_works
  echo "signing: ${SIGN_TEAM:-ad-hoc}"
  exit 0
fi

VERSION="$(sed -n 's/^pub const DRIVER_VERSION: \&str = "\(.*\)";$/\1/p' "$REPO/crates/goat2-host-cua/src/cua/pin.rs")"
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

compute_hash() {
  local sign_key="$1"
  {
    echo "channel=$CHANNEL arch=$ARCH name=$NAME id=$BUNDLE_ID version=$VERSION sign=$sign_key"
    shasum -a 256 "${inputs[@]}" | awk '{print $1}'
  } | shasum -a 256 | cut -c1-24
}

SIGN_KEY="${SIGN_TEAM:-adhoc}"
HASH="$(compute_hash "$SIGN_KEY")"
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

verify_arch_slices() {
  local bin="$1"
  if [[ "$ARCH" == "universal" ]]; then
    lipo "$bin" -verify_arch arm64 && lipo "$bin" -verify_arch x86_64
  else
    lipo "$bin" -verify_arch "$ARCH"
  fi
}

stage_driver_binary() {
  local src="$1" dst="$2"
  verify_arch_slices "$src"
  if [[ "$ARCH" == "universal" ]]; then
    install -m 755 "$src" "$dst"
  else
    local archs
    archs="$(lipo -archs "$src" 2>/dev/null || true)"
    if [[ "$archs" == "$ARCH" ]]; then
      install -m 755 "$src" "$dst"
    else
      lipo "$src" -thin "$ARCH" -output "$dst"
      chmod 755 "$dst"
    fi
  fi
}

stage_cursor_theme_binary() {
  local src="$1" dst="$2"
  # Only inspect/thin cua-cursor-theme with lipo when file + lipo -info confirm a Mach-O
  # universal binary, so a single-arch or non-universal theme binary never breaks the build.
  if file -b "$src" 2>/dev/null | grep -qi "Mach-O universal binary" \
    && lipo -info "$src" >/dev/null 2>&1; then
    if [[ "$ARCH" != "universal" ]] && lipo "$src" -verify_arch "$ARCH" 2>/dev/null; then
      lipo "$src" -thin "$ARCH" -output "$dst"
      chmod 755 "$dst"
      return 0
    fi
  fi
  install -m 755 "$src" "$dst"
}

list_toolchain_rpaths() {
  local bin="$1"
  otool -arch all -l "$bin" 2>/dev/null | awk '
    $1 == "cmd" && $2 == "LC_RPATH" { in_rpath = 1; next }
    in_rpath && $1 == "path" {
      p = $2
      if (p ~ /^\/Applications\/Xcode/ || p ~ /\.xctoolchain\// || p ~ /^\/Library\/Developer\// || p ~ /^\/Users\// || p ~ /^\/private\/tmp\// || p ~ /^\/var\/folders\//) {
        print p
      }
      in_rpath = 0
    }
  ' | LC_ALL=C sort -u
}

list_non_system_dylibs() {
  local bin="$1"
  otool -arch all -L "$bin" 2>/dev/null | awk '
    /^[[:space:]]+/ {
      p = $1
      if (p ~ /^\// && p !~ /^\/System\/Library\// && p !~ /^\/usr\/lib\//) {
        print p
      }
    }
  ' | LC_ALL=C sort -u
}

strip_toolchain_rpaths_single() {
  local bin="$1"
  local rpath
  while IFS= read -r rpath; do
    [[ -n "$rpath" ]] || continue
    install_name_tool -delete_rpath "$rpath" "$bin"
  done < <(list_toolchain_rpaths "$bin")
}

strip_toolchain_rpaths() {
  local bin="$1" work_dir="$2"
  local archs slice
  archs="$(lipo -archs "$bin" 2>/dev/null || true)"
  if [[ -z "$archs" ]]; then
    return 0
  fi
  local arch_list=()
  read -r -a arch_list <<< "$archs"
  if [[ "${#arch_list[@]}" -le 1 ]]; then
    strip_toolchain_rpaths_single "$bin"
  else
    mkdir -p "$work_dir"
    local thin_files=()
    local base
    base="$(basename "$bin")"
    for slice in "${arch_list[@]}"; do
      local thin="$work_dir/${base}-${slice}"
      lipo "$bin" -thin "$slice" -output "$thin"
      strip_toolchain_rpaths_single "$thin"
      thin_files+=("$thin")
    done
    lipo -create -output "$bin" "${thin_files[@]}"
    chmod 755 "$bin"
    rm -f "${thin_files[@]}"
  fi
  if [[ -n "$(list_toolchain_rpaths "$bin")" ]]; then
    echo "build-computer-use-helper: failed to strip toolchain LC_RPATH from $bin" >&2
    return 1
  fi
  local bad_dylibs
  bad_dylibs="$(list_non_system_dylibs "$bin")"
  if [[ -n "$bad_dylibs" ]]; then
    echo "build-computer-use-helper: non-system absolute dylib install name(s) in $bin: $bad_dylibs" >&2
    return 1
  fi
}

verify() {
  local app="$1" want_team="$2"
  [[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null)" == "$BUNDLE_ID" ]] \
    && verify_arch_slices "$app/Contents/MacOS/$NAME" 2>/dev/null \
    && verify_arch_slices "$app/Contents/Resources/cua-driver/cua-driver" 2>/dev/null \
    && [[ -z "$(list_toolchain_rpaths "$app/Contents/Resources/cua-driver/cua-driver")" ]] \
    && [[ -z "$(list_toolchain_rpaths "$app/Contents/Resources/cua-driver/cua-cursor-theme")" ]] \
    && [[ -z "$(list_non_system_dylibs "$app/Contents/Resources/cua-driver/cua-driver")" ]] \
    && [[ -z "$(list_non_system_dylibs "$app/Contents/Resources/cua-driver/cua-cursor-theme")" ]] \
    && codesign --verify --strict --deep "$app" 2>/dev/null \
    && [[ "$(env -i "$app/Contents/Resources/cua-driver/cua-driver" --version 2>/dev/null)" == "cua-driver $VERSION" ]] \
    || return 1
  if [[ -n "$want_team" ]]; then
    local got_team
    got_team="$(codesign -dvvv "$app" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
    [[ "$got_team" == "$want_team" ]] || return 1
  fi
}

if [[ -d "$FINAL" ]] && verify "$FINAL" "$SIGN_TEAM"; then
  echo "$FINAL"
  exit 0
fi

# Cache miss: this run signs, so prove it can before the compile (a cached build above needed no key).
if [[ -n "$SIGN_TEAM" ]]; then
  ensure_signing_works
  if [[ -z "$SIGN_TEAM" ]]; then
    SIGN_KEY="adhoc"
    HASH="$(compute_hash "$SIGN_KEY")"
    FINAL="$CACHE/$HASH/$NAME.app"
    if [[ -d "$FINAL" ]] && verify "$FINAL" ""; then
      echo "$FINAL"
      exit 0
    fi
  fi
fi

echo "==> building $NAME ($BUNDLE_ID, arch $ARCH, input $HASH, signing ${SIGN_TEAM:-ad-hoc})" >&2
STAGE="$CACHE/$HASH.part"
rm -rf "$STAGE" "${CACHE:?}/${HASH:?}"
APP="$STAGE/$NAME.app"
C="$APP/Contents"
mkdir -p "$C/MacOS" "$C/Resources/cua-driver" "$C/Resources/notices" "$STAGE/work"

# Driver: stage universal or thinned target-arch binaries and strip embedded toolchain LC_RPATHs
# before inside-out signing.
stage_driver_binary "$DRIVER_DIR/cua-driver" "$C/Resources/cua-driver/cua-driver"
stage_cursor_theme_binary "$DRIVER_DIR/cua-cursor-theme" "$C/Resources/cua-driver/cua-cursor-theme"
strip_toolchain_rpaths "$C/Resources/cua-driver/cua-driver" "$STAGE/work"
strip_toolchain_rpaths "$C/Resources/cua-driver/cua-cursor-theme" "$STAGE/work"
cp "$DRIVER_DIR/LICENSE" "$C/Resources/notices/cua-driver-LICENSE"
cp "$DRIVER_DIR/THIRD_PARTY_NOTICES.md" "$C/Resources/notices/cua-driver-THIRD_PARTY_NOTICES.md"

# Launcher and service: compile universal or target-arch executable.
if [[ "$ARCH" == "universal" ]]; then
  for slice in arm64 x86_64; do
    xcrun swiftc -O -target "$slice-apple-macos13.0" -lbsm -o "$STAGE/work/helper-$slice" "${sources[@]}"
  done
  lipo -create -output "$C/MacOS/$NAME" "$STAGE/work/helper-arm64" "$STAGE/work/helper-x86_64"
else
  xcrun swiftc -O -target "$ARCH-apple-macos13.0" -lbsm -o "$C/MacOS/$NAME" "${sources[@]}"
fi

write_info_plist() {
  local allow_any="$1"
  sed -e "s|@APP_NAME@|$NAME|g" -e "s|@BUNDLE_ID@|$BUNDLE_ID|g" -e "s|@VERSION@|$VERSION|g" \
    -e "s|@ALLOW_ANY_PARENT@|$allow_any|g" "$SRC/Info.plist" > "$C/Info.plist"
  plutil -lint "$C/Info.plist" >/dev/null
}

# Info.plist: dev or ad-hoc serves any parent of this user; release Developer ID helpers enforce
# Team ID parent verification.
if [[ "$CHANNEL" == "dev" || -z "$SIGN_TEAM" ]]; then
  write_info_plist "<true/>"
else
  write_info_plist "<false/>"
fi

# App icon: generate .icns via sips + iconutil.
ICONSET="$STAGE/work/AppIcon.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$SRC/icon-1024.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$SRC/icon-1024.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$C/Resources/AppIcon.icns"
rm -rf "$STAGE/work"

sign_adhoc() {
  echo "WARNING: $NAME is signed ad-hoc; a new build of it loses its Accessibility and Screen Recording grants (remove the old rows in System Settings, then allow the new one)." >&2
  for bin in cua-driver cua-cursor-theme; do
    codesign --force --options runtime --sign - "$C/Resources/cua-driver/$bin"
  done
  codesign --force --options runtime --sign - --entitlements "$SRC/entitlements.plist" "$APP"
}

sign_developer_id() {
  local req
  req="=designated => identifier \"$BUNDLE_ID\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$SIGN_TEAM\""
  for bin in cua-driver cua-cursor-theme; do
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$C/Resources/cua-driver/$bin"
  done
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" --entitlements "$SRC/entitlements.plist" --requirements "$req" "$APP"
}

# Sign inside-out: driver binaries first, then the helper app bundle with entitlements.
if [[ -n "$SIGN_TEAM" ]]; then
  if ! sign_developer_id; then
    if [[ $SIGN_AUTO == 1 && "$CHANNEL" == "dev" ]]; then
      echo "WARNING: Developer ID keychain signing unavailable for $NAME; falling back cleanly to ad-hoc signing." >&2
      SIGN_TEAM=""
      SIGN_IDENTITY="-"
      SIGN_KEY="adhoc"
      HASH="$(compute_hash "$SIGN_KEY")"
      FINAL="$CACHE/$HASH/$NAME.app"
      write_info_plist "<true/>"
      sign_adhoc
    else
      echo "build-computer-use-helper: Developer ID signing failed" >&2
      rm -rf "$STAGE"
      exit 1
    fi
  fi
else
  sign_adhoc
fi

verify "$APP" "$SIGN_TEAM" || { echo "build-computer-use-helper: the built helper does not verify" >&2; rm -rf "$STAGE"; exit 1; }

mkdir -p "$CACHE/$HASH"
rm -rf "$FINAL"
mv "$APP" "$FINAL"
rm -rf "$STAGE"
# Keep the two newest builds per channel.
# shellcheck disable=SC2010 # ls -t gives the age order; the entries are this script's hex hash folders
ls -1dt "$CACHE"/*/ 2>/dev/null | grep -v '\.part/$' | tail -n +3 | while IFS= read -r old; do rm -rf "$old"; done
echo "$FINAL"
