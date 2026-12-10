#!/usr/bin/env bash
# Free-space preflight for GOAT 2 builds (AGENTS.md "Worktrees, disk and caches" §4).
#
#   scripts/disk-preflight.sh            # check the volume holding the current repo
#   GOAT2_MIN_FREE_GB=60 scripts/disk-preflight.sh
#
# Exit 0: enough space (warns below GOAT2_WARN_FREE_GB). Exit 1: below GOAT2_MIN_FREE_GB, the caller
# must stop its heavy command and report. This script never deletes anything. It only creates
# empty `.metadata_never_index` markers so Spotlight skips build output.
set -u
# Rules come from origin/goat2, never from a stale checkout (scripts/lib/ops-fresh.sh).
if [ -f "$(dirname "$0")/lib/ops-fresh.sh" ]; then . "$(dirname "$0")/lib/ops-fresh.sh"; ops_fresh_guard "$0" "$@"; fi

# Git Bash or MSYS bash on Windows can start without HOME (only USERPROFILE is set), and set -u would stop at the
# first "$HOME". Use USERPROFILE then (cygpath when there is one, else forward slashes for MSYS 1.0), and export it
# for dev-machine-check.sh. With neither set, HOME stays empty and the marker steps below are skipped: the
# free-space check does not need a home folder.
if [ -z "${HOME:-}" ] && [ -n "${USERPROFILE:-}" ]; then
  HOME="$(cygpath -u "$USERPROFILE" 2>/dev/null || printf '%s' "$USERPROFILE" | tr '\\' '/')"
fi
export HOME="${HOME:-}"

min_gb="${GOAT2_MIN_FREE_GB:-40}"
warn_gb="${GOAT2_WARN_FREE_GB:-80}"
repo="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
host="$(hostname -s 2>/dev/null || hostname)"

# Available space on the volume that holds the repo, in GB (1e9 bytes).
avail_kb="$(df -Pk "$repo" | awk 'NR==2 {print $4}')"
if [ -z "$avail_kb" ]; then
  echo "disk-preflight: cannot read free space for $repo" >&2
  exit 1
fi
avail_gb=$(( avail_kb * 1024 / 1000000000 ))

# Spotlight markers (harmless, idempotent).
mark() { [ -d "$1" ] && [ ! -e "$1/.metadata_never_index" ] && : > "$1/.metadata_never_index"; }
mark "$repo/target"
if [ -n "$HOME" ]; then
  for d in "$HOME"/Developer/goat2 "$HOME"/Developer/goat2_*; do
    [ -d "$d/target" ] && mark "$d/target"
  done
  mark "$HOME/Developer/goat2_review"
  mkdir -p "$HOME/.cache/goat2/scratch" 2>/dev/null && mark "$HOME/.cache/goat2"
fi

report() {
  echo "disk-preflight: $host has ${avail_gb} GB free (refuse < ${min_gb}, warn < ${warn_gb})"
  echo "largest build folders on this machine (du counts kache clones again; df is the truth):"
  if [ -n "$HOME" ]; then
    for d in "$HOME"/Developer/goat2 "$HOME"/Developer/goat2_*; do
      [ -d "$d/target" ] && du -sk "$d/target" 2>/dev/null
    done | sort -rn | head -8 | awk '{printf "  %6.1f GB  %s\n", $1/1000000, $2}'
  fi
  if command -v kache >/dev/null 2>&1; then
    echo "kache:"; kache stats 2>/dev/null | sed -n '/^Storage/,/^  Index/p' | sed 's/^/  /'
  fi
  echo "free space: ask the owner (aside session queue), do not delete other lanes' folders or caches."
  echo "owner preview: kache clean --dry-run ; scripts/sweep-lane.sh --list"
}

if [ "$avail_gb" -lt "$min_gb" ]; then
  report >&2
  echo "disk-preflight: REFUSED: ${avail_gb} GB free on $host is below ${min_gb} GB" >&2
  exit 1
fi
if [ "$avail_gb" -lt "$warn_gb" ]; then
  report >&2
  echo "disk-preflight: WARNING: ${avail_gb} GB free on $host (below ${warn_gb} GB)" >&2
else
  echo "disk-preflight: ok, ${avail_gb} GB free on $host"
fi

# Leftover .dSYM bundles in this worktree's target/ (AGENTS.md section 1): dev and test builds make none, so any
# found here come from an older profile or a one-run debug opt-in. Report them; never delete (the lane cleans its
# own target once).
dsym_kb="$(find "$repo/target" -maxdepth 4 -name '*.dSYM' -type d -prune -exec du -sk {} + 2>/dev/null \
  | awk '{ n++; kb += $1 } END { if (n) print n, kb }')"
if [ -n "$dsym_kb" ]; then
  read -r dsym_n dsym_total <<<"$dsym_kb"
  size="$(awk -v kb="$dsym_total" 'BEGIN { if (kb >= 1000000) printf "%.1f GB", kb / 1000000; else printf "%.1f MB", kb / 1000 }')"
  noun="bundles"; [ "$dsym_n" -eq 1 ] && noun="bundle"
  echo "disk-preflight: WARNING: $dsym_n .dSYM $noun ($size) in $repo/target: dev builds make none (debug = false)," >&2
  echo "  so these are left over; remove them once with cargo clean in this worktree (its own target/ only)" >&2
fi

# Lane machines also need kache 2.4.0+ with its daemon and cache settings (AGENTS.md section 7);
# a heavy build stops here when they are missing (CI is exempt inside the check).
"$(dirname "$0")/dev-machine-check.sh" || exit 1
