#!/usr/bin/env bash
# Builds the Rust client core the native iOS and Android apps link (crates/goat2-client-ffi, profile release-mobile) and
# proves it. Output stays in this module (git-ignored) and in the worktree's target/goat-pen-rs.
#
#   build-goat-pen-rs.sh ios              # ios/Vendor/GoatClientCoreFFI.xcframework (device + arm64 simulator)
#   build-goat-pen-rs.sh ios --with-macos # the same with an Apple silicon macOS slice, for swift test on a Mac
#   build-goat-pen-rs.sh macos            # target/goat-pen-rs/macos/Vendor: only the macOS slice and its Swift bindings
#   build-goat-pen-rs.sh check-macos      # macos, then swift test of a package that links it
#   build-goat-pen-rs.sh android          # android/src/main/jniLibs/<abi>/libgoat2_client_ffi.so, 16 KB pages
#   build-goat-pen-rs.sh check-host       # the iOS prelink on this Mac's own target, with a panic probe and the smoke test
#   build-goat-pen-rs.sh preflight ios|macos|android   # exit 0 when this machine can build it, 3 (and why) when not
#
# Exit 3 means a toolchain piece is missing (Rust target, Xcode, NDK): no artifact is written. Every other failure
# exits 1.
#
# iOS: one prelinked object per slice. "ld -r" with an exported-symbols list keeps only the UniFFI functions the
# generated header declares global; the bundled SQLite (libsqlite3-sys), std and compiler-builtins become local, so
# they can neither clash with nor bind to another SQLite in the app.
# The slices are static libraries, not frameworks: Xcode copies an empty placeholder binary for a static framework into the
# app and gives it a UUID of its own, for which App Store Connect then misses a dSYM. A library leaves nothing in the app
# bundle. Its code is part of the app's binary, so the app's dSYM covers it: with file and line when Xcode archives on the
# Mac that built the core (dsymutil reads target/), with function names otherwise.
# apps/mobile-ios/scripts/check-archive-symbols.sh checks an archive.
# macos needs neither the iOS SDK nor the iOS Rust targets and leaves ios/Vendor and its stamp alone. Its output has the
# layout of ios/Vendor, so apps/mobile-ios/scripts/sync-goat-client-core.sh --source target/goat-pen-rs/macos/Vendor
# puts it where apps/mobile-ios/Package.swift looks. That replaces an xcframework with iOS slices there: use
# ios --with-macos when one checkout needs both. Package.swift must also link the core on macOS to use the slice.
# Android: the NDK clang links each .so with -z max-page-size=16384 (Play's 16 KB requirement on 64-bit ABIs).
set -euo pipefail

module_dir="$(cd "$(dirname "$0")/.." && pwd)"
repo_root="$(git -C "$module_dir" rev-parse --show-toplevel)"
scripts="$module_dir/scripts"
work="$repo_root/target/goat-pen-rs"
generated="$module_dir/generated"
kit="$repo_root/native/ios/Packages/GoatMobileKit/Sources"
header="$generated/GoatClientCoreFFI.h"
# The deployment target of apps/mobile-ios and the minSdk of apps/mobile-android.
ios_min="18.0"
android_api="24"
android_abis_default="armeabi-v7a,arm64-v8a,x86,x86_64"
ios_targets=(aarch64-apple-ios aarch64-apple-ios-sim)
# The macOS platform of apps/mobile-ios/Package.swift.
macos_min="15.0"
macos_target=aarch64-apple-darwin

die() { echo "build-goat-pen-rs: $*" >&2; exit 1; }
unavailable() { echo "build-goat-pen-rs: $*" >&2; exit 3; }

rust_target_installed() {
  local sysroot
  sysroot="$(cd "$repo_root" && rustc --print sysroot)"
  [ -d "$sysroot/lib/rustlib/$1/lib" ]
}

toolchain_channel() {
  sed -n 's/^channel *= *"\(.*\)"/\1/p' "$repo_root/rust-toolchain.toml"
}

# Line tables for the Apple slices only: the Android libraries keep the profile's "no debug info".
apple_line_tables="CARGO_PROFILE_RELEASE_MOBILE_DEBUG=line-tables-only"

# The sources' fingerprint when the build starts: the stamp records it, and a source edit during the build fails it.
start_build() {
  build_fingerprint="$(node "$scripts/link-state.cjs" fingerprint)"
}

