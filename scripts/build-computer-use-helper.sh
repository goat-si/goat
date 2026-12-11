#!/usr/bin/env bash
# Build and sign "GOAT 2 Computer Use", the macOS helper that owns computer use's TCC identity and
# runs the pinned cua-driver as its direct child (apps/desktop/native/computer-use-helper/main.swift).
# Produces Contents/MacOS/<name>, Contents/Resources/cua-driver/{cua-driver,cua-cursor-theme}, and
# Contents/Resources/notices, supports universal or target-arch (arm64|x86_64) builds for macOS 13+,
# signs inside-out (driver binaries, then the helper with entitlements), and verifies with
# codesign --verify --strict --deep.
#
#   scripts/build-computer-use-helper.sh [--channel dev|nightly|stable] [--arch arm64|x86_64|universal]
#       [--sign-identity <name or SHA-1> | --ad-hoc] [--cua-driver <path>] [--dry-run]
#
# Prints the built helper's path; stdout carries nothing else. Maintainer guide:
# docs/operations/computer-use-dev.md.
#
# Signing identity (scripts/lib/mac-sign-identity.sh). --sign-identity (alias --identity),
# GOAT2_CUA_SIGN_IDENTITY or GOAT2_MAC_SIGN_IDENTITY name one; "auto" (the default) picks:
# - Dev: the login keychain's Developer ID Application identity, else its Apple Development identity, of
#   any team. The designated requirement is anchored to that certificate's team and the Dev bundle id, so
#   macOS privacy settings keep one "GOAT 2 Computer Use (Dev)" entry across rebuilds and cua-driver swaps,
#   and goat2-host accepts it when GOAT 2 (Dev) is signed by the same team. Ad-hoc only with --ad-hoc or
#   when the keychain has no usable identity, with a one-line note on why that re-prompts every rebuild.
# - Nightly and Stable: only the Developer ID Application identity of the team goat2-host pins for release
#   bundles (GOAT_DEVELOPER_ID_TEAM in crates/goat2-host-cua/src/cua/permissions/signature.rs); never ad-hoc.
# A build that signs first proves this session can (scripts/release/mac-runner-preflight.sh --signing:
# keychain unlocked, one real codesign; SSH sessions cannot use the login keychain). Dev "auto" then falls
# back to ad-hoc; Nightly, Stable and an explicitly named identity stop with an error.
#
# --cua-driver <path> (or GOAT2_LOCAL_CUA_DRIVER), Dev only: stage a locally built cua-driver instead of the
# pinned release. It must be a Mach-O executable with the target arch whose --version prints
# "cua-driver <version>". cua-cursor-theme, LICENSE and THIRD_PARTY_NOTICES.md come from its folder when all
# three are there, else from the pinned release. With a local driver the arch defaults to this Mac's.
# --dry-run prints the resolved plan as key=value lines and stops before the signing check, the driver
# fetch and the compile.
# Cached by the hash of everything it is built from (arch, driver bytes and signing identity included) in
# ~/.cache/goat2/computer-use-helper/<channel>/<hash>/.
set -euo pipefail

usage() {
  echo "Usage: scripts/build-computer-use-helper.sh [--channel dev|nightly|stable] [--arch arm64|x86_64|universal] [--sign-identity <name or SHA-1> | --ad-hoc] [--cua-driver <path>] [--dry-run]"
}
die() { echo "build-computer-use-helper: $1" >&2; exit "${2:-1}"; }

