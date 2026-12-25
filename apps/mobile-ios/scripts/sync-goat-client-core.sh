#!/usr/bin/env bash
# Syncs the freshly built iOS UniFFI artifacts from native/goat-pen-rs/ios/Vendor/
# into apps/mobile-ios/Vendor/ so XcodeGen and SwiftPM (apps/mobile-ios/Package.swift:6-7) never
# compile against a stale xcframework or mismatched GoatClientCore.swift binding.
#
#   apps/mobile-ios/scripts/sync-goat-client-core.sh [--check] [--source DIR] [--dest DIR]
#
# --check   Verify that apps/mobile-ios/Vendor/ matches source cleanly without modifying files.
# --source  Override source Vendor dir (default: native/goat-pen-rs/ios/Vendor).
# --dest    Override destination Vendor dir (default: apps/mobile-ios/Vendor; must end in /Vendor).
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
ios_dir="$(cd "$script_dir/.." && pwd)"
repo_root="$(cd "$ios_dir/../.." && pwd)"

src_dir="$repo_root/native/goat-pen-rs/ios/Vendor"
dest_dir="$ios_dir/Vendor"
check_only=0

die() { echo "sync-goat-client-core: $*" >&2; exit 1; }

strip_trailing_slashes() {
  local p="$1"
  while [ "${#p}" -gt 1 ] && [ "${p%/}" != "$p" ]; do
    p="${p%/}"
  done
  printf '%s' "$p"
}

canonical_dir_if_exists() {
  local p="$1"
  if [ -d "$p" ]; then
    (cd "$p" && pwd -P)
  else
    local parent
    parent="$(dirname "$p")"
    if [ -d "$parent" ]; then
      printf '%s/%s' "$(cd "$parent" && pwd -P)" "$(basename "$p")"
    else
      printf '%s' "$p"
    fi
  fi
}

while [ $# -gt 0 ]; do
  case "$1" in
    --check) check_only=1; shift ;;
    --source)
      [ $# -ge 2 ] || die "--source requires a directory path"
      src_dir="$2"; shift 2 ;;
    --dest)
      [ $# -ge 2 ] || die "--dest requires a directory path"
      dest_dir="$2"; shift 2 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

src_dir="$(strip_trailing_slashes "$src_dir")"
dest_dir="$(strip_trailing_slashes "$dest_dir")"

# Safety: refuse empty, root, or unexpected destination paths before touching anything.
case "$dest_dir" in
  ""|"/"|".") die "refusing unsafe --dest path: '$dest_dir'" ;;
  */Vendor) ;;
  *) die "refusing --dest '$dest_dir': destination path must end in /Vendor" ;;
esac

[ -d "$src_dir" ] || die "missing --source directory: $src_dir"

canon_src="$(canonical_dir_if_exists "$src_dir")"
canon_dest="$(canonical_dir_if_exists "$dest_dir")"
if [ "$canon_src" = "$canon_dest" ]; then
  die "refusing sync: --source and --dest resolve to the same directory ($canon_src)"
fi

src_xcf="$src_dir/GoatClientCoreFFI.xcframework"
src_swift="$src_dir/GoatClientCore.swift"

[ -d "$src_xcf" ] || die "missing xcframework: $src_xcf (run native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios first)"
[ -s "$src_xcf/Info.plist" ] || die "incomplete xcframework (missing Info.plist): $src_xcf"
[ -s "$src_swift" ] || die "missing or empty Swift bindings: $src_swift"

# An iOS slice is a static library. A static framework makes Xcode put a placeholder binary without a dSYM into the app.
for old_slice in "$src_xcf"/ios-*/GoatClientCoreFFI.framework; do
  [ ! -d "$old_slice" ] || die "xcframework has a framework slice for iOS: build it again with native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios"
done
# The iOS libraries and the macOS framework that swift test links (the trailing slash traverses a symlinked xcframework).
slice_count="$(find "$src_xcf/" -maxdepth 2 \( -name 'libGoatClientCoreFFI.a' -type f -o -name 'GoatClientCoreFFI.framework' -type d \) | wc -l | tr -d ' ')"
[ "$slice_count" -ge 1 ] || die "xcframework has no GoatClientCoreFFI slices: $src_xcf"