finish_build() {
  local platform="$1" now
  shift
  now="$(node "$scripts/link-state.cjs" fingerprint)"
  [ "$now" = "$build_fingerprint" ] || die "the Rust sources changed during the build; build again"
  GOAT_PEN_RS_BUILD_FINGERPRINT="$build_fingerprint" node "$scripts/link-state.cjs" write-stamp "$platform" "$@" >/dev/null
}

# cargo with the worktree's own target folder (the paths below read from it) and without RUSTFLAGS, which would replace
# the per-target flags and could bring debug info back.
# mobile_cargo staticlib|cdylib [NAME=value...]: builds that one crate type. The manifest also lists "lib" (tests and the
# binding generator need it), and Cargo skips the profile's LTO for a target that is also a "lib", without a warning.
mobile_cargo() {
  local crate_type="$1"
  shift
  (cd "$repo_root" && env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS "$@" cargo rustc -q --locked --lib --crate-type "$crate_type" \
    -p goat2-client-ffi --profile release-mobile --target-dir "$repo_root/target" ${cargo_args[@]+"${cargo_args[@]}"})
}

require_targets() {
  local missing=() target
  for target in "$@"; do rust_target_installed "$target" || missing+=("$target"); done
  if [ "${#missing[@]}" -gt 0 ]; then
    unavailable "Rust target(s) not installed: ${missing[*]}. The owner installs them (AGENTS.md section 9): rustup target add --toolchain $(toolchain_channel) ${missing[*]}"
  fi
}

android_abis() {
  local raw="${GOAT_PEN_RS_ANDROID_ABIS:-$android_abis_default}" abi
  IFS=',' read -r -a abis <<<"$raw"
  for abi in "${abis[@]}"; do
    case "$abi" in armeabi-v7a|arm64-v8a|x86|x86_64) ;; *) die "GOAT_PEN_RS_ANDROID_ABIS: unknown ABI '$abi'" ;; esac
  done
}

abi_triple() {
  case "$1" in
    arm64-v8a) echo aarch64-linux-android ;;
    armeabi-v7a) echo armv7-linux-androideabi ;;
    x86) echo i686-linux-android ;;
    x86_64) echo x86_64-linux-android ;;
  esac
}

# The NDK's clang driver prefix differs from the Rust triple for 32-bit ARM.
abi_clang() {
  case "$1" in
    armeabi-v7a) echo "armv7a-linux-androideabi${android_api}-clang" ;;
    *) echo "$(abi_triple "$1")${android_api}-clang" ;;
  esac
}

# The NDK the Android app itself builds with, so the .so and the app share one toolchain.
pinned_ndk_version() {
  sed -n 's/^val goatNdkVersion *= *"\(.*\)".*/\1/p' "$repo_root/apps/mobile-android/build.gradle.kts" 2>/dev/null
}

ndk_revision() {
  sed -n 's/^Pkg.Revision *= *//p' "$1/source.properties" 2>/dev/null | tr -d '[:space:]'
}

find_ndk() {
  local version="$1" candidate root
  for candidate in "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_ROOT:-}"; do
    if [ -n "$candidate" ] && [ "$(ndk_revision "$candidate")" = "$version" ]; then echo "$candidate"; return 0; fi
  done
  for root in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
    candidate="$root/ndk/$version"
    if [ -n "$root" ] && [ "$(ndk_revision "$candidate")" = "$version" ]; then echo "$candidate"; return 0; fi
  done
  return 1
}

ndk_bin() {
  local ndk="$1" host
  case "$(uname -s)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
    *) return 1 ;;
  esac
  echo "$ndk/toolchains/llvm/prebuilt/$host/bin"
}

preflight_ios() {
  [ "$(uname -s)" = Darwin ] || unavailable "iOS builds need macOS"
  xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1 || unavailable "no iOS SDK: install Xcode and select it (xcode-select -s)"
  xcrun --sdk iphonesimulator --show-sdk-path >/dev/null 2>&1 || unavailable "no iOS Simulator SDK"
  xcrun -f xcodebuild >/dev/null 2>&1 || unavailable "xcodebuild not found"
  require_targets "${ios_targets[@]}"
}