CHANNEL=dev
ARCH="${GOAT2_HELPER_ARCH:-}"
SIGN_EXPLICIT="${GOAT2_CUA_SIGN_IDENTITY:-${GOAT2_MAC_SIGN_IDENTITY:-}}"
SIGN_FLAG=""
LOCAL_DRIVER="${GOAT2_LOCAL_CUA_DRIVER:-}"
DRY_RUN=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --channel) CHANNEL="${2:-}"; shift 2 ;;
    --arch) ARCH="${2:-}"; [[ -n "$ARCH" ]] || die "--arch needs a value" 2; shift 2 ;;
    --identity|--sign-identity)
      [[ -n "${2:-}" ]] || die "$1 needs an identity name, SHA-1, 'auto', or '-'" 2
      [[ -z "$SIGN_FLAG" || "$SIGN_FLAG" == identity ]] || die "--ad-hoc and $1 cannot be combined" 2
      SIGN_FLAG=identity; SIGN_EXPLICIT="$2"; shift 2 ;;
    --ad-hoc)
      [[ -z "$SIGN_FLAG" || "$SIGN_FLAG" == ad-hoc ]] || die "--ad-hoc and --sign-identity cannot be combined" 2
      SIGN_FLAG=ad-hoc; SIGN_EXPLICIT="-"; shift ;;
    --cua-driver) LOCAL_DRIVER="${2:-}"; [[ -n "$LOCAL_DRIVER" ]] || die "--cua-driver needs a path" 2; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown argument $1" 2 ;;
  esac
done

[[ "$(uname -s)" == Darwin ]] || die "the helper builds on macOS only"
case "$CHANNEL" in
  dev) NAME="GOAT 2 Computer Use (Dev)"; BUNDLE_ID="si.goat.goat2.dev.computer-use" ;;
  nightly) NAME="GOAT 2 Computer Use (Nightly)"; BUNDLE_ID="si.goat.goat2.nightly.computer-use" ;;
  stable) NAME="GOAT 2 Computer Use"; BUNDLE_ID="si.goat.goat2.computer-use" ;;
  *) die "unknown channel $CHANNEL (expected dev, nightly, or stable)" 2 ;;
esac
[[ -z "$LOCAL_DRIVER" || "$CHANNEL" == dev ]] || die "--cua-driver / GOAT2_LOCAL_CUA_DRIVER is for Dev builds only" 2
if [[ -z "$ARCH" ]]; then
  ARCH=universal
  if [[ -n "$LOCAL_DRIVER" ]]; then
    case "$(uname -m)" in
      arm64) ARCH=arm64 ;;
      x86_64) ARCH=x86_64 ;;
    esac
  fi
fi
case "$ARCH" in
  arm64|x86_64|universal) ;;
  *) die "unknown arch $ARCH (expected arm64, x86_64, or universal)" 2 ;;
esac

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$REPO/apps/desktop/native/computer-use-helper"
# shellcheck source-path=SCRIPTDIR source=lib/mac-sign-identity.sh
source "$REPO/scripts/lib/mac-sign-identity.sh"

RELEASE_TEAM=""
if [[ "$CHANNEL" != dev ]]; then
  RELEASE_TEAM="$(goat_mac_release_team "$REPO")" \
    || die "cannot read the release team (GOAT_DEVELOPER_ID_TEAM) from crates/goat2-host-cua/src/cua/permissions/signature.rs"
fi

# Signing identity. SIGN_SHA1 empty means ad-hoc. SIGN_SOURCE: ad-hoc-flag, explicit, auto or none-found.
SIGN_SHA1=""
SIGN_NAME=""
SIGN_KIND=""
SIGN_SOURCE=""
if [[ "$SIGN_EXPLICIT" == "-" ]]; then
  [[ "$CHANNEL" == dev ]] || die "channel $CHANNEL requires a Developer ID signature; --ad-hoc is dev-only"
  SIGN_SOURCE=ad-hoc-flag
