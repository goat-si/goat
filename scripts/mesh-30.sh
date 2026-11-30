#!/bin/sh
# mesh-30 in one command (PRD perf.md #14, "어떻게 잴지"; docs/parity/mesh-30.md): builds the
# fake host, starts it with 30 machines and 10,000 cards, runs lane F's Playwright spec against it,
# samples the Chromium renderer CPU while the app is hidden, reads the host's metrics and the
# spec's JSON, and writes RESULT.md and RESULT.json under --out. Exits nonzero on any failed gate,
# and fails (never passes) when the spec is missing. Also the CI hook. No model calls.
#
# Usage: scripts/mesh-30.sh [--work DIR] [--out DIR] [--host fake|real] [--observer-only] [--churn-every-ms N] [--batch-ms N]
#   --work DIR  this run's scratch folder: DIR/run is replaced on each run
#               (default ~/.cache/goat2/scratch/goat2_parity/mesh30; a reviewer passes its own)
#   --out DIR   where RESULT.md, RESULT.json and the raw inputs go
#               (default <work>/result)
#   --host      fake (default): goat2-parity-mesh-host. real --observer-only runs phase 2 slice A1;
#               real without --observer-only is reserved for slice B.
# Environment: MESH30_PLAYWRIGHT_CONFIG (Playwright config, relative to apps/web; default
# playwright.mesh-30.config.ts when that file exists); MESH30_TIMEOUT_SECS (default 900: the
# Playwright run is stopped, with every browser process under it, and fails after that).
set -eu
cd "$(dirname "$0")/.."
repo=$PWD

work="$HOME/.cache/goat2/scratch/goat2_parity/mesh30"
out=""
host_mode=fake
host_args=""
observer_only=0
while [ $# -gt 0 ]; do
  case "$1" in
    --work) work=$2; shift 2 ;;
    --out) out=$2; shift 2 ;;
    --host) host_mode=$2; shift 2 ;;
    --observer-only) observer_only=1; shift ;;
    --churn-every-ms|--batch-ms) host_args="$host_args $1 $2"; shift 2 ;;
    -h|--help) sed -n '2,18p' "$0"; exit 0 ;;
    *) echo "mesh-30: unknown argument $1" >&2; exit 2 ;;
  esac
done
if [ -z "$out" ]; then out="$work/result"; fi