preflight_macos() {
  [ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || unavailable "the macOS slice needs an Apple silicon Mac"
  xcrun --sdk macosx --show-sdk-path >/dev/null 2>&1 || unavailable "no macOS SDK: install Xcode and select it (xcode-select -s)"
  xcrun -f xcodebuild >/dev/null 2>&1 || unavailable "xcodebuild not found"
  require_targets "$macos_target"
}

preflight_android() {
  local ndk bin abi version
  version="$(pinned_ndk_version)"
  [ -n "$version" ] || die "cannot read goatNdkVersion from apps/mobile-android/build.gradle.kts"
  ndk="$(find_ndk "$version")" || unavailable "no Android NDK $version (the app's ndkVersion): set ANDROID_NDK_HOME or install it under \$ANDROID_HOME/ndk"
  bin="$(ndk_bin "$ndk")" || unavailable "unsupported build host $(uname -s)"
  [ -x "$bin/llvm-ar" ] && [ -x "$bin/llvm-nm" ] || unavailable "NDK at $ndk has no llvm-ar/llvm-nm"
  android_abis
  local targets=()
  for abi in "${abis[@]}"; do
    [ -x "$bin/$(abi_clang "$abi")" ] || unavailable "NDK at $ndk has no $(abi_clang "$abi")"
    targets+=("$(abi_triple "$abi")")
  done
  command -v node >/dev/null 2>&1 || unavailable "node not found (the ELF and stamp checks run on it)"
  require_targets "${targets[@]}"
  ndk_bindir="$bin"
}

bindings() {
  "$scripts/generate-bindings.sh" >/dev/null
  [ -s "$header" ] || die "missing $header after generate-bindings.sh"
}

# The roots: every function the generated header declares (the Swift bindings call nothing else).
write_roots() {
  local out="$1"
  { grep -oE '\b(uniffi|ffi)_goat2_client_ffi_[A-Za-z0-9_]+\(' "$header" || true; } | tr -d '(' | sort -u >"$out/roots.txt"
  [ -s "$out/roots.txt" ] || die "no UniFFI functions found in $header"
  {
    echo '/* Generated by build-goat-pen-rs.sh: pulls exactly the members these functions need into the prelink. */'
    sed 's/.*/extern void &(void);/' "$out/roots.txt"
    echo '__attribute__((visibility("hidden"))) void *const goat2_client_ffi_link_roots[] = {'
    sed 's/.*/  (void *)\&&,/' "$out/roots.txt"
    echo '};'
  } >"$out/roots.c"
  sed 's/^/_/' "$out/roots.txt" >"$out/exports.txt"
}

# prelink <out dir> <staticlib> <clang target> <ld platform> <min os> <sdk name>
prelink() {
  local out="$1" lib="$2" target="$3" platform="$4" minos="$5" sdk="$6" sdk_version
  sdk_version="$(xcrun --sdk "$sdk" --show-sdk-version)"
  xcrun --sdk "$sdk" clang -target "$target" -c "$out/roots.c" -o "$out/roots.o"
  rm -f "$out/goat2_client_ffi.o"
  xcrun --sdk "$sdk" ld -r -arch arm64 -platform_version "$platform" "$minos" "$sdk_version" \
    -exported_symbols_list "$out/exports.txt" "$out/roots.o" "$lib" -o "$out/goat2_client_ffi.o"
  verify_prelinked "$out/goat2_client_ffi.o" "$out/exports.txt"
}

# The prelinked object exports exactly the header's functions, leaves no UniFFI or SQLite symbol undefined, carries no
# LLVM bitcode and still allows the app's dead stripping (MH_SUBSECTIONS_VIA_SYMBOLS).
verify_prelinked() {
  # Each tool's output is captured before it is searched: with pipefail, "nm | grep -q" fails when grep exits early.
  local object="$1" exports="$2" flags differences globals undefined all_symbols load_commands
  globals="$(nm -gU "$object" | awk '{print $3}' | sort -u)"
  undefined="$(nm -u "$object")"
  all_symbols="$(nm "$object")"
  load_commands="$(otool -l "$object")"
  differences="$(diff <(echo "$globals") <(sort -u "$exports") || true)"
  [ -z "$differences" ] || die "$object: global symbols differ from the UniFFI exports: $(echo "$differences" | head -5 | tr '\n' ' ')"
  if grep -qE '^_(uniffi|ffi)_goat2_client_ffi_|^_sqlite3' <<<"$undefined"; then
    die "$object: UniFFI or SQLite symbols left undefined: $(grep -E '^_(uniffi|ffi)_goat2_client_ffi_|^_sqlite3' <<<"$undefined" | head -5 | tr '\n' ' ')"
  fi
  if grep -q 'segname __LLVM' <<<"$load_commands"; then die "$object: carries an __LLVM (bitcode) segment"; fi
  flags="$(otool -h "$object" | awk 'END {print $NF}')"
  (( (flags & 0x2000) != 0 )) || die "$object: MH_SUBSECTIONS_VIA_SYMBOLS is not set (flags $flags): the app could not dead-strip it"
  grep -q ' t _sqlite3_open_v2$' <<<"$all_symbols" || die "$object: the bundled SQLite is not inside the object as a local symbol"
  echo "verified: $(wc -l <"$exports" | tr -d ' ') global UniFFI functions, SQLite local, no bitcode ($(basename "$(dirname "$object")"))"
}

# library <out dir> [library root]: lib/libGoatClientCoreFFI.a and its lib/Headers.
# The headers have a folder of their own: Xcode copies every package library's Headers into one include folder, where a
# module.modulemap at the top would collide with GhosttyKit's.
library() {
  local out="$1" lib="${2:-$1}/lib"
  rm -rf "$lib"
  mkdir -p "$lib/Headers/GoatClientCoreFFI"
  libtool -static -o "$lib/libGoatClientCoreFFI.a" "$out/goat2_client_ffi.o"
  cp "$header" "$lib/Headers/GoatClientCoreFFI/GoatClientCoreFFI.h"
  cat >"$lib/Headers/GoatClientCoreFFI/module.modulemap" <<'MODULEMAP'
module GoatClientCoreFFI {
    header "GoatClientCoreFFI.h"
    export *
    use "Darwin"
    use "_Builtin_stdbool"
    use "_Builtin_stdint"
}
MODULEMAP
}

# verify_line_tables <out dir> <clang target> <sdk name>: a binary that links the slice gets a dSYM that names Rust source lines.
verify_line_tables() {
  local out="$1" target="$2" sdk="$3" probe="$1/line-tables" lines
  rm -rf "$probe"
  mkdir -p "$probe"
  xcrun --sdk "$sdk" clang -target "$target" -dynamiclib -Wl,-force_load,"$out/lib/libGoatClientCoreFFI.a" \
    -framework Security -framework CoreFoundation -o "$probe/probe.dylib" ||
    die "$out: the slice does not link"
  xcrun dsymutil "$probe/probe.dylib" -o "$probe/probe.dSYM" 2>"$probe/dsymutil.log" ||
    die "$out: dsymutil failed: $(tail -3 "$probe/dsymutil.log" | tr '\n' ' ')"
  # The file names of the crate's line table, not only its symbols.
  xcrun dwarfdump --debug-line "$probe/probe.dSYM" >"$probe/lines.txt"
  lines="$(grep -c 'goat2-client-ffi' "$probe/lines.txt" || true)"
  rm -rf "$probe"
  [ "$lines" -gt 0 ] || die "$out: no Rust line tables reach a dSYM, so crash reports would not name source lines"
  echo "verified: Rust line tables reach the dSYM ($(basename "$out"))"
}

# framework <out dir> <platform name> [framework root] [minimum OS key] [minimum OS]: the macOS slice, which only swift test links.
framework() {
  local out="$1" platform_name="$2" fw="${3:-$1}/GoatClientCoreFFI.framework"
  local min_key="${4:-MinimumOSVersion}" min_os="${5:-$ios_min}"
  rm -rf "$fw"
  mkdir -p "$fw/Headers" "$fw/Modules"
  libtool -static -o "$fw/GoatClientCoreFFI" "$out/goat2_client_ffi.o"
  cp "$header" "$fw/Headers/GoatClientCoreFFI.h"
  # A framework module: its header is found in Headers/, so Swift imports it as GoatClientCoreFFI (the generated
  # bindings' canImport(GoatClientCoreFFI)). The generated non-framework map would not resolve inside a framework.
  cat >"$fw/Modules/module.modulemap" <<'MODULEMAP'
framework module GoatClientCoreFFI {
    header "GoatClientCoreFFI.h"
    export *
    use "Darwin"
    use "_Builtin_stdbool"
    use "_Builtin_stdint"
}
MODULEMAP
  cat >"$fw/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>GoatClientCoreFFI</string>
  <key>CFBundleIdentifier</key><string>si.goat.GoatClientCoreFFI</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>GoatClientCoreFFI</string>
  <key>CFBundlePackageType</key><string>FMWK</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleSupportedPlatforms</key><array><string>$platform_name</string></array>
  <key>$min_key</key><string>$min_os</string>
</dict>
</plist>
PLIST
}

# Apple slices ship with the profile's one codegen unit, for the smallest library. Splitting each crate compiles faster on
# several cores: GOAT_PEN_RS_IOS_CODEGEN_UNITS=3 does that for a local build. The macOS slice follows it.
# Cargo's job count is left at its default (all logical CPUs).
read_codegen_units() {
  codegen_units="${GOAT_PEN_RS_IOS_CODEGEN_UNITS:-1}"
  case "$codegen_units" in ''|*[!0-9]*|0) die "GOAT_PEN_RS_IOS_CODEGEN_UNITS: expected a positive integer, got '$codegen_units'" ;; esac
}

