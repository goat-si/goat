# shellcheck shell=bash
# Freshness guard for the machine ops scripts (dev-machine-check.sh, disk-preflight.sh, sweep-lane.sh). They run
# from a machine's ~/Developer/goat2 checkout, which can be far behind (owner 2026-12-04: one lane VM was 1,592 commits
# behind and demanded kache settings goat2 had changed since), so their rules always come from origin/goat2:
#
#   . "$(dirname "$0")/lib/ops-fresh.sh"; ops_fresh_guard "$0" "$@"
#
# fetches origin/goat2 (30 s at most; offline: warn and go on with this copy) and, when this script differs from
# origin/goat2's, runs origin/goat2's scripts/ (with its Cargo.toml) from a temporary folder instead, after one line
# "using origin/goat2 rules (checkout N commits behind)". It never changes the checkout. GOAT2_OPS_FRESH=1 runs this
# copy as it is (set for the copy it starts, and for work on these scripts themselves).
ops_fresh_guard() {
  [ -n "${GOAT2_OPS_FRESH:-}" ] && return 0
  local self dir repo rel name pid waited behind tmp rc cap="${GOAT2_OPS_FRESH_FETCH_SECONDS:-30}"
  dir="$(cd "$(dirname "$1")" 2>/dev/null && pwd -P)" || return 0
  name="$(basename "$1")"
  self="$dir/$name"
  repo="$(git -C "$dir" rev-parse --show-toplevel 2>/dev/null)" || return 0
  rel="${self#"$(cd "$repo" && pwd -P)"/}"
  [ "$rel" != "$self" ] || return 0
  git -C "$repo" remote get-url origin >/dev/null 2>&1 || return 0
  shift
  # A bounded fetch: macOS has no timeout(1). Every step tolerates failure, because callers run under set -e
  # (sweep-lane.sh): a killed fetch must end in the warning below, never in the caller's exit.
  git -C "$repo" fetch -q origin "+refs/heads/goat2:refs/remotes/origin/goat2" >/dev/null 2>&1 &
  pid=$!
  waited=0
  while kill -0 "$pid" 2>/dev/null; do
    if [ "$waited" -ge "$cap" ]; then
      pkill -P "$pid" 2>/dev/null || true   # git's own children (ssh, remote helpers) first
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
      pid=""
      break
    fi
    sleep 1
    waited=$((waited + 1))
  done
  if [ -z "$pid" ] || ! wait "$pid"; then
    echo "$name: could not fetch origin/goat2: using this checkout's rules" >&2
    return 0
  fi
  git -C "$repo" cat-file -e "origin/goat2:$rel" 2>/dev/null || return 0
  if git -C "$repo" show "origin/goat2:$rel" | cmp -s - "$self"; then return 0; fi
  behind="$(git -C "$repo" rev-list --count HEAD..origin/goat2 2>/dev/null || echo "?")"
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/goat2-ops-fresh.XXXXXX")" || return 0
  if ! git -C "$repo" archive origin/goat2 scripts Cargo.toml | tar -x -C "$tmp"; then
    rm -rf "$tmp"
    echo "$name: could not unpack origin/goat2's scripts: using this checkout's rules" >&2
    return 0
  fi
  echo "$name: using origin/goat2 rules (checkout $behind commits behind)" >&2
  rc=0
  GOAT2_OPS_FRESH=1 bash "$tmp/$rel" "$@" || rc=$?
  rm -rf "$tmp"
  exit "$rc"
}