else
  IDENTITIES="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  if [[ -n "$SIGN_EXPLICIT" && "$SIGN_EXPLICIT" != auto ]]; then
    goat_mac_sign_match "$IDENTITIES" "$SIGN_EXPLICIT" \
      || die "requested signing identity '$SIGN_EXPLICIT' was not found among valid codesigning identities in the keychain (security find-identity -v -p codesigning)"
    SIGN_SOURCE=explicit
    if [[ "$CHANNEL" != dev ]]; then
      [[ "$GOAT_SIGN_KIND" == developer-id && "$GOAT_SIGN_NAME" == *" ($RELEASE_TEAM)" ]] \
        || die "channel $CHANNEL needs the Developer ID Application identity of team $RELEASE_TEAM, not '$GOAT_SIGN_NAME'"
    fi
  elif [[ "$CHANNEL" == dev ]]; then
    if goat_mac_sign_pick_dev "$IDENTITIES"; then
      SIGN_SOURCE=auto
      if [[ "$GOAT_SIGN_CHOICES" -gt 1 ]]; then
        echo "note: $GOAT_SIGN_CHOICES $GOAT_SIGN_KIND identities in the keychain; using '$GOAT_SIGN_NAME' (first by name). Pin another with GOAT2_CUA_SIGN_IDENTITY=<name or SHA-1>." >&2
      fi
    else
      SIGN_SOURCE=none-found
    fi
  else
    goat_mac_sign_pick_release "$IDENTITIES" "$RELEASE_TEAM" \
      || die "channel $CHANNEL requires a Developer ID Application identity for team $RELEASE_TEAM"
    SIGN_SOURCE=auto
  fi
  SIGN_SHA1="$GOAT_SIGN_SHA1"
  SIGN_NAME="$GOAT_SIGN_NAME"
  SIGN_KIND="$GOAT_SIGN_KIND"
fi
# The team a Developer ID name carries in parentheses; an Apple Development name carries a personal ID
# there, so its team is read from the first signature this build makes (TeamIdentifier).
SIGN_TEAM_HINT=""
if [[ "$SIGN_KIND" == developer-id && "$SIGN_NAME" =~ \(([A-Z0-9]{10})\)$ ]]; then
  SIGN_TEAM_HINT="${BASH_REMATCH[1]}"
fi

# requirement_for <team>: the designated requirement this channel's team-signed helper carries.
requirement_for() {
  if [[ "$CHANNEL" == dev ]]; then
    goat_mac_dev_requirement "$BUNDLE_ID" "$1"
  else
    goat_mac_release_requirement "$BUNDLE_ID" "$1"
  fi
}

# Developer ID signing needs the login keychain, which SSH sessions cannot use: prove it with one real
# codesign (mac-runner-preflight.sh --signing, on stderr: stdout carries only the helper's path) before
# compiling. Dev with "auto" falls back to ad-hoc here; nightly, stable and explicit identities stop.
ensure_signing_works() {
  [[ -n "$SIGN_SHA1" ]] || return 0
  local args=(--signing --identity "$SIGN_SHA1")
  if [[ "$CHANNEL" == dev ]]; then
    args+=(--any-team)
  else
    args+=(--team "$RELEASE_TEAM")
  fi
  if bash "$REPO/scripts/release/mac-runner-preflight.sh" "${args[@]}" >&2; then
    return 0
  fi
  if [[ "$SIGN_SOURCE" == auto && "$CHANNEL" == dev ]]; then
    echo "WARNING: signing with '$SIGN_NAME' does not work in this session (see FAIL above); falling back cleanly to ad-hoc signing for $NAME (dev only)." >&2
    SIGN_SHA1=""
    SIGN_SOURCE=none-found
    return 0
  fi
  echo "build-computer-use-helper: channel $CHANNEL needs signing with '$SIGN_NAME', and this session cannot sign (see FAIL above). SSH sessions cannot use the login keychain: run the build from the logged-in GUI session on this Mac (e.g. a GOAT 2 thread there) or log in at its console." >&2
  exit 1
}

if [[ -n "${GOAT2_HELPER_SIGNING_CHECK_ONLY:-}" ]]; then
  # Test hook (scripts/test-dev-app-signing-preflight.sh): resolve and prove the signing mode, then stop
  # before the driver fetch, the compile and the cache.
  ensure_signing_works
  if [[ -n "$SIGN_SHA1" ]]; then
    echo "signing: $SIGN_KIND ${SIGN_TEAM_HINT:-team-from-certificate} $SIGN_SHA1"
  else
    echo "signing: ad-hoc"
  fi
  exit 0