# The macOS slice in $work/macos/slice, from the bindings already generated: the same prelink as the iOS slices.
build_macos_slice() {
  local slice="$work/macos/slice" fw name
  read_codegen_units
  cargo_args=(--target "$macos_target")
  mobile_cargo staticlib "$apple_line_tables" "MACOSX_DEPLOYMENT_TARGET=$macos_min" "CARGO_PROFILE_RELEASE_MOBILE_CODEGEN_UNITS=$codegen_units"
  rm -rf "$slice"
  mkdir -p "$slice"
  write_roots "$slice"
  prelink "$slice" "$repo_root/target/$macos_target/release-mobile/libgoat2_client_ffi.a" \
    "arm64-apple-macos$macos_min" macos "$macos_min" macosx
  framework "$slice" MacOSX "$slice" LSMinimumSystemVersion "$macos_min"
  fw="$slice/GoatClientCoreFFI.framework"
  # The app links the two system frameworks itself; a Swift package has no such setting, so the module asks for them.
  # Any link line turns off Clang's automatic one for the framework itself, so that is named too.
  awk '{ print } /^    export \*$/ { print "    link framework \"GoatClientCoreFFI\""; print "    link framework \"Security\""; print "    link framework \"CoreFoundation\"" }' \
    "$fw/Modules/module.modulemap" >"$slice/module.modulemap"
  grep -q 'link framework "Security"' "$slice/module.modulemap" || die "$fw: the module map does not link Security"
  mv "$slice/module.modulemap" "$fw/Modules/module.modulemap"
  # macOS frameworks are versioned bundles; Xcode rejects the flat iOS layout there.
  mkdir -p "$fw/Versions/A/Resources"
  mv "$fw/Info.plist" "$fw/Versions/A/Resources/"
  mv "$fw/GoatClientCoreFFI" "$fw/Headers" "$fw/Modules" "$fw/Versions/A/"
  ln -s A "$fw/Versions/Current"
  for name in GoatClientCoreFFI Headers Modules Resources; do ln -s "Versions/Current/$name" "$fw/$name"; done
}