web=apps/web
spec=e2e/mesh-30.spec.ts
case "$host_mode" in
  fake) ;;
  real)
    if [ "$observer_only" -ne 1 ]; then echo "mesh-30: --host real without --observer-only is slice B" >&2; exit 2; fi
    scripts/disk-preflight.sh
    cargo build -p goat2-parity --bin goat2-parity-mesh-host -p goat2-host --bins
    case "$work" in /*) ;; *) work="$repo/$work" ;; esac
    case "$out" in /*) ;; *) out="$repo/$out" ;; esac
    scratch="$work/run"
    # Scratch is overwritten, never accumulated (AGENTS.md section 2), as in fake mode.
    rm -rf "$scratch"
    mkdir -p "$scratch" "$out"
    bin="$repo/target/debug/goat2-parity-mesh-host"
    "$bin" real-observer "$scratch" "$out" &
    observer_pid=$!
    # shellcheck disable=SC2329
    cleanup_real() { "$bin" kill-tree --root-pid "$observer_pid" >/dev/null 2>&1 || true; }
    trap cleanup_real INT TERM EXIT
    result=0
    wait "$observer_pid" || result=$?
    trap - INT TERM EXIT
    exit "$result"
    ;;
  *) echo "mesh-30: --host must be fake or real" >&2; exit 2 ;;
esac
if [ ! -f "$web/$spec" ]; then
  echo "mesh-30 spec missing: $web/$spec (lane F, branch goat2_ui_mesh30); nothing was measured" >&2
  exit 1
fi

scripts/disk-preflight.sh
cargo build -q -p goat2-parity --bin goat2-parity-mesh-host
bin="${CARGO_TARGET_DIR:-target}/debug/goat2-parity-mesh-host"
case "$bin" in /*) ;; *) bin="$repo/$bin" ;; esac

# Scratch is overwritten, never accumulated (AGENTS.md section 2).
case "$work" in /*) ;; *) work="$repo/$work" ;; esac
scratch="$work/run"
rm -rf "$scratch"
mkdir -p "$scratch" "$out"
case "$out" in /*) ;; *) out="$repo/$out" ;; esac

host_pid=""
sampler_pid=""
pw_pid=""
# shellcheck disable=SC2329 # run by the trap below
cleanup() {
  # Playwright's browsers are its descendants: stop the whole tree, never only pnpm.
  if [ -n "$pw_pid" ]; then "$bin" kill-tree --root-pid "$pw_pid" >/dev/null 2>&1 || true; fi
  for pid in $sampler_pid $host_pid; do kill "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT INT TERM

# Host start is pluggable: phase 2 adds start_real_host, which sets the same variables.
start_fake_host() {
  # shellcheck disable=SC2086 # host_args is a list of flags
  "$bin" serve $host_args >"$scratch/host.out" 2>"$scratch/host.err" &
  host_pid=$!
  waited=0
  while [ ! -s "$scratch/host.out" ]; do
    if ! kill -0 "$host_pid" 2>/dev/null; then
      echo "mesh-30: the fake host exited before it was ready:" >&2
      cat "$scratch/host.err" >&2
      exit 1
    fi
    waited=$((waited + 1))
    if [ "$waited" -gt 600 ]; then echo "mesh-30: the fake host was not ready within 60 s" >&2; exit 1; fi
    sleep 0.1
  done
  ready=$(head -n 1 "$scratch/host.out")
  host_url=$(field wsUrl)
  host_token=$(field token)
  host_control=$(field controlUrl)
}
field() { printf '%s' "$ready" | sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p"; }
start_fake_host
echo "mesh-30: $host_mode host ready at $host_url (control $host_control)"

config="${MESH30_PLAYWRIGHT_CONFIG:-}"
if [ -z "$config" ] && [ -f "$web/playwright.mesh-30.config.ts" ]; then config=playwright.mesh-30.config.ts; fi
set -- pnpm --filter @goat2/web exec playwright test "$spec"
if [ -n "$config" ]; then set -- "$@" --config "$config"; fi

MESH30_HOST_URL=$host_url MESH30_TOKEN=$host_token MESH30_CONTROL=$host_control \
  MESH30_OUT="$scratch/spec.json" "$@" >"$scratch/playwright.log" 2>&1 &
pw_pid=$!
"$bin" sample-cpu --root-pid "$pw_pid" --host-pid "$host_pid" --control "$host_control" \
  --out "$scratch/cpu.json" 2>"$scratch/sampler.err" &
sampler_pid=$!

timeout_secs=${MESH30_TIMEOUT_SECS:-900}
deadline=$(( $(date +%s) + timeout_secs ))
timed_out=0
while kill -0 "$pw_pid" 2>/dev/null; do
  if [ "$(date +%s)" -ge "$deadline" ]; then
    echo "mesh-30: the Playwright run passed $timeout_secs s; stopping it and every process under it" >&2
    "$bin" kill-tree --root-pid "$pw_pid" || true
    timed_out=1
    break
  fi
  sleep 1
done
spec_exit=0
wait "$pw_pid" || spec_exit=$?
if [ "$timed_out" -eq 1 ]; then spec_exit=124; fi
pw_pid=""
# A sampler that failed leaves a report marked incomplete, which the gate refuses.
wait "$sampler_pid" || echo "mesh-30: the CPU sampler failed (the CPU gate fails): $(cat "$scratch/sampler.err")" >&2
sampler_pid=""
curl -fsS "$host_control/metrics" >"$scratch/metrics.json" || echo "mesh-30: GET /metrics failed" >&2
kill "$host_pid" 2>/dev/null || true
wait "$host_pid" 2>/dev/null || true
host_pid=""

for f in metrics.json spec.json cpu.json playwright.log host.err; do
  if [ -f "$scratch/$f" ]; then cp "$scratch/$f" "$out/$f"; else rm -f "$out/$f"; fi
done
gate_exit=0
"$bin" gate --out "$out" --metrics "$out/metrics.json" --spec "$out/spec.json" --cpu "$out/cpu.json" \
  --spec-exit "$spec_exit" || gate_exit=$?
if [ "$spec_exit" -ne 0 ]; then
  echo "mesh-30: the Playwright spec exited $spec_exit (log: $out/playwright.log)" >&2
fi
# A run stopped by the timeout exits 124 whatever the gate found (RESULT.md is still written).
if [ "$timed_out" -eq 1 ]; then exit 124; fi
exit "$gate_exit"