fi

verify_arch_slices() {
  local bin="$1"
  if [[ "$ARCH" == "universal" ]]; then
    lipo "$bin" -verify_arch arm64 && lipo "$bin" -verify_arch x86_64
  else
    lipo "$bin" -verify_arch "$ARCH"
  fi
}

# Driver: the pinned release, or a locally built one (--cua-driver) checked before anything is built.
PINNED_VERSION="$(sed -n 's/^pub const DRIVER_VERSION: \&str = "\(.*\)";$/\1/p' "$REPO/crates/goat2-host-cua/src/cua/pin.rs")"
[[ -n "$PINNED_VERSION" ]] || die "cannot read DRIVER_VERSION from crates/goat2-host-cua/src/cua/pin.rs"
VERSION="$PINNED_VERSION"
DRIVER_SOURCE=pinned
if [[ -n "$LOCAL_DRIVER" ]]; then
  DRIVER_SOURCE=local
  [[ -f "$LOCAL_DRIVER" && -x "$LOCAL_DRIVER" ]] || die "--cua-driver $LOCAL_DRIVER is not an executable file"
  LOCAL_DRIVER="$(realpath "$LOCAL_DRIVER")"
  file -b "$LOCAL_DRIVER" 2>/dev/null | grep -q 'Mach-O' || die "--cua-driver $LOCAL_DRIVER is not a Mach-O executable"
  verify_arch_slices "$LOCAL_DRIVER" >/dev/null 2>&1 \
    || die "--cua-driver $LOCAL_DRIVER lacks the $ARCH slice(s) (lipo -archs: $(lipo -archs "$LOCAL_DRIVER" 2>/dev/null || echo unknown)); pass --arch"
  local_version="$(env -i "$LOCAL_DRIVER" --version 2>/dev/null || true)"
  [[ "$local_version" =~ ^cua-driver\ ([0-9A-Za-z][0-9A-Za-z.+_-]*)$ ]] \
    || die "--cua-driver $LOCAL_DRIVER printed '${local_version:0:80}' for --version, expected 'cua-driver <version>'"
  VERSION="${BASH_REMATCH[1]}"
  if [[ "$VERSION" != "$PINNED_VERSION" ]]; then
    echo "note: local cua-driver $VERSION is not the pinned $PINNED_VERSION: the helper and scripts/bench-cua-dev.ts run it, but a team-signed GOAT 2 (Dev) refuses a helper whose driver is not the pinned version." >&2
  fi
fi

if [[ $DRY_RUN == 1 ]]; then
  if [[ -n "$SIGN_SHA1" ]]; then
    plan_requirement="$(requirement_for "${SIGN_TEAM_HINT:-<team of the certificate>}")"
  else
    plan_requirement="cdhash (ad-hoc: changes with every build)"
  fi
  printf '%s\n' "channel=$CHANNEL" "name=$NAME" "bundle_id=$BUNDLE_ID" "arch=$ARCH" \
    "signing=$([[ -n "$SIGN_SHA1" ]] && echo identity || echo ad-hoc)" "identity_source=$SIGN_SOURCE" \
    "identity_sha1=$SIGN_SHA1" "identity_name=$SIGN_NAME" "identity_kind=$SIGN_KIND" \
    "team=${SIGN_TEAM_HINT:-$([[ -n "$SIGN_SHA1" ]] && echo from-certificate)}" \
    "designated_requirement=$plan_requirement" "driver_source=$DRIVER_SOURCE" "driver_path=$LOCAL_DRIVER" \
    "driver_version=$VERSION" "pinned_driver_version=$PINNED_VERSION" "signing_check=skipped (dry run)"
  [[ -n "$SIGN_SHA1" ]] || goat_mac_adhoc_note "$NAME"
  exit 0