build_macos() {
  preflight_macos
  bash "$scripts/check-apple-deps.sh"
  start_build
  bindings
  rm -rf "$work/macos"
  build_macos_slice
  local vendor="$work/macos/Vendor"
  mkdir -p "$vendor"
  xcodebuild -create-xcframework -framework "$work/macos/slice/GoatClientCoreFFI.framework" \
    -output "$vendor/GoatClientCoreFFI.xcframework" >/dev/null
  cp "$generated/GoatClientCore.swift" "$vendor/GoatClientCore.swift"
  [ "$(node "$scripts/link-state.cjs" fingerprint)" = "$build_fingerprint" ] || {
    rm -rf "$vendor"
    die "the Rust sources changed during the build; build again"
  }
  echo "macos: $vendor/GoatClientCoreFFI.xcframework"
}

# The macOS slice in a Swift package shaped like apps/mobile-ios/Package.swift, filled by the app's own sync script.
check_macos() {
  build_macos
  local probe="$work/macos/probe"
  mkdir -p "$probe/Tests/ProbeTests"
  bash "$repo_root/apps/mobile-ios/scripts/sync-goat-client-core.sh" --source "$work/macos/Vendor" --dest "$probe/Vendor"
  cat >"$probe/Package.swift" <<'PACKAGE'
// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "GoatClientCoreProbe",
    platforms: [.macOS(.v15)],
    targets: [
        .binaryTarget(name: "GoatClientCoreFFI", path: "Vendor/GoatClientCoreFFI.xcframework"),
        .target(
            name: "GoatClientCore", dependencies: ["GoatClientCoreFFI"], path: "Vendor/GoatClientCore",
            swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "ProbeTests", dependencies: ["GoatClientCore"]),
    ]
)
PACKAGE
  cat >"$probe/Tests/ProbeTests/ProbeTests.swift" <<'TESTS'
