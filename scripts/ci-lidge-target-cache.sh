#!/usr/bin/env bash
# Configures a bounded, slot-local Cargo target directory for self-hosted `lidge` CI runners so `lidge` jobs
# keep warm local Rust dependencies on disk without uploading gigabytes to GitHub's shared 10 GB Actions cache
# (which otherwise LRU-evicts native Windows release caches).
#
# Slot isolation:
# - Each `lidge` JIT runner slot has its own persistent `$HOME` and runs one job at a time (ci.yml).
# - As defense in depth, we probe `$target_dir/.cargo-lock` with non-blocking `flock`; if another process holds
#   the lock (only possible if two runners ever shared `$HOME`), we fall back to `$RUNNER_TEMP/cargo-target`.
#
# Disk safety (aligned with AGENTS.md disk/cache budgets):
# - Always clears ephemeral per-job subdirectories (`tmp`, `cargo-timings`, `wire-report`, `screen-cell-helper`).
# - Wipes `$target_dir` if free disk space on `$HOME` drops below `GOAT_LIDGE_MIN_FREE_GB` (default 40 GiB).
# - Soft-prunes old artifacts (> `GOAT_LIDGE_TARGET_MAX_AGE_DAYS`, default 3 days) and per-commit non-library test
#   executables in `debug/deps` when size exceeds `GOAT_LIDGE_TARGET_SOFT_MB` (default 6144 MiB), keeping compiled
#   dependency `.rlib`/`.rmeta`/`.so` artifacts warm.
# - Wipes `$target_dir` cleanly if size still exceeds `GOAT_LIDGE_TARGET_MAX_MB` (default 10240 MiB).

set -euo pipefail

min_free_gb="${GOAT_LIDGE_MIN_FREE_GB:-40}"
soft_mb="${GOAT_LIDGE_TARGET_SOFT_MB:-6144}"
max_mb="${GOAT_LIDGE_TARGET_MAX_MB:-10240}"
max_age_days="${GOAT_LIDGE_TARGET_MAX_AGE_DAYS:-3}"
fallback_dir="${RUNNER_TEMP:-/tmp}/cargo-target"

emit_target_dir() {
  local dir="$1"
  mkdir -p "$dir"
  if [ -n "${GITHUB_ENV:-}" ]; then
    # discipline-allow: no-disk-rule-break each lidge JIT slot has an exclusive persistent HOME (never shared across concurrent jobs)
    printf 'CARGO_TARGET_DIR=%s\n' "$dir" >> "$GITHUB_ENV"
  else
    # discipline-allow: no-disk-rule-break dry-run output when invoked outside GitHub Actions
    printf 'CARGO_TARGET_DIR=%s\n' "$dir"
  fi
}

free_gb_for() {
  if [ -n "${GOAT_LIDGE_FREE_GB_OVERRIDE:-}" ]; then
    printf '%s\n' "$GOAT_LIDGE_FREE_GB_OVERRIDE"
    return
  fi
  df -Pk "$1" | awk 'NR==2 { printf "%d\n", int($4 / 1048576) }'
}

size_mb_for() {
  local dir="$1"
  if [ ! -d "$dir" ]; then
    echo 0
    return
  fi
  du -sm "$dir" | awk '{ print $1 }'
}

if [ -z "${HOME:-}" ] || [ "$HOME" = "/" ] || [ ! -d "$HOME" ] || [ ! -w "$HOME" ]; then
  echo "::warning::lidge target cache: HOME '${HOME:-}' is unavailable; using job-local $fallback_dir"
  emit_target_dir "$fallback_dir"
  exit 0
fi

target_dir="${GOAT_LIDGE_TARGET_DIR:-$HOME/.cache/goat-ci-target}"
mkdir -p "$target_dir"

# Defense in depth: verify no concurrent Cargo process holds this slot's lock.
if command -v flock >/dev/null 2>&1 && [ -e "$target_dir/.cargo-lock" ]; then
  if ! flock -n "$target_dir/.cargo-lock" true 2>/dev/null; then
    echo "::warning::lidge target cache: $target_dir/.cargo-lock is held by another process; using job-local $fallback_dir"
    emit_target_dir "$fallback_dir"
    exit 0
  fi
fi

# Always clear per-job ephemeral directories so Go oracles, timings and helper builds never accumulate.
rm -rf \
  "$target_dir/tmp" \
  "$target_dir/cargo-timings" \
  "$target_dir/wire-report" \
  "$target_dir/screen-cell-helper"

free_gb="$(free_gb_for "$HOME")"
size_mb="$(size_mb_for "$target_dir")"
action="kept"

if [ "$free_gb" -lt "$min_free_gb" ]; then
  echo "::notice::lidge target cache: free space ${free_gb} GiB < ${min_free_gb} GiB floor; clearing $target_dir (was ${size_mb} MiB)"
  rm -rf "$target_dir"
  mkdir -p "$target_dir"
  size_mb=0
  action="wiped-low-disk"
elif [ "$size_mb" -gt "$soft_mb" ]; then
  # Soft prune: drop stale build units (> max_age_days) and per-commit test binaries while keeping dep .rlib/.rmeta/.so warm.
  for sub in \
    "$target_dir/debug/deps" \
    "$target_dir/debug/build" \
    "$target_dir/x86_64-pc-windows-msvc/debug/deps" \
    "$target_dir/x86_64-pc-windows-msvc/debug/build"; do
    if [ -d "$sub" ]; then
      find "$sub" -mindepth 1 -maxdepth 2 -mtime "+$max_age_days" -exec rm -rf -- {} + 2>/dev/null || true
    fi
  done
  if [ -d "$target_dir/debug/deps" ]; then
    find "$target_dir/debug/deps" -maxdepth 1 -type f -perm /111 \
      ! -name '*.so' ! -name '*.rlib' ! -name '*.rmeta' ! -name '*.d' ! -name '*.o' ! -name '*.a' ! -name '*.rcgu.*' \
      -delete 2>/dev/null || true
  fi
  size_mb="$(size_mb_for "$target_dir")"
  action="pruned"
  if [ "$size_mb" -gt "$max_mb" ]; then
    echo "::notice::lidge target cache: ${size_mb} MiB still > ${max_mb} MiB hard cap after prune; clearing $target_dir"
    rm -rf "$target_dir"
    mkdir -p "$target_dir"
    size_mb=0
    action="wiped-over-cap"
  fi
fi

echo "lidge target cache: dir=$target_dir action=$action size=${size_mb}MiB free=${free_gb}GiB (soft=${soft_mb}MiB max=${max_mb}MiB floor=${min_free_gb}GiB)"
emit_target_dir "$target_dir"