fi
[[ -n "$SIGN_SHA1" || "$CHANNEL" != dev ]] || goat_mac_adhoc_note "$NAME"

# Driver release files: the pinned release, or the local driver's folder when it has all of them.
DRIVER_BIN="$LOCAL_DRIVER"
EXTRAS_DIR=""
if [[ -n "$LOCAL_DRIVER" ]]; then
  local_dir="$(dirname "$LOCAL_DRIVER")"
  if [[ -f "$local_dir/cua-cursor-theme" && -f "$local_dir/LICENSE" && -f "$local_dir/THIRD_PARTY_NOTICES.md" ]]; then
    EXTRAS_DIR="$local_dir"
  fi
fi
if [[ -z "$EXTRAS_DIR" ]]; then
  PINNED_BIN="$("$REPO/scripts/fetch-cua-driver.sh")" || die "the pinned cua-driver could not be fetched and proved"
  EXTRAS_DIR="$(dirname "$PINNED_BIN")"
  [[ -n "$DRIVER_BIN" ]] || DRIVER_BIN="$PINNED_BIN"
fi
for f in cua-cursor-theme LICENSE THIRD_PARTY_NOTICES.md; do
  [[ -f "$EXTRAS_DIR/$f" ]] || die "the driver release lacks $f"
done
[[ -f "$DRIVER_BIN" ]] || die "the driver release lacks cua-driver"

sources=()
while IFS= read -r f; do sources+=("$f"); done < <(find "$SRC" -maxdepth 1 -name '*.swift' | LC_ALL=C sort)
inputs=("$0" "$REPO/scripts/lib/mac-sign-identity.sh" "${sources[@]}" "$SRC/Info.plist" "$SRC/entitlements.plist" \
  "$SRC/icon-1024.png" "$DRIVER_BIN" "$EXTRAS_DIR/cua-cursor-theme" "$EXTRAS_DIR/LICENSE" "$EXTRAS_DIR/THIRD_PARTY_NOTICES.md")
for f in "${inputs[@]}"; do
  [[ -f "$f" ]] || die "missing input $f"
done

compute_hash() {
  local sign_key="$1"
  {
    echo "channel=$CHANNEL arch=$ARCH name=$NAME id=$BUNDLE_ID version=$VERSION driver=$DRIVER_SOURCE sign=$sign_key"
    shasum -a 256 "${inputs[@]}" | awk '{print $1}'
  } | shasum -a 256 | cut -c1-24
}

HASH="$(compute_hash "${SIGN_SHA1:-adhoc}")"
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
[[ $locked == 1 ]] || die "another build holds $LOCK"
trap 'rmdir "$LOCK" 2>/dev/null || true' EXIT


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

# verify_failed <label> <reason>: names the verify check that failed, on stderr (stdout carries only the helper's
# path). Returns 1.
verify_failed() {
  echo "build-computer-use-helper: $1 does not verify: $2" >&2
  return 1
}