import GoatClientCore
import XCTest

final class ProbeTests: XCTestCase {
    func testRustEngineRunsOnMacOS() throws {
        // The first call also runs UniFFI's checksum check of every function against the library.
        _ = try ClientCoreEngine(config: defaultEngineConfig())
    }
}
TESTS
  swift test --package-path "$probe"
  echo "check-macos: swift test links the macOS slice and runs the Rust engine"
}

build_ios() {
  local with_macos="$1"
  preflight_ios
  if [ "$with_macos" -eq 1 ]; then preflight_macos; fi
  bash "$scripts/check-apple-deps.sh"
  start_build
  bindings
  local target out
  read_codegen_units
  for target in "${ios_targets[@]}"; do
    cargo_args=(--target "$target")
    mobile_cargo staticlib "$apple_line_tables" "IPHONEOS_DEPLOYMENT_TARGET=$ios_min" "CARGO_PROFILE_RELEASE_MOBILE_CODEGEN_UNITS=$codegen_units"
  done
  rm -rf "$work/ios"
  mkdir -p "$work/ios/device" "$work/ios/simulator"
  write_roots "$work/ios/device"
  cp "$work/ios/device/roots.c" "$work/ios/device/roots.txt" "$work/ios/device/exports.txt" "$work/ios/simulator/"
  prelink "$work/ios/device" "$repo_root/target/aarch64-apple-ios/release-mobile/libgoat2_client_ffi.a" \
    "arm64-apple-ios$ios_min" ios "$ios_min" iphoneos
  prelink "$work/ios/simulator" "$repo_root/target/aarch64-apple-ios-sim/release-mobile/libgoat2_client_ffi.a" \
    "arm64-apple-ios$ios_min-simulator" ios-simulator "$ios_min" iphonesimulator
  library "$work/ios/device"
  library "$work/ios/simulator"
  verify_line_tables "$work/ios/device" "arm64-apple-ios$ios_min" iphoneos
  verify_line_tables "$work/ios/simulator" "arm64-apple-ios$ios_min-simulator" iphonesimulator
  local slices=(
    -library "$work/ios/device/lib/libGoatClientCoreFFI.a" -headers "$work/ios/device/lib/Headers"
    -library "$work/ios/simulator/lib/libGoatClientCoreFFI.a" -headers "$work/ios/simulator/lib/Headers"
  )
  if [ "$with_macos" -eq 1 ]; then
    build_macos_slice
    slices+=(-framework "$work/macos/slice/GoatClientCoreFFI.framework")
  fi
  out="$module_dir/ios/Vendor/GoatClientCoreFFI.xcframework"
  rm -rf "$out" "$module_dir/ios/Vendor/GoatClientCoreFFI.stamp.json" "$module_dir/ios/Vendor/GoatClientCore.swift"
  mkdir -p "$module_dir/ios/Vendor"
  xcodebuild -create-xcframework "${slices[@]}" -output "$out" >/dev/null
  # The app's sync script takes this copy, so a later generate-bindings.sh cannot pair new bindings with this library.
  cp "$generated/GoatClientCore.swift" "$module_dir/ios/Vendor/GoatClientCore.swift"
  finish_build ios
  node "$scripts/link-state.cjs" status ios >/dev/null || die "the iOS artifacts are not ready after the build: $(node "$scripts/link-state.cjs" status ios)"
  echo "ios: $out"
}

