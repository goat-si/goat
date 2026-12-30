#!/usr/bin/env bash
# Generate the Swift and Kotlin bindings of crates/goat2-client-ffi (Part 12 P12-8) with the workspace's pinned
# uniffi-bindgen, from a host build of the library (library mode reads the UNIFFI_META symbols; never point it at a
# stripped mobile build).
#
#   generate-bindings.sh [--out DIR] [--check]
#
# --out    where to write (default: native/goat-pen-rs/generated, git-ignored); emptied first, so it must
#          be that folder, a folder inside it, or a folder under ~/.cache/goat2/scratch/.
# --check  also prove the output: a second generation must be byte-identical, the staticlib must export the
#          UniFFI scaffolding, and on macOS a Swift 6 smoke test (ios/tests/SmokeMain.swift) is compiled against the
#          bindings and the bridge and run. Scratch output goes to ~/.cache/goat2/scratch/goat-pen-rs/.
set -euo pipefail

module_dir="$(cd "$(dirname "$0")/.." && pwd)"
repo_root="$(git -C "$module_dir" rev-parse --show-toplevel)"
out="$module_dir/generated"
# The Swift sources the smoke test compiles with the bindings.
kit="$repo_root/native/ios/Packages/GoatMobileKit/Sources"
check=0
while [ $# -gt 0 ]; do
  case "$1" in
    --out) out="$2"; shift 2 ;;
    --check) check=1; shift ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

# The output folder is deleted before each generation: accept only folders this script owns.
out_parent="$(cd "$(dirname "$out")" 2>/dev/null && pwd)" || { echo "--out parent does not exist: $out" >&2; exit 2; }
out="$out_parent/$(basename "$out")"
case "$out" in
  "$module_dir/generated" | "$module_dir/generated/"?* | "$HOME/.cache/goat2/scratch/"?*) ;;
  *) echo "refusing --out $out: use $module_dir/generated or a folder under ~/.cache/goat2/scratch/" >&2; exit 2 ;;
esac

cd "$repo_root"
# CI keeps Cargo's output in a folder of the runner slot (scripts/ci-lidge-target-cache.sh).
debug="${CARGO_TARGET_DIR:-$repo_root/target}/debug"
case "$(uname -s)" in
  Darwin) lib="$debug/libgoat2_client_ffi.dylib" ;;
  Linux) lib="$debug/libgoat2_client_ffi.so" ;;
  *) echo "unsupported host: $(uname -s)" >&2; exit 2 ;;
esac

# The generator first, then the plain library: the second build leaves the library without the generator's features.
# The library is built unstripped: with debug = false Cargo strips debuginfo (strip -S) after linking, which can leave
# the dylib's string pool 4-byte aligned, and ld-prime (Xcode 26) then refuses to link the smoke test against it
# ("mis-aligned LINKEDIT string pool"). It adds no debug info and no .dSYM.
cargo build -q -p goat2-client-ffi --features bindgen-cli --bin uniffi-bindgen
cargo build -q -p goat2-client-ffi --config 'profile.dev.strip="none"'
bindgen="$debug/uniffi-bindgen"

generate() {
  rm -rf "$1"
  mkdir -p "$1"
  # --no-format: swiftformat/ktlint output differs by machine; the generated files stay deterministic.
  "$bindgen" generate "$lib" --language swift --language kotlin --no-format --out-dir "$1"
}

generate "$out"
for file in GoatClientCore.swift GoatClientCoreFFI.h GoatClientCoreFFI.modulemap \
  expo/modules/goatpenrs/core/goat_client_core.kt; do
  if [ ! -s "$out/$file" ]; then
    echo "missing or empty: $out/$file" >&2
    exit 1
  fi
done
echo "bindings: $out"

[ "$check" -eq 1 ] || exit 0
bash "$module_dir/scripts/check-apple-deps.sh"

scratch="$HOME/.cache/goat2/scratch/goat-pen-rs"
rm -rf "$scratch"
mkdir -p "$scratch"

generate "$scratch/again"
diff -r "$out" "$scratch/again" >/dev/null || { echo "two generations differ" >&2; exit 1; }
echo "check: deterministic"

exports="$(nm -g "$debug/libgoat2_client_ffi.a" 2>/dev/null | grep -c 'uniffi_goat2_client_ffi_fn_method_clientcoreengine_' || true)"
if [ "$exports" -eq 0 ]; then
  echo "the staticlib exports no UniFFI scaffolding (is uniffi's macro-scaffolding feature on?)" >&2
  exit 1