# verify <app> <label>: bundle id, arch slices, clean rpaths, a strict deep seal, the expected driver, and the
# signature this run asked for: ad-hoc, or a team whose designated requirement (embedded and checked with -R=)
# is the one macOS privacy settings and goat2-host key on. A failed check is named on stderr.
verify() {
  local app="$1" label="$2" drv="$1/Contents/Resources/cua-driver" bin team embedded want found
  found="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null || true)"
  [[ "$found" == "$BUNDLE_ID" ]] || { verify_failed "$label" "CFBundleIdentifier is '$found', want $BUNDLE_ID"; return; }
  for bin in "$app/Contents/MacOS/$NAME" "$drv/cua-driver"; do
    verify_arch_slices "$bin" 2>/dev/null || { verify_failed "$label" "${bin#"$app/"} lacks the $ARCH slice(s)"; return; }
  done
  for bin in cua-driver cua-cursor-theme; do
    [[ -z "$(list_toolchain_rpaths "$drv/$bin")" ]] || { verify_failed "$label" "$bin keeps a toolchain LC_RPATH"; return; }
    [[ -z "$(list_non_system_dylibs "$drv/$bin")" ]] \
      || { verify_failed "$label" "$bin links a non-system absolute dylib"; return; }
  done
  codesign --verify --strict --deep "$app" 2>/dev/null \
    || { verify_failed "$label" "codesign --verify --strict --deep fails"; return; }
  found="$(env -i "$drv/cua-driver" --version 2>/dev/null || true)"
  [[ "$found" == "cua-driver $VERSION" ]] \
    || { verify_failed "$label" "cua-driver --version prints '${found:0:80}', want 'cua-driver $VERSION'"; return; }
  team="$(codesign -dvvv "$app" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
  if [[ -z "$SIGN_SHA1" ]]; then
    [[ "$team" == "not set" ]] || { verify_failed "$label" "ad-hoc build carries TeamIdentifier '$team'"; return; }
    return 0
  fi
  [[ "$team" =~ ^[A-Z0-9]{10}$ ]] || { verify_failed "$label" "TeamIdentifier '$team' is not a Team ID"; return; }
  [[ -z "$RELEASE_TEAM" || "$team" == "$RELEASE_TEAM" ]] \
    || { verify_failed "$label" "signed by team $team, channel $CHANNEL needs $RELEASE_TEAM"; return; }
  [[ -z "$SIGN_TEAM_HINT" || "$team" == "$SIGN_TEAM_HINT" ]] \
    || { verify_failed "$label" "signed by team $team, the identity '$SIGN_NAME' names $SIGN_TEAM_HINT"; return; }
  want="$(requirement_for "$team")"
  embedded="$(codesign -d -r- "$app" 2>&1 | sed -n 's/^designated => //p')"
  goat_mac_requirement_same "$embedded" "$want" \
    || { verify_failed "$label" "embedded designated requirement '$embedded' is not '$want'"; return; }
  codesign --verify --strict --deep "-R=$want" "$app" 2>/dev/null \
    || { verify_failed "$label" "codesign --verify -R= rejects '$want'"; return; }
}

if [[ -d "$FINAL" ]] && verify "$FINAL" "the cached helper $FINAL"; then
  echo "$FINAL"
  exit 0
fi

# Cache miss: this run signs, so prove it can before the compile (a cached build above needed no key).
if [[ -n "$SIGN_SHA1" ]]; then
  ensure_signing_works
  if [[ -z "$SIGN_SHA1" ]]; then
    goat_mac_adhoc_note "$NAME"
    HASH="$(compute_hash adhoc)"
    FINAL="$CACHE/$HASH/$NAME.app"
    if [[ -d "$FINAL" ]] && verify "$FINAL" "the cached helper $FINAL"; then
      echo "$FINAL"
      exit 0
    fi
  fi
fi

echo "==> building $NAME ($BUNDLE_ID, arch $ARCH, input $HASH, driver $DRIVER_SOURCE $VERSION, signing ${SIGN_NAME:-ad-hoc})" >&2
STAGE="$CACHE/$HASH.part"
rm -rf "$STAGE" "${CACHE:?}/${HASH:?}"
APP="$STAGE/$NAME.app"
C="$APP/Contents"
mkdir -p "$C/MacOS" "$C/Resources/cua-driver" "$C/Resources/notices" "$STAGE/work"