build_android() {
  preflight_android
  start_build
  bindings
  local abi triple upper lower clang so dynamic jnilibs="$module_dir/android/src/main/jniLibs" built=()
  local kotlin="expo/modules/goatpenrs/core/goat_client_core.kt"
  rm -rf "$jnilibs" "$module_dir/android/bindings" "$module_dir/android/goat2_client_ffi.stamp.json"
  for abi in "${abis[@]}"; do
    triple="$(abi_triple "$abi")"
    upper="$(echo "$triple" | tr 'a-z-' 'A-Z_')"
    lower="$(echo "$triple" | tr '-' '_')"
    clang="$ndk_bindir/$(abi_clang "$abi")"
    cargo_args=(--target "$triple")
    mobile_cargo cdylib "CARGO_TARGET_${upper}_LINKER=$clang" \
      "CARGO_TARGET_${upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
      "CC_${lower}=$clang" "AR_${lower}=$ndk_bindir/llvm-ar"
    so="$repo_root/target/$triple/release-mobile/libgoat2_client_ffi.so"
    [ -f "$so" ] || die "missing $so"
    node "$scripts/elf-page-align.cjs" "$so" || die "$so is not 16 KB aligned"
    dynamic="$("$ndk_bindir/llvm-nm" -D --defined-only "$so")"
    grep -q ' uniffi_goat2_client_ffi_fn_func_default_engine_config$' <<<"$dynamic" || die "$so does not export the UniFFI functions"
    if grep -q ' sqlite3_' <<<"$dynamic"; then die "$so exports SQLite symbols"; fi
    mkdir -p "$jnilibs/$abi"
    cp "$so" "$jnilibs/$abi/libgoat2_client_ffi.so"
    built+=("$abi")
  done
  # Gradle compiles this copy, so a later generate-bindings.sh cannot pair new bindings with these libraries.
  mkdir -p "$module_dir/android/bindings/$(dirname "$kotlin")"
  cp "$generated/$kotlin" "$module_dir/android/bindings/$kotlin"
  finish_build android "${built[@]}"
  GOAT_PEN_RS_ANDROID_ABIS="$(IFS=,; echo "${built[*]}")" node "$scripts/link-state.cjs" status android >/dev/null ||
    die "the Android artifacts are not ready after the build"
  echo "android: $jnilibs (${built[*]})"
}

