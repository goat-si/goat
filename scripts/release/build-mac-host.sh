#!/usr/bin/env bash
# Builds the macOS arm64 release goat2-host with fat LTO. scripts/build-dev-app.sh calls it for Nightly and Stable, after it
# built the other binaries with thin LTO. Why, sizes and samples: docs/design/devlog/2026-12-27-host-fat-lto-macos.md.
#
#   bash scripts/release/build-mac-host.sh --channel nightly|stable --gate-only
#       only waits for normal memory pressure, before the first step. That step peaks at 24 to 31 GB, the sum of several
#       compilers, and fewer cargo jobs do not help much: goat2-contracts alone took 17.6 GB. When the wait ends without
#       success, Nightly goes on and the host step decides again.
#   bash scripts/release/build-mac-host.sh --channel nightly|stable [--waited <seconds>] [-- <extra cargo arguments>]
#       builds goat2-host. --waited is what --gate-only already used of the one wait.
#
# Run from the repository root with the environment of the first step (RUSTFLAGS, GOAT2_BUILD_*, CARGO_PROFILE_*) and the
# same profile arguments, so that the dependencies are not built twice. Cargo has no LTO setting per package. cargo rustc
# gives -C lto=fat to the last compile only, which reads the LLVM bitcode the dependencies carry.
#
# One rustc needs about 32 GB here. macOS fills memory on purpose, so the kernel's memory pressure level decides and never
# the amount of free memory (1 normal, 2 warning, 4 critical). The step waits for level 1 and stops when memory gets short.
# Nightly then builds goat2-host with thin LTO, larger but working, and prints a warning. Stable fails, because it must not
# ship another kind of build than the Nightly that was tested. The limits and their reasons are below.
# A compile error is never a reason to fall back: it fails the build on every channel.
# The last line, also in the job summary, names the form and the size, so a fallback never looks like a size regression.
# target/release/goat2-host.form holds both for host-size.ts, which has a ceiling for each form.
set -euo pipefail

# Before the step: how long level 2 or 4 may take to become 1. Long enough for another build on this Mac to end, and small
# against JOB_LIMIT_MINUTES.
WAIT_SECONDS="${GOAT2_FAT_LTO_WAIT_SECONDS:-600}"
# During the step: it stops when level 4 lasts this long without a break, or when swap grows by more than SWAP_LIMIT_MB within
# this time. A judgement, not a measurement: a short spike passes, and a minute of it hurts the other work on this Mac. The
# builds whose level was recorded stayed at 1. Level 2 alone never stops the step.
WINDOW_SECONDS="${GOAT2_FAT_LTO_WINDOW_SECONDS:-60}"
# About twice the most that swap grew in a build that finished well: 1.9 GB, within 30 s.
SWAP_LIMIT_MB=4096
POLL_SECONDS="${GOAT2_FAT_LTO_POLL_SECONDS:-5}"
# The thin fallback runs because memory is short. Measured peak and time: 25.5 GB and 149 s with 15 jobs, 14.6 GB and 255 s
# with 4, 13.2 GB and 469 s with 2. The binary has the same size each time.
FALLBACK_JOBS=4
# timeout-minutes of desktop_mac in goat2-release.yml (build-mac-host.test.ts compares them).
JOB_LIMIT_MINUTES=200
# What must be left of it to start the fallback: 10 for the build (255 s), 21 for dsymutil on a thin host (518 s) and 15 for
# the rest of the job (12 to 14 in three nightlies). The release Mac took up to 2.4 times as long as the measuring Mac.
FALLBACK_MINUTES=46

channel='' gate_only='' waited=0
extra=()
while [ "$#" -gt 0 ]; do
  case $1 in
    --channel) [ "$#" -ge 2 ] || { echo "build-mac-host.sh: --channel needs a value" >&2; exit 2; }; channel=$2; shift 2 ;;
    --gate-only) gate_only=1; shift ;;
    --waited) [[ "${2:-}" =~ ^[0-9]{1,6}$ ]] || { echo "build-mac-host.sh: --waited needs whole seconds" >&2; exit 2; }; waited=$((10#$2)); shift 2 ;;
    --) shift; extra=("$@"); break ;;
    *) echo "build-mac-host.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
