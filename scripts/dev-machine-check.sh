#!/usr/bin/env bash
# Lane-machine tool check (AGENTS.md section 7): kache 2.4.0+ with kache-engine, its daemon running
# and the [cache] settings every lane machine uses. kache is a tool of the lane machines, not a
# dependency of the product: nothing in the repo names it, and CI (CI set) builds without it.
#
#   scripts/dev-machine-check.sh     exit 0 = ok; exit 1 = something is missing (printed, with the
#                                     commands to fix it); a heavy build must stop and the owner fix it
#
# Called by scripts/disk-preflight.sh and by scripts/build-dev-app.sh on the build host. It only reads:
# it never edits ~/.cargo/config.toml or the kache config (those are the owner's, AGENTS.md section 7).
set -u
# Rules come from origin/goat2, never from a stale checkout (scripts/lib/ops-fresh.sh).
if [ -f "$(dirname "$0")/lib/ops-fresh.sh" ]; then . "$(dirname "$0")/lib/ops-fresh.sh"; ops_fresh_guard "$0" "$@"; fi

host="$(hostname -s 2>/dev/null || hostname)"
if [ -n "${CI:-}" ]; then
  echo "dev-machine-check: CI ($host): kache is not required"
  exit 0
fi

min_version="2.4.0"
missing=()
fixes=()
add() { missing+=("$1"); [ -n "${2:-}" ] && fixes+=("$2"); }

# a >= b for dotted versions (numeric per part).
version_ge() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    split(a, x, "."); split(b, y, ".")
    for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 0; if (x[i] + 0 < y[i] + 0) exit 1 }
    exit 0
  }'
}

version=""
if ! command -v kache >/dev/null 2>&1; then
  add "kache is not installed" "cargo install kache --locked && kache init && kache daemon install"
else
  version="$(kache --version 2>/dev/null | awk '{print $2}')"
  if [ -z "$version" ]; then
    add "kache --version gave no version" "cargo install kache --locked --force"
  elif [ "${version%%.*}" = "1" ]; then
    add "kache $version is 1.x: 1.x runs dsymutil and floods target/ with .dSYM bundles" "cargo install kache --locked --force"
  elif ! version_ge "$version" "$min_version"; then
    add "kache $version is older than $min_version" "cargo install kache --locked --force"
  fi
  # kache-engine must come with this kache: beside the kache PATH finds, or beside the binary it
  # links to (an engine from another installation elsewhere on PATH does not count).
  kache_path="$(command -v kache)"
  kache_real="$kache_path"
  while [ -L "$kache_real" ]; do
    link="$(readlink "$kache_real")"
    case "$link" in /*) kache_real="$link" ;; *) kache_real="$(dirname "$kache_real")/$link" ;; esac
  done
  if [ ! -x "$(dirname "$kache_path")/kache-engine" ] && [ ! -x "$(dirname "$kache_real")/kache-engine" ]; then
    add "kache-engine is not beside $kache_path (it comes with kache 2.x)" "cargo install kache --locked --force"
  fi
  daemon_running() { kache daemon status --json 2>/dev/null | grep -q '"daemon_running": *true'; }
  if ! daemon_running; then
    # On hosts without a login service (the cc VMs have no systemd user session) the daemon exits to reload its
    # config whenever ~/.config/kache/config.toml changes and nothing brings it back (cc-08, 2026-12-04). Start it
    # once; "kache daemon start" waits until it is ready. Never installs a service or edits config.
    if kache daemon start >/dev/null 2>&1 && daemon_running; then
      echo "dev-machine-check: the kache daemon was not running on $host: started the kache daemon (kache daemon start)"
    else
      add "the kache daemon is not running (kache daemon start did not bring it up)" "kache daemon install && kache daemon start"
    fi
  fi

  # [cache] settings: exact values, or a size that only has to be set (it differs per machine).
  config="$(kache config list 2>/dev/null || true)"
  value() { printf '%s\n' "$config" | sed -n "s/^cache\.$1 = //p" | head -1 | tr -d '"'; }
  for exact in "auto_clean_superseded_executables=2" "auto_clean_unused_units_days=3" \
    "auto_recover_targets=true" "auto_clean_orphaned_targets=true"; do
    key="${exact%%=*}"; want="${exact#*=}"; have="$(value "$key")"
    if [ "$have" != "$want" ]; then
      add "kache cache.$key is '${have:-unset}', must be $want" "kache config set cache.$key $want"
    fi
  done
  for sized in "local_max_size=30GiB" "auto_recover_min_free_bytes=40GiB"; do
    key="${sized%%=*}"; example="${sized#*=}"
    if [ -z "$(value "$key")" ]; then
      add "kache cache.$key is not set" "kache config set cache.$key \"$example\"   # size for this machine"
    fi
  done
fi

# Linux: goat2-host links OpenSSL through openssl-sys, which needs its headers through pkg-config. Without
# them a build fails half way, so a new machine fails here first (owner 2026-11-30).
if [ "$(uname -s)" = "Linux" ]; then
  if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists openssl; then
    add "pkg-config cannot find OpenSSL (openssl-sys needs libssl-dev, pkg-config and a C compiler)" \
      "sudo apt-get install -y libssl-dev pkg-config build-essential"
  fi
fi

if [ ${#missing[@]} -gt 0 ]; then
  echo "dev-machine-check: $host is not ready for GOAT 2 builds (AGENTS.md section 7):" >&2
  for m in "${missing[@]}"; do echo "  - $m" >&2; done
  if [ ${#fixes[@]} -gt 0 ]; then
    echo "fix (owner, once per machine; lanes never edit global config):" >&2
    printf '%s\n' "${fixes[@]}" | awk '!seen[$0]++ {print "  " $0}' >&2
  fi
  exit 1
fi
echo "dev-machine-check: ok, kache $version with its daemon and cache settings on $host"
