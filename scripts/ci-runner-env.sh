#!/usr/bin/env bash
# Sizes one CI job's worker counts from the machine it runs on (issue #6777): CARGO_BUILD_JOBS, RUST_TEST_THREADS,
# VITEST_MAX_WORKERS and GOMAXPROCS. The self-hosted lidge box serves several runner slots at once, and every job used to
# take 8 workers, so a full run asked for several times the box's cores and load-dependent tests missed their deadlines.
#
#   scripts/ci-runner-env.sh              print the values, and append them to $GITHUB_ENV when it is set
#   scripts/ci-runner-env.sh --self-test  check the arithmetic and the refusals
#
# Inputs (an empty value counts as unset, which is what an undefined repository variable expands to):
#   LIDGE_RUNNER_SLOTS     jobs the box serves at once (default 14, see ci.yml "The box's 32 cores serve up to 14 jobs")
#   CI_CARGO_BUILD_JOBS, CI_RUST_TEST_THREADS, CI_VITEST_MAX_WORKERS, CI_GOMAXPROCS
#                          fixed values that replace the computed ones
#
# Arithmetic, per slot:
#   compile workers = 2 x vCPUs / slots, at most 1 per 1.5 GiB of the slot's RAM, between 1 and 8
#   test workers    = 1.5 x vCPUs / slots, at most 1 per 1 GiB of the slot's RAM, between 1 and 8 (Vitest: at most 6)
# Slots are rarely all busy in the same second, so both ask for more than an even share. Tests ask for less than
# compilation because tests have deadlines. A cgroup CPU or memory limit already belongs to one slot, so it caps the
# result and is not divided again.

set -euo pipefail

DEFAULT_SLOTS=14
MAX_WORKERS=8
MAX_VITEST=6
COMPILE_MIB=1536
TEST_MIB=1024

fail() {
  echo "::error::ci-runner-env: $*" >&2
  exit 2
}

# positive_int <name> <value> <max>: a typo in a repository variable stops the job instead of being ignored.
positive_int() {
  [[ "$2" =~ ^[1-9][0-9]{0,2}$ ]] && [ "$2" -le "$3" ] || fail "$1 must be a whole number from 1 to $3"
}

min() { if [ "$1" -lt "$2" ]; then echo "$1"; else echo "$2"; fi; }
max() { if [ "$1" -gt "$2" ]; then echo "$1"; else echo "$2"; fi; }

# This process's cgroup v2 folder and its parents, nearest first (a limit on any of them applies).
cgroup_dirs() {
  local root="$1" rel
  rel="$(sed -n 's/^0:://p' "$root/proc/self/cgroup" 2>/dev/null | head -n1)"
  rel="${rel%/}"
  while [ -n "$rel" ] && [ "$rel" != "/" ]; do
    echo "$root/sys/fs/cgroup$rel"
    rel="${rel%/*}"
  done
  echo "$root/sys/fs/cgroup"
}

# Smallest cgroup CPU quota in whole vCPUs (rounded up), or nothing without a quota.
cgroup_cpus() {
  local dir quota period cpus best=""
  while IFS= read -r dir; do
    [ -r "$dir/cpu.max" ] || continue
    read -r quota period < "$dir/cpu.max" || true
    [[ "$quota" =~ ^[0-9]+$ && "$period" =~ ^[1-9][0-9]*$ ]] || continue
    cpus=$(max 1 $(((quota + period - 1) / period)))
    if [ -z "$best" ] || [ "$cpus" -lt "$best" ]; then best="$cpus"; fi
  done < <(cgroup_dirs "$1")
  echo "$best"
}

# Smallest cgroup memory limit in MiB, or nothing without a limit.
cgroup_mib() {
  local dir limit mib best=""
  while IFS= read -r dir; do
    [ -r "$dir/memory.max" ] || continue
    read -r limit < "$dir/memory.max" || true
    [[ "$limit" =~ ^[0-9]+$ ]] || continue
    mib=$((limit / 1048576))
    if [ -z "$best" ] || [ "$mib" -lt "$best" ]; then best="$mib"; fi
  done < <(cgroup_dirs "$1")
  echo "$best"
}

# compute <vcpus> <ram MiB> <slots> <cgroup vcpus or ""> <cgroup MiB or "">: "<compile> <tests> <vitest> <go>"
compute() {
  local cpus="$1" ram="$2" slots="$3" quota="$4" limit="$5" slot_ram compile tests cap
  slot_ram=$((ram / slots))
  [ -z "$limit" ] || slot_ram=$(min "$slot_ram" "$limit")
  cap=$(min "$MAX_WORKERS" "$cpus")
  [ -z "$quota" ] || cap=$(min "$cap" "$quota")
  compile=$(max 1 "$(min "$cap" "$(min $((cpus * 2 / slots)) $((slot_ram / COMPILE_MIB)))")")
  tests=$(max 1 "$(min "$cap" "$(min $((cpus * 3 / (slots * 2))) $((slot_ram / TEST_MIB)))")")
  echo "$compile $tests $(min "$tests" "$MAX_VITEST") $tests"
}