case $channel in nightly | stable) ;; *) echo "build-mac-host.sh: --channel must be nightly or stable (got '$channel')" >&2; exit 2 ;; esac

# 1, 2 or 4, or "unknown", which counts as not normal.
pressure_level() {
  local level
  level="$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || true)"
  case $level in 1 | 2 | 4) echo "$level" ;; *) echo unknown ;; esac
}
swap_used_mb() { sysctl -n vm.swapusage 2>/dev/null | awk '{ for (i = 1; i < NF; i++) if ($i == "used") { printf "%d", $(i + 2); found = 1 } } END { if (!found) printf "0" }'; }
free_percent() { memory_pressure -Q 2>/dev/null | awk '/free percentage/ { gsub("%", "", $NF); printf "%d", $NF; found = 1 } END { if (!found) printf "-1" }'; }
common=(--release --locked -p goat2-host --bin goat2-host ${extra[@]+"${extra[@]}"})

# A goat2-host of an earlier build must never be taken for this one.
rm -f target/release/goat2-host target/release/goat2-host.form

# report_form <fat|thin-fallback> <words>: which goat2-host this build ships, in the log, in the GitHub job summary and in
# goat2-host.form.
report_form() {
  local line size
  size="$(wc -c < target/release/goat2-host | tr -d ' ')"
  echo "$1 $size" > target/release/goat2-host.form
  line="goat2-host: $2, $size bytes before signing"
  echo "$line"
  [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $line" >> "$GITHUB_STEP_SUMMARY"
}

# job_minutes: how long this GitHub job has run, "unknown", or nothing outside GitHub Actions. The runner empties its temp
# folder for each job, and the first step makes the folder of the event file there. The file itself is new in every step.
job_minutes() {
  local born now
  [ "${GITHUB_ACTIONS:-}" = true ] || return 0
  now="$(date +%s)"
  born="$(stat -f %B "$(dirname "${GITHUB_EVENT_PATH:-/nonexistent/event.json}")" 2>/dev/null || true)"
  if [[ "$born" =~ ^[1-9][0-9]*$ ]] && [ "$born" -le "$now" ]; then echo $(((now - born) / 60)); else echo unknown; fi
}

# thin_or_fail <why>: what happens without fat LTO. The one place where the channels differ.
thin_or_fail() {
  local ran
  if [ "$channel" != nightly ]; then
    echo "::error::goat2-host was not built with fat LTO: $1. Stable does not ship the thin build: run it again when this Mac is less busy." >&2
    exit 1
  fi
  if [ -n "$gate_only" ]; then
    echo "::warning::The first step starts although $1. The goat2-host step decides again about fat LTO."
    exit 0
  fi
  ran="$(job_minutes)"
  if [ "$ran" = unknown ]; then
    echo "::warning::The start of this job is unknown, so the time left for the thin build is not checked."
  elif [ -n "$ran" ] && [ $((ran + FALLBACK_MINUTES)) -gt "$JOB_LIMIT_MINUTES" ]; then
    echo "::error::goat2-host was not built: $1, and too little time is left for the thin build. The job has run $ran of $JOB_LIMIT_MINUTES minutes, and the thin build with the rest of the job needs about $FALLBACK_MINUTES. Run it again when this Mac is less busy." >&2
    exit 1
  fi
  echo "::warning::goat2-host is built with thin LTO: $1. This Nightly works, but its goat2-host is larger."
  cargo build -j "$FALLBACK_JOBS" "${common[@]}"
  report_form thin-fallback "thin LTO, the fallback because $1"
  exit 0
}

start_level="$(pressure_level)"
echo "${gate_only:+before the first step of }goat2-host with fat LTO: memory pressure level $start_level, $(free_percent)% free, swap $(swap_used_mb) MB"
SECONDS=0
while [ "$(pressure_level)" != 1 ]; do
  [ $((waited + SECONDS)) -lt "$WAIT_SECONDS" ] || thin_or_fail "memory pressure did not become normal within $WAIT_SECONDS s (level $(pressure_level))"
  sleep "$POLL_SECONDS"
done
[ "$start_level" = 1 ] || echo "memory pressure is normal after $SECONDS s"
[ -z "$gate_only" ] || exit 0

build=''
# end_build <seconds>: ends the process group of the fat build, by force when it still runs after so long. $! stands in
# for the moment after the start in which build is not set yet.
end_build() {
  local left=$1 group="${build:-${!:-}}"
  [ -n "$group" ] && kill -TERM -- "-$group" 2>/dev/null || return 0
  while [ "$left" -gt 0 ] && kill -0 -- "-$group" 2>/dev/null; do sleep 1; left=$((left - 1)); done
  kill -KILL -- "-$group" 2>/dev/null || true
}
# cancelled <status>: a signal ends the script here, also while it is ending the build for memory. It never goes on to the
# thin build. Short, because GitHub ends a cancelled job by force after about 10 seconds. It sends INT and then TERM, so
# more signals are ignored meanwhile.
cancelled() {
  trap '' INT TERM
  trap - EXIT
  end_build 2
  echo "::error::The goat2-host build was cancelled." >&2
  exit "$1"
}
trap 'end_build 2' EXIT
trap 'cancelled 130' INT
trap 'cancelled 143' TERM

# Its own process group (set -m), so that stopping it also ends the rustc below cargo and the compiler wrapper.
set -m
cargo rustc "${common[@]}" -- -C lto=fat &
build=$!
set +m

SECONDS=0
start_swap="$(swap_used_mb)"
max_swap=$start_swap max_level=1 low_free=100 critical_since='' stop=''
times=() swaps=()
while kill -0 "$build" 2>/dev/null; do
  level="$(pressure_level)" swap="$(swap_used_mb)" free="$(free_percent)" now=$SECONDS
  case $level in 2 | 4) [ "$level" -le "$max_level" ] || max_level=$level ;; esac
  [ "$swap" -le "$max_swap" ] || max_swap=$swap
  if [ "$free" -ge 0 ] && [ "$free" -lt "$low_free" ]; then low_free=$free; fi
  if [ "$level" = 4 ]; then
    [ -n "$critical_since" ] || critical_since=$now
    [ $((now - critical_since)) -lt "$WINDOW_SECONDS" ] || stop="memory pressure stayed critical for $WINDOW_SECONDS s"
  else
    critical_since=''
  fi
  # The samples of the last window, oldest first.
  times+=("$now") swaps+=("$swap")
  while [ $((now - times[0])) -gt "$WINDOW_SECONDS" ]; do times=("${times[@]:1}") swaps=("${swaps[@]:1}"); done
  for before in "${swaps[@]}"; do
    [ $((swap - before)) -le "$SWAP_LIMIT_MB" ] || stop="swap grew by more than $SWAP_LIMIT_MB MB within $WINDOW_SECONDS s"
  done
  if [ -n "$stop" ]; then
    end_build 10
    break
  fi
  sleep "$POLL_SECONDS"
done
status=0
wait "$build" || status=$?
trap - EXIT INT TERM
echo "goat2-host with fat LTO: $SECONDS s, memory pressure level $start_level at the start and $max_level at most, swap grew by $((max_swap - start_swap)) MB, lowest free share $low_free%"
[ -z "$stop" ] || thin_or_fail "$stop"
[ "$status" = 0 ] || { echo "goat2-host did not build with fat LTO (cargo exit $status)" >&2; exit "$status"; }
report_form fat "fat LTO"