dest_xcf="$dest_dir/GoatClientCoreFFI.xcframework"
dest_swift_dir="$dest_dir/GoatClientCore"
dest_swift="$dest_swift_dir/GoatClientCore.swift"

if [ "$check_only" -eq 1 ]; then
  [ -d "$dest_xcf" ] || die "check failed: missing $dest_xcf"
  [ -s "$dest_swift" ] || die "check failed: missing $dest_swift"
  # SwiftPM scans the entire Vendor/GoatClientCore/ directory; reject any stray files.
  stray_files="$(find "$dest_swift_dir" -mindepth 1 ! -name 'GoatClientCore.swift' -print)"
  if [ -n "$stray_files" ]; then
    die "check failed: unexpected stray file(s) in $dest_swift_dir: $stray_files"
  fi
  diff -r "$src_xcf/" "$dest_xcf/" >/dev/null || die "check failed: $dest_xcf differs from $src_xcf"
  cmp -s "$src_swift" "$dest_swift" || die "check failed: $dest_swift differs from $src_swift"
  echo "sync-goat-client-core: ok (in sync, $slice_count slice(s))"
  exit 0
fi

mkdir -p "$dest_dir"
stage_dir="$dest_dir/.sync-goat-client-core.$$"
backup_dir="$dest_dir/.sync-goat-client-core-backup.$$"
swapped=0
swap_started=0
had_backup_xcf=0
had_backup_swift=0
cleanup() {
  if [ "$swapped" -eq 0 ] && [ -d "$backup_dir" ]; then
    if [ "$swap_started" -eq 1 ]; then
      # Remove any partially placed destination artifacts before restoring backups so a
      # mid-swap failure never leaves a split-brain xcframework + GoatClientCore.swift pair.
      rm -rf "$dest_xcf" "$dest_swift_dir" || true
    fi
    if [ "$had_backup_xcf" -eq 1 ] && [ ! -e "$dest_xcf" ] && [ ! -L "$dest_xcf" ]; then
      mv "$backup_dir/GoatClientCoreFFI.xcframework" "$dest_xcf" || true
    fi
    if [ "$had_backup_swift" -eq 1 ] && [ ! -e "$dest_swift_dir" ] && [ ! -L "$dest_swift_dir" ]; then
      mv "$backup_dir/GoatClientCore" "$dest_swift_dir" || true
    fi
  fi
  rm -rf "$stage_dir" "$backup_dir"
}
trap cleanup EXIT

rm -rf "$stage_dir" "$backup_dir"
mkdir -p "$stage_dir/GoatClientCoreFFI.xcframework" "$stage_dir/GoatClientCore"
# Copy contents via `/.` so a top-level symlinked xcframework dir is dereferenced while
# internal Apple framework symlinks (e.g. Versions/Current) are preserved intact.
cp -R "$src_xcf/." "$stage_dir/GoatClientCoreFFI.xcframework/"
cp "$src_swift" "$stage_dir/GoatClientCore/GoatClientCore.swift"

# Swap staged copies cleanly into apps/mobile-ios/Vendor/ without leaving extra files inside
# GoatClientCore/ (SwiftPM scans that directory as the GoatClientCore target).
mkdir -p "$backup_dir"
if [ -e "$dest_xcf" ] || [ -L "$dest_xcf" ]; then
  mv "$dest_xcf" "$backup_dir/GoatClientCoreFFI.xcframework"
  had_backup_xcf=1
fi
if [ -e "$dest_swift_dir" ] || [ -L "$dest_swift_dir" ]; then
  mv "$dest_swift_dir" "$backup_dir/GoatClientCore"
  had_backup_swift=1
fi

swap_started=1
mv "$stage_dir/GoatClientCoreFFI.xcframework" "$dest_xcf"
mv "$stage_dir/GoatClientCore" "$dest_swift_dir"
swapped=1

cmp -s "$src_swift" "$dest_swift" || die "verification failed after copy: $dest_swift"
[ -s "$dest_xcf/Info.plist" ] || die "verification failed after copy: $dest_xcf/Info.plist"

echo "sync-goat-client-core: synced $slice_count slice(s) + GoatClientCore.swift -> $dest_dir"