fi
echo "check: staticlib exports $exports engine methods"

cache_exports="$(nm -g "$debug/libgoat2_client_ffi.a" 2>/dev/null | grep -c 'uniffi_goat2_client_ffi_fn_method_conversationcache_' || true)"
if [ "$cache_exports" -eq 0 ]; then
  echo "the staticlib exports no ConversationCache methods" >&2
  exit 1
fi
echo "check: staticlib exports $cache_exports conversation cache methods"

board_exports="$(nm -g "$debug/libgoat2_client_ffi.a" 2>/dev/null | grep -c 'uniffi_goat2_client_ffi_fn_method_boardprojectorhandle_' || true)"
if [ "$board_exports" -eq 0 ]; then
  echo "the staticlib exports no BoardProjectorHandle methods" >&2
  exit 1
fi
echo "check: staticlib exports $board_exports board projector methods"

batcher_exports="$(nm -g "$debug/libgoat2_client_ffi.a" 2>/dev/null | grep -c 'uniffi_goat2_client_ffi_fn_method_framebatcherhandle_' || true)"
if [ "$batcher_exports" -eq 0 ]; then
  echo "the staticlib exports no FrameBatcherHandle methods" >&2
  exit 1
fi
echo "check: staticlib exports $batcher_exports frame batcher methods"

fleet_exports="$(nm -g "$debug/libgoat2_client_ffi.a" 2>/dev/null | grep -c 'uniffi_goat2_client_ffi_fn_method_fleetprojectorhandle_' || true)"
if [ "$fleet_exports" -eq 0 ]; then
  echo "the staticlib exports no FleetProjectorHandle methods" >&2
  exit 1
fi
echo "check: staticlib exports $fleet_exports fleet projector methods"

outbox_exports="$(nm -g "$debug/libgoat2_client_ffi.a" 2>/dev/null | grep -c 'uniffi_goat2_client_ffi_fn_method_penoutboxregistry_' || true)"
if [ "$outbox_exports" -eq 0 ]; then
  echo "the staticlib exports no PenOutboxRegistry methods" >&2
  exit 1
fi
echo "check: staticlib exports $outbox_exports outbox registry methods"

if [ "$(uname -s)" != "Darwin" ] || ! command -v swiftc >/dev/null 2>&1; then
  echo "NOT RUN: Swift smoke test (needs macOS with swiftc)"
  exit 0
fi
swiftc -swift-version 6 -parse-as-library \
  -Xcc -fmodule-map-file="$out/GoatClientCoreFFI.modulemap" -I "$out" \
  -L "$debug" -lgoat2_client_ffi \
  "$out/GoatClientCore.swift" "$kit/GoatPenCore/GoatClientCoreBridge.swift" \
  "$kit/GoatPlatformCore/NativeFrameIngress.swift" "$kit/GoatPenCore/GoatClientCoreSockets.swift" \
  "$kit/GoatPlatformCore/PenDirectHintOwnership.swift" "$kit/GoatPenCore/GoatPenRustHintProvider.swift" \
  "$kit/GoatPlatformCore/InboundBatcher.swift" "$kit/GoatPenCore/GoatPenTransportBridge.swift" \
  "$kit/GoatPlatformCore/NativeSuspension.swift" "$kit/GoatPenCore/GoatConversationCacheHost.swift" \
  "$kit/GoatThreadFeedCore/FeedModel.swift" "$kit/GoatThreadFeedCore/FeedPolicies.swift" \
  "$kit/GoatPenCore/GoatFeedReducerBridge.swift" "$kit/GoatPenCore/GoatBoardBridge.swift" \
  "$kit/GoatPenCore/GoatPenFramePipeline.swift" "$kit/GoatPenCore/GoatPenPairingBridge.swift" \
  "$module_dir/ios/tests/SmokeMain.swift" "$module_dir/ios/tests/ConversationCacheSmoke.swift" \
  "$module_dir/ios/tests/FeedReducerConformanceSmoke.swift" "$module_dir/ios/tests/BoardSmoke.swift" \
  "$module_dir/ios/tests/Wave2Smoke.swift" "$module_dir/ios/tests/PairingSmoke.swift" \
  "$module_dir/ios/tests/SleepSmoke.swift" "$module_dir/ios/tests/OutboxSmoke.swift" \
  -o "$scratch/smoke"
DYLD_LIBRARY_PATH="$debug" "$scratch/smoke"
echo "check: Swift 6 smoke test passed"
