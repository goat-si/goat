#!/usr/bin/env bash
# Builds the Rust host binaries of a Linux release: goat2-host with fat LTO, the others with thin LTO. goat2-release.yml
# calls it for linux-x64 and linux-arm64. Why, sizes and samples: docs/design/devlog/2026-12-28-host-fat-lto-linux.md.
#
#   bash scripts/release/build-linux-host.sh --target <triple> --channel nightly|stable [--timings]
#
# Run from the repository root with cargo-zigbuild on PATH and GOAT2_BUILD_* and RUSTFLAGS set. Two steps, because Cargo has
# no LTO setting per package: cargo rustc gives -C lto=fat to the last compile only, which reads the LLVM bitcode the
# dependencies of the first step carry.
#
# When memory is short, Nightly builds everything in one step as before, larger but working, and prints a warning. Stable
# fails, because it must not ship another kind of build than the Nightly that was tested.
# target/<triple>/release/goat2-host.form records the form and the size for host-size.ts.
set -euo pipefail

# The off switch. "off" builds every binary in one step on both channels. That is the whole rollback.
FAT_LTO_HOST=on
# Available memory both legs need, because linux-x64 and linux-arm64 share one machine and may start together. Measured with
# 8 cores: 22.4 GiB (x64) and 21.6 (arm64) in the first step, 18.8 and 18.4 in the second. The two highest are 44, plus 4 spare.
NEED_GIB=48
# How long other jobs may take to give memory back.
WAIT_SECONDS="${GOAT2_FAT_LTO_WAIT_SECONDS:-600}"
POLL_SECONDS="${GOAT2_FAT_LTO_POLL_SECONDS:-15}"
PROC="${GOAT2_FAT_LTO_PROC:-/proc}"
CGROUPS="${GOAT2_FAT_LTO_CGROUPS:-/sys/fs/cgroup}"

target='' channel=''
extra=()
while [ "$#" -gt 0 ]; do
  case $1 in
    --target) target="${2:-}"; shift 2 || shift ;;
    --channel) channel="${2:-}"; shift 2 || shift ;;
    --timings) extra+=(--timings); shift ;;
    *) echo "build-linux-host.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
case $channel in nightly | stable) ;; *) echo "build-linux-host.sh: --channel must be nightly or stable (got '$channel')" >&2; exit 2 ;; esac
fat_flags=(-C lto=fat)
case $target in
  x86_64-unknown-linux-gnu) ;;
  # LLVM runs its machine outliner by default on arm64, and that pass keeps the machine code of the whole program in memory:
  # 41 GiB instead of 18, for 9 KB. An LLVM option without a stability promise, so measure again when Rust changes.
  aarch64-unknown-linux-gnu) fat_flags+=(-C llvm-args=-enable-machine-outliner=never) ;;
  *) echo "build-linux-host.sh: --target must be the x86_64 or aarch64 linux-gnu triple (got '$target')" >&2; exit 2 ;;
esac

out="target/$target/release"
common=(--release --locked ${extra[@]+"${extra[@]}"} --target "$target.2.28" -p goat2-host --features goat2-host/semantic-onnx-dynamic)
others=(-p goat2-acp-mcp-bridge -p goat2-aside-acp -p goat2-screen-cell -p goat2-sandbox)

# A goat2-host of an earlier build must never be taken for this one.
rm -f "$out/goat2-host" "$out/goat2-host.form"

one_step() { cargo zigbuild "${common[@]}" "${others[@]}"; }