run() {
  local root="${CI_RUNNER_ENV_ROOT:-}" cpus ram_kib slots compile tests vitest go name value
  slots="${LIDGE_RUNNER_SLOTS:-$DEFAULT_SLOTS}"
  positive_int LIDGE_RUNNER_SLOTS "$slots" 256
  for name in CI_CARGO_BUILD_JOBS CI_RUST_TEST_THREADS CI_VITEST_MAX_WORKERS CI_GOMAXPROCS; do
    value="${!name:-}"
    [ -z "$value" ] || positive_int "$name" "$value" 256
  done

  cpus="$(nproc)"
  ram_kib="$(awk '/^MemTotal:/ { print $2 }' "$root/proc/meminfo")"
  [[ "$cpus" =~ ^[1-9][0-9]*$ ]] || fail "nproc gave no vCPU count"
  [[ "$ram_kib" =~ ^[1-9][0-9]*$ ]] || fail "/proc/meminfo has no MemTotal"

  read -r compile tests vitest go < <(compute "$cpus" $((ram_kib / 1024)) "$slots" "$(cgroup_cpus "$root")" "$(cgroup_mib "$root")")
  compile="${CI_CARGO_BUILD_JOBS:-$compile}"
  tests="${CI_RUST_TEST_THREADS:-$tests}"
  vitest="${CI_VITEST_MAX_WORKERS:-$vitest}"
  go="${CI_GOMAXPROCS:-$go}"

  echo "ci-runner-env: vcpus=$cpus ram=$((ram_kib / 1048576))GiB slots=$slots"
  printf '%s\n' "CARGO_BUILD_JOBS=$compile" "RUST_TEST_THREADS=$tests" "VITEST_MAX_WORKERS=$vitest" "GOMAXPROCS=$go" |
    tee -a "${GITHUB_ENV:-/dev/null}"
}

self_test() {
  local failures=0 tmp out
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064 # the path is fixed now on purpose
  trap "rm -rf '$tmp'" EXIT

  check() { # <label> <expected> <actual>
    if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: expected '$2', got '$3'"; failures=$((failures + 1)); fi
  }
  # run_with <VAR=value>...: this script in a clean environment with a fake 32-vCPU, 128 GiB machine.
  run_with() {
    env -i PATH="$tmp/bin:$PATH" CI_RUNNER_ENV_ROOT="$tmp/root" GITHUB_ENV="$tmp/env" "$@" bash "${BASH_SOURCE[0]}" 2>&1
  }

  check "32 vCPUs, 128 GiB, 14 slots" "4 3 3 3" "$(compute 32 131072 14 "" "")"
  check "32 vCPUs, 128 GiB, 8 slots" "8 6 6 6" "$(compute 32 131072 8 "" "")"
  check "one slot stops at the caps" "8 8 6 8" "$(compute 64 262144 1 "" "")"
  check "4 vCPUs, 16 GiB, one slot" "4 4 4 4" "$(compute 4 16384 1 "" "")"
  check "little RAM limits compile workers first" "2 3 3 3" "$(compute 32 43008 14 "" "")"
  check "more slots than vCPUs still gives one worker" "1 1 1 1" "$(compute 4 8192 14 "" "")"
  check "a cgroup CPU quota is a cap, not divided" "2 2 2 2" "$(compute 32 131072 14 2 "")"
  check "a cgroup memory limit is a cap, not divided" "2 3 3 3" "$(compute 32 131072 14 "" 3072)"

  mkdir -p "$tmp/bin" "$tmp/root/proc/self" "$tmp/root/sys/fs/cgroup/ci.slice/slot"
  printf '#!/bin/sh\necho 32\n' > "$tmp/bin/nproc"
  chmod +x "$tmp/bin/nproc"
  echo "MemTotal:       134217728 kB" > "$tmp/root/proc/meminfo"
  echo "0::/ci.slice/slot" > "$tmp/root/proc/self/cgroup"

  run_with > /dev/null
  check "writes GITHUB_ENV" "CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=3 VITEST_MAX_WORKERS=3 GOMAXPROCS=3" "$(paste -sd' ' "$tmp/env")"
  : > "$tmp/env"
  run_with LIDGE_RUNNER_SLOTS= CI_CARGO_BUILD_JOBS=12 CI_RUST_TEST_THREADS= CI_VITEST_MAX_WORKERS=2 CI_GOMAXPROCS=5 > /dev/null
  check "overrides win, empty means unset" "CARGO_BUILD_JOBS=12 RUST_TEST_THREADS=3 VITEST_MAX_WORKERS=2 GOMAXPROCS=5" "$(paste -sd' ' "$tmp/env")"

  : > "$tmp/env"
  echo "max 100000" > "$tmp/root/sys/fs/cgroup/ci.slice/slot/cpu.max"
  echo "200000 100000" > "$tmp/root/sys/fs/cgroup/ci.slice/cpu.max"
  echo "max" > "$tmp/root/sys/fs/cgroup/ci.slice/slot/memory.max"
  run_with > /dev/null
  check "a parent cgroup's quota applies" "CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2 VITEST_MAX_WORKERS=2 GOMAXPROCS=2" "$(paste -sd' ' "$tmp/env")"

  : > "$tmp/env"
  local bad
  for bad in LIDGE_RUNNER_SLOTS=0 LIDGE_RUNNER_SLOTS=eight CI_CARGO_BUILD_JOBS=-1 CI_GOMAXPROCS=999 "CI_VITEST_MAX_WORKERS=2 3"; do
    if out="$(run_with "$bad")"; then out="accepted"; else out="refused"; fi
    check "refuses $bad" "refused" "$out"
  done
  check "a refusal writes nothing" "" "$(cat "$tmp/env")"

  [ "$failures" -eq 0 ] || { echo "$failures failed" >&2; return 1; }
  echo "ci-runner-env self-test: all passed"
}

case "${1:-}" in
  "") run ;;
  --self-test) self_test ;;
  *) echo "usage: scripts/ci-runner-env.sh [--self-test]" >&2; exit 2 ;;
esac