# Driver: stage universal or thinned target-arch binaries and strip embedded toolchain LC_RPATHs
# before inside-out signing.
stage_driver_binary "$DRIVER_BIN" "$C/Resources/cua-driver/cua-driver"
stage_cursor_theme_binary "$EXTRAS_DIR/cua-cursor-theme" "$C/Resources/cua-driver/cua-cursor-theme"
strip_toolchain_rpaths "$C/Resources/cua-driver/cua-driver" "$STAGE/work"
strip_toolchain_rpaths "$C/Resources/cua-driver/cua-cursor-theme" "$STAGE/work"
cp "$EXTRAS_DIR/LICENSE" "$C/Resources/notices/cua-driver-LICENSE"
cp "$EXTRAS_DIR/THIRD_PARTY_NOTICES.md" "$C/Resources/notices/cua-driver-THIRD_PARTY_NOTICES.md"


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
if [[ "$CHANNEL" == "dev" || -z "$SIGN_SHA1" ]]; then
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
  for bin in cua-driver cua-cursor-theme; do
    codesign --force --options runtime --sign - "$C/Resources/cua-driver/$bin"
  done
  codesign --force --options runtime --sign - --entitlements "$SRC/entitlements.plist" "$APP"
}

# Signs with SIGN_SHA1: the driver binaries first, then the team they got (TeamIdentifier) anchors the
# helper's designated requirement. Dev skips the timestamp server (offline rebuilds); release keeps it.
SIGNED_TEAM=""
sign_with_identity() {
  local stamp=(--timestamp) team
  [[ "$CHANNEL" == dev ]] && stamp=(--timestamp=none)
  for bin in cua-driver cua-cursor-theme; do
    codesign --force --options runtime "${stamp[@]}" --sign "$SIGN_SHA1" "$C/Resources/cua-driver/$bin" || return 1
  done
  team="$(codesign -dvvv "$C/Resources/cua-driver/cua-driver" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
  if [[ ! "$team" =~ ^[A-Z0-9]{10}$ ]]; then
    echo "build-computer-use-helper: the certificate '$SIGN_NAME' carries no Team ID (TeamIdentifier '$team')" >&2
    return 1
  fi
  if [[ -n "$RELEASE_TEAM" && "$team" != "$RELEASE_TEAM" ]]; then
    echo "build-computer-use-helper: '$SIGN_NAME' signs for team $team, channel $CHANNEL needs $RELEASE_TEAM" >&2
    return 1
  fi
  codesign --force --options runtime "${stamp[@]}" --sign "$SIGN_SHA1" --entitlements "$SRC/entitlements.plist" \
    --requirements "=designated => $(requirement_for "$team")" "$APP" || return 1
  SIGNED_TEAM="$team"
}

# Sign inside-out: driver binaries first, then the helper app bundle with entitlements.
if [[ -n "$SIGN_SHA1" ]]; then
  if ! sign_with_identity; then
    if [[ "$SIGN_SOURCE" == auto && "$CHANNEL" == dev ]]; then
      echo "WARNING: keychain signing with '$SIGN_NAME' failed for $NAME; falling back cleanly to ad-hoc signing." >&2
      goat_mac_adhoc_note "$NAME"
      SIGN_SHA1=""
      SIGN_TEAM_HINT=""
      HASH="$(compute_hash adhoc)"
      FINAL="$CACHE/$HASH/$NAME.app"
      write_info_plist "<true/>"
      sign_adhoc
    else
      echo "build-computer-use-helper: signing with '$SIGN_NAME' failed" >&2
      rm -rf "$STAGE"
      exit 1
    fi
  fi
else
  sign_adhoc
fi

verify "$APP" "the built helper" || { rm -rf "$STAGE"; exit 1; }
if [[ -n "$SIGNED_TEAM" && -n "$SIGN_SHA1" ]]; then
  echo "==> signed $NAME with '$SIGN_NAME' (team $SIGNED_TEAM); designated requirement: $(requirement_for "$SIGNED_TEAM")" >&2
fi

mkdir -p "$CACHE/$HASH"
rm -rf "$FINAL"
mv "$APP" "$FINAL"
rm -rf "$STAGE"
# Keep the two newest builds per channel.
# shellcheck disable=SC2010 # ls -t gives the age order; the entries are this script's hex hash folders
ls -1dt "$CACHE"/*/ 2>/dev/null | grep -v '\.part/$' | tail -n +3 | while IFS= read -r old; do rm -rf "$old"; done
echo "$FINAL"