# report_form <fat|thin-fallback|thin> <words>: in the log, in the GitHub job summary and in goat2-host.form.
report_form() {
  local line size
  size="$(wc -c < "$out/goat2-host" | tr -d ' ')"
  echo "$1 $size" > "$out/goat2-host.form"
  line="goat2-host for $target: $2, $size bytes"
  echo "$line"
  [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $line" >> "$GITHUB_STEP_SUMMARY"
}

# meminfo_gib <name>: whole GiB, 0 when it cannot be read, which counts as short.
meminfo_gib() {
  [ -r "$PROC/meminfo" ] || { echo 0; return; }
  awk -v key="$1:" '$1 == key { gib = int($2 / 1048576) } END { print gib + 0 }' "$PROC/meminfo"
}

# available_gib: what this job may still use. The runners share a slice whose limit is below the memory of the machine, so
# each cgroup above this process counts too. File cache does not count as used, because the kernel gives it back. A limit or a
# use that cannot be read counts as no memory. A group without the memory files has no limit.
available_gib() {
  local least group name limit used cache room
  least="$(meminfo_gib MemAvailable)"
  [ -r "$PROC/self/cgroup" ] || { echo 0; return; }
  group="$(sed -n 's/^0:://p' "$PROC/self/cgroup")"
  while [ -n "$group" ] && [ "$group" != / ]; do
    used="$(cat "$CGROUPS$group/memory.current" 2>/dev/null || true)"
    cache="$(awk '$1 == "file" { print $2 }' "$CGROUPS$group/memory.stat" 2>/dev/null || true)"
    for name in memory.max memory.high; do
      [ -e "$CGROUPS$group/$name" ] || continue
      limit="$(cat "$CGROUPS$group/$name" 2>/dev/null || true)"
      [ "$limit" != max ] || continue
      room=0
      if [[ "$limit" =~ ^[0-9]+$ && "$used" =~ ^[0-9]+$ ]]; then room=$(((limit - used + ${cache:-0}) / 1073741824)); fi
      [ "$room" -ge "$least" ] || least=$room
    done
    group="${group%/*}"
  done
  echo "$least"
}

if [ "$FAT_LTO_HOST" != on ]; then
  one_step
  report_form thin "without fat LTO, which this commit turns off"
  exit 0
fi

SECONDS=0
total="$(meminfo_gib MemTotal)"
available="$(available_gib)"
echo "goat2-host with fat LTO: $available GiB available of $total, $NEED_GIB needed"
# A machine that is too small, such as a GitHub-hosted runner, stays too small: no wait.
while [ "$available" -lt "$NEED_GIB" ] && [ "$total" -ge "$NEED_GIB" ] && [ "$SECONDS" -lt "$WAIT_SECONDS" ]; do
  sleep "$POLL_SECONDS"
  available="$(available_gib)"
done
# The only place that falls back. A signal or a failed build ends the script and never comes here.
if [ "$available" -lt "$NEED_GIB" ]; then
  why="only $available GiB of memory were available after $SECONDS s, and $NEED_GIB are needed"
  if [ "$channel" != nightly ]; then
    echo "::error::goat2-host was not built with fat LTO: $why. Stable never changes its form silently. Either run it again on the lidge runners when they have memory to spare, or cut a Nightly from a commit with FAT_LTO_HOST=off in scripts/release/build-linux-host.sh and promote that one." >&2
    exit 1
  fi
  echo "::warning::goat2-host is built without fat LTO: $why. This Nightly works, but its goat2-host is larger."
  one_step
  report_form thin-fallback "without fat LTO, the fallback because $why"
  exit 0
fi

# Nightly sets CARGO_PROFILE_RELEASE_LTO=false for the other builds of the job. Here both steps need the same setting.
export CARGO_PROFILE_RELEASE_LTO=thin
common+=(--config profile.release.codegen-units=1)
cargo zigbuild "${common[@]}" --bin goat2 "${others[@]}" --bin goat2-acp-mcp-bridge --bin aside-acp --bin goat2-screen-cell --bin goat2-sandbox-exec
echo "the other binaries: $SECONDS s, $(available_gib) GiB available before goat2-host"
cargo-zigbuild rustc "${common[@]}" --bin goat2-host -- "${fat_flags[@]}"
echo "both steps: $SECONDS s"
report_form fat "fat LTO"