# The iOS prelink, proven on this Mac's own arm64 target (same ld, same steps; no iOS SDK or Rust target needed), with a
# panic probe and the Swift 6 smoke test linked against the packaged library.
check_host() {
  [ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || unavailable "check-host needs an Apple silicon Mac"
  command -v swiftc >/dev/null 2>&1 || unavailable "swiftc not found"
  local out="$work/check-host" sdk minos
  bindings
  bash "$scripts/check-apple-deps.sh"
  cargo_args=()
  mobile_cargo staticlib "$apple_line_tables"
  rm -rf "$out"
  mkdir -p "$out/prelinked"
  write_roots "$out/prelinked"
  sdk="$(xcrun --show-sdk-version)"
  minos="${sdk%%.*}.0"
  xcrun clang -target "arm64-apple-macos$minos" -c "$out/prelinked/roots.c" -o "$out/prelinked/roots.o"
  xcrun ld -r -arch arm64 -platform_version macos "$minos" "$sdk" -exported_symbols_list "$out/prelinked/exports.txt" \
    "$out/prelinked/roots.o" "$repo_root/target/release-mobile/libgoat2_client_ffi.a" -o "$out/prelinked/goat2_client_ffi.o"
  verify_prelinked "$out/prelinked/goat2_client_ffi.o" "$out/prelinked/exports.txt"
  # The same library packaging as the iOS slices.
  library "$out/prelinked" "$out"
  local lib="$out/lib"
  mkdir -p "$out/probe"
  ln -s ../lib "$out/probe/lib"
  verify_line_tables "$out/probe" "arm64-apple-macos$minos" macosx

  # A Rust panic must still unwind into UniFFI's catch inside the prelinked object (its personality routine is local
  # now): an EngineConfig buffer with no bytes makes the argument lift panic, which comes back as status 2, not an abort.
  cat >"$out/prelinked/panic_probe.c" <<'PROBE'
#include <stdio.h>
#include <string.h>
#include <GoatClientCoreFFI/GoatClientCoreFFI.h>
int main(void) {
  RustCallStatus status = {0};
  RustBuffer empty = ffi_goat2_client_ffi_rustbuffer_alloc(0, &status);
  if (status.code != 0) { fprintf(stderr, "rustbuffer_alloc failed\n"); return 1; }
  RustCallStatus call = {0};
  uniffi_goat2_client_ffi_fn_constructor_clientcoreengine_new(empty, &call);
  if (call.code != 2) { fprintf(stderr, "expected a caught panic (status 2), got %d\n", call.code); return 1; }
  RustCallStatus freed = {0};
  ffi_goat2_client_ffi_rustbuffer_free(call.errorBuf, &freed);
  printf("panic probe: a Rust panic unwinds into UniFFI's catch (status 2)\n");
  return 0;
}
PROBE
  xcrun clang -target "arm64-apple-macos$minos" -I "$lib/Headers" -L "$lib" -lGoatClientCoreFFI -framework Security -framework CoreFoundation \
    "$out/prelinked/panic_probe.c" -o "$out/prelinked/panic_probe"
  "$out/prelinked/panic_probe" 2>"$out/prelinked/panic_probe.log" ||
    die "panic probe failed: $(tail -3 "$out/prelinked/panic_probe.log" | tr '\n' ' ')"

  local sources=(
    "$generated/GoatClientCore.swift" "$kit/GoatPenCore/GoatClientCoreBridge.swift"
    "$kit/GoatPlatformCore/NativeFrameIngress.swift" "$kit/GoatPenCore/GoatClientCoreSockets.swift"
    "$kit/GoatPlatformCore/PenDirectHintOwnership.swift" "$kit/GoatPenCore/GoatPenRustHintProvider.swift"
    "$kit/GoatPlatformCore/InboundBatcher.swift" "$kit/GoatPenCore/GoatPenTransportBridge.swift"
    "$kit/GoatPlatformCore/NativeSuspension.swift" "$kit/GoatPenCore/GoatConversationCacheHost.swift"
    "$kit/GoatThreadFeedCore/FeedModel.swift" "$kit/GoatThreadFeedCore/FeedPolicies.swift"
    "$kit/GoatPenCore/GoatFeedReducerBridge.swift" "$kit/GoatPenCore/GoatBoardBridge.swift"
    "$kit/GoatPenCore/GoatPenFramePipeline.swift" "$kit/GoatPenCore/GoatPenPairingBridge.swift"
    "$module_dir/ios/tests/SmokeMain.swift" "$module_dir/ios/tests/ConversationCacheSmoke.swift"
    "$module_dir/ios/tests/FeedReducerConformanceSmoke.swift" "$module_dir/ios/tests/BoardSmoke.swift"
    "$module_dir/ios/tests/Wave2Smoke.swift" "$module_dir/ios/tests/PairingSmoke.swift"
    "$module_dir/ios/tests/SleepSmoke.swift" "$module_dir/ios/tests/OutboxSmoke.swift"
  )
  # Every archive member is forced in, the strictest link.
  swiftc -swift-version 6 -parse-as-library -I "$lib/Headers" -L "$lib" -lGoatClientCoreFFI -framework Security -framework CoreFoundation \
    -Xlinker -all_load "${sources[@]}" -o "$out/smoke-prelinked" >"$out/prelinked.log" 2>&1 ||
    die "the prelinked library does not link: $(grep -E 'error|duplicate' "$out/prelinked.log" | head -5 | tr '\n' ' ')"
  # The smoke test reads its fixtures by paths relative to the repository root.
  (cd "$repo_root" && "$out/smoke-prelinked")
  echo "check-host: the prelinked GoatClientCoreFFI library links with -all_load and the Swift 6 smoke test passes"
}

case "${1:-}" in
  ios)
    case "${2:-}" in
      "") build_ios 0 ;;
      --with-macos) build_ios 1 ;;
      *) die "usage: build-goat-pen-rs.sh ios [--with-macos]" ;;
    esac
    ;;
  macos) build_macos ;;
  check-macos) check_macos ;;
  android) build_android ;;
  check-host) check_host ;;
  preflight)
    case "${2:-}" in
      ios) preflight_ios ;;
      macos) preflight_macos ;;
      android) preflight_android ;;
      *) die "usage: build-goat-pen-rs.sh preflight ios|macos|android" ;;
    esac
    echo "preflight $2: ok"
    ;;
  -h|--help) sed -n '2,23p' "$0" ;;
  *) echo "usage: build-goat-pen-rs.sh ios [--with-macos]|macos|check-macos|android|check-host|preflight ios|macos|android" >&2; exit 64 ;;
esac
