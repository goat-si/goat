#!/bin/sh
# Xcode script phase of GoatPenRs.podspec (before compile): a build that compiles goat-pen-rs needs the artifacts
# scripts/build-goat-pen-rs.sh ios made. Prebuild normally leaves the pod out without them (plugins/withGoatPenRs.cjs);
# this catches a pod install run on its own, or artifacts removed after prebuild.
#
#   check-ios-artifacts.sh <module dir>
set -eu
module_dir="${1:?usage: check-ios-artifacts.sh <module dir>}"
missing=""
for file in ios/Vendor/GoatClientCoreFFI.xcframework/Info.plist ios/Vendor/GoatClientCore.swift; do
  [ -f "$module_dir/$file" ] || missing="$missing $file"
done
if [ -n "$missing" ]; then
  echo "error: goat-pen-rs: missing$missing. Build them with apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh ios, or prebuild again (expo prebuild --clean) so goat-pen-rs is left out of this build." >&2
  exit 1
fi
