#!/usr/bin/env bash
# Checks that App Store Connect can symbolicate an .xcarchive, before it is exported and uploaded.
#
#   apps/mobile-ios/scripts/check-archive-symbols.sh <path to .xcarchive>
#
# Fails when:
# - a binary in the app has no dSYM with its UUID (App Store Connect: "The archive did not include a dSYM for ..."),
# - GoatClientCoreFFI.framework is embedded: an older xcframework, whose placeholder binary never has a dSYM,
# - the app was linked without the Rust core.
# Warns when the app's dSYM has the Rust function names but no lines. dsymutil reads them from the target/ folder of the Mac
# that built the core, so an archive made on another Mac has the names only.
set -euo pipefail

die() { echo "check-archive-symbols: $*" >&2; exit 1; }

case "${1:-}" in
  -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
  "") die "usage: check-archive-symbols.sh <path to .xcarchive>" ;;
esac
archive="${1%/}"
[ -d "$archive" ] || die "no archive at $archive"

app=""
for candidate in "$archive"/Products/Applications/*.app; do
  [ -d "$candidate" ] || continue
  [ -z "$app" ] || die "more than one app in $archive"
  app="$candidate"
done
[ -n "$app" ] || die "no app in $archive/Products/Applications"

uuids() { xcrun dwarfdump --uuid "$1" 2>/dev/null | awk '$1 == "UUID:" {print $2}'; }

[ -z "$(find "$app" -name 'GoatClientCoreFFI.framework' -type d)" ] ||
  die "GoatClientCoreFFI.framework is embedded in the app: build the Rust core again (native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios) and sync it"

# <uuid> <binary in the dSYM>, one line per architecture.
symbols=""
while IFS= read -r binary; do
  for uuid in $(uuids "$binary"); do symbols+="$uuid $binary"$'\n'; done
done < <(find "$archive/dSYMs" -path '*.dSYM/Contents/Resources/DWARF/*' -type f 2>/dev/null)

missing=0 count=0
while IFS= read -r binary; do
  count=$((count + 1))
  binary_uuids="$(uuids "$binary")"
  [ -n "$binary_uuids" ] || { echo "no UUID: ${binary#"$app"/}" >&2; missing=1; continue; }
  for uuid in $binary_uuids; do
    grep -q "^$uuid " <<<"$symbols" || { echo "no dSYM: ${binary#"$app"/} ($uuid)" >&2; missing=1; }
  done
done < <(find "$app" -type f -exec file --mime-type {} + | sed -n -e 's/ (for architecture [^)]*)//' -e 's/: *application\/x-mach-binary.*//p' | sort -u)
[ "$count" -gt 0 ] || die "no binary found in $app"
[ "$missing" -eq 0 ] || die "the archive lacks dSYMs"

name="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")"
main_uuid="$(uuids "$app/$name" | head -1)"
main_symbols="$(awk -v uuid="$main_uuid" '$1 == uuid {sub(/^[^ ]+ /, ""); print; exit}' <<<"$symbols")"
# Captured before they are searched: with pipefail a grep that exits early fails the pipe.
names="$(xcrun nm "$main_symbols" 2>/dev/null || true)"
grep -q ' _uniffi_goat2_client_ffi_' <<<"$names" || die "$name was linked without the Rust core (Vendor/ is missing): the app cannot reach a computer"
rust_lines="$(xcrun dwarfdump --debug-line "$main_symbols" 2>/dev/null | grep -c 'goat2-client-ffi' || true)"
if [ "$rust_lines" -eq 0 ]; then
  echo "check-archive-symbols: warning: $name's dSYM names Rust functions but no lines. Archive on the Mac that built the Rust core for lines." >&2
fi
echo "check-archive-symbols: ok ($count binaries, each with its dSYM)"
