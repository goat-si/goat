#!/usr/bin/env bash
# Shared iOS Simulator lock wrapper for GOAT 2 native iOS lanes.
#
# SIMULATOR LOCK RULE:
# 1. Every simctl install, launch, boot, shutdown, erase, or appearance change on a shared GOAT Dev
#    device (GOAT Dev iPhone, GOAT Dev iPad) goes through this script.
# 2. Every Phone Use claimControl and device session on a shared GOAT Dev device goes through this script.
# 3. Never run 'xcrun simctl shutdown all' (another lane or the trunk keeper may have a device booted).
# 4. Shut down only a device you booted yourself, and never remove a lock you do not own.
# 5. All commands refuse while /tmp/goat2-sim-qa.lock exists (whoever holds it).
#
# Usage:
#   with-sim-lock.sh [--wait] [--timeout <seconds>] <owner-name> -- <command> [args...]
#   with-sim-lock.sh --check <owner-name>
#
# Environment overrides (for tests only; leave unset in normal lane runs):
#   GOAT_SIM_LOCK_DIR           Lock directory path (default: /tmp/goat2-sim.lock)
#   GOAT_SIM_QA_LOCK_DIR        QA lock path that blocks acquisition (default: /tmp/goat2-sim-qa.lock)
#   GOAT_SIM_LOCK_POLL_INTERVAL Poll interval in seconds for --wait (default: 0.25)
#
# Stale-lock note (this script never removes a lock it does not own and has no --force flag):
#   Before removing a stale /tmp/goat2-sim.lock by hand, check:
#   1. Read /tmp/goat2-sim.lock/owner (<owner-name> <pid> <start-time>) to see who took it and when.
#   2. Check whether <pid> is still alive on this Mac: ps -p <pid> -o pid,etime,comm
#   3. Check 'xcrun simctl list devices booted' and active GOAT threads for any running simulator
#      or Phone Use session belonging to that lane.
#   4. Confirm with the owning lane or coordinator before running 'rm -rf /tmp/goat2-sim.lock'.

set -euo pipefail

LOCK_DIR="${GOAT_SIM_LOCK_DIR:-/tmp/goat2-sim.lock}"
QA_LOCK_DIR="${GOAT_SIM_QA_LOCK_DIR:-/tmp/goat2-sim-qa.lock}"
POLL_INTERVAL="${GOAT_SIM_LOCK_POLL_INTERVAL:-0.25}"
OWNER_FILE="${LOCK_DIR}/owner"

usage() {
  cat >&2 <<'EOF'
Usage:
  with-sim-lock.sh [--wait] [--timeout <seconds>] <owner-name> -- <command> [args...]
  with-sim-lock.sh --check <owner-name>
EOF
}

validate_owner() {
  local owner="$1"
  case "$owner" in
    ""|*[[:space:]]*)
      printf 'with-sim-lock: invalid owner name (must be non-empty with no whitespace)\n' >&2
      exit 2
      ;;
  esac
}

read_holder() {
  local path="$1"
  local file=""
  if [ -f "${path}/owner" ]; then
    file="${path}/owner"
  elif [ -f "$path" ]; then
    file="$path"
  fi
  if [ -n "$file" ] && [ -r "$file" ]; then
    local content=""
    content="$(cat "$file" 2>/dev/null || true)"
    if [ -n "$content" ]; then
      printf '%s' "$content"
      return 0
    fi
  fi
  printf '(no owner file)'
}

# Parse arguments (Bash 3.2 compatible; no --force flag).
MODE="run"
WAIT_MODE=0
TIMEOUT=300
OWNER=""

if [ $# -eq 0 ]; then
  usage
  exit 2
fi

if [ "$1" = "--check" ]; then
  MODE="check"
  shift
  if [ $# -ne 1 ]; then
    usage
    exit 2
  fi
  OWNER="$1"
  validate_owner "$OWNER"
else
  FOUND_SEP=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --)
        shift
        FOUND_SEP=1
        break
        ;;
      --wait)
        WAIT_MODE=1
        shift
        ;;
      --timeout)
        if [ $# -lt 2 ]; then
          printf 'with-sim-lock: --timeout requires a non-negative integer (seconds)\n' >&2
          exit 2
        fi
        case "$2" in
          ""|*[!0-9]*)
            printf 'with-sim-lock: invalid --timeout value: %s\n' "$2" >&2
            exit 2
            ;;
        esac
        TIMEOUT="$2"
        shift 2
        ;;
      --help|-h)
        usage
        exit 0
        ;;
      -*)
        printf 'with-sim-lock: unknown option: %s\n' "$1" >&2
        usage
        exit 2
        ;;
      *)
        if [ -n "$OWNER" ]; then
          printf 'with-sim-lock: unexpected argument before --: %s\n' "$1" >&2
          usage
          exit 2
        fi
        OWNER="$1"
        shift
        ;;
    esac
  done

  if [ "$FOUND_SEP" -ne 1 ] || [ -z "$OWNER" ] || [ $# -eq 0 ]; then
    usage
    exit 2
  fi
  validate_owner "$OWNER"
fi

# --check mode: exit 0 only if QA lock is absent and LOCK_DIR is currently held by OWNER.
if [ "$MODE" = "check" ]; then
  if [ -e "$QA_LOCK_DIR" ]; then
    printf 'with-sim-lock: QA lock active at %s: %s\n' "$QA_LOCK_DIR" "$(read_holder "$QA_LOCK_DIR")" >&2
    exit 1
  fi
  if [ ! -d "$LOCK_DIR" ]; then
    printf 'with-sim-lock: lock %s is not held\n' "$LOCK_DIR" >&2
    exit 1
  fi
  if [ ! -f "$OWNER_FILE" ]; then
    printf 'with-sim-lock: lock %s has no owner file\n' "$LOCK_DIR" >&2
    exit 1
  fi
  FILE_OWNER=""
  IFS=' ' read -r FILE_OWNER _ < "$OWNER_FILE" || true
  if [ "$FILE_OWNER" = "$OWNER" ]; then
    exit 0
  fi
  printf 'with-sim-lock: lock %s is held by: %s (expected owner: %s)\n' \
    "$LOCK_DIR" "$(read_holder "$LOCK_DIR")" "$OWNER" >&2
  exit 1
fi

LOCK_HELD=0
CHILD_PID=""
SLEEP_PID=""

release_lock() {
  if [ "$LOCK_HELD" -ne 1 ]; then
    return 0
  fi
  LOCK_HELD=0

  if [ ! -d "$LOCK_DIR" ] || [ ! -f "$OWNER_FILE" ]; then
    printf 'with-sim-lock: warning: lock %s or owner file missing on release; leaving untouched\n' "$LOCK_DIR" >&2
    return 0
  fi

  local file_owner=""
  local file_pid=""
  IFS=' ' read -r file_owner file_pid _ < "$OWNER_FILE" || true

  if [ "$file_owner" = "$OWNER" ] && [ "$file_pid" = "$$" ]; then
    rm -f "$OWNER_FILE" "${OWNER_FILE}.tmp.$$" 2>/dev/null || true
    rmdir "$LOCK_DIR" 2>/dev/null || {
      printf 'with-sim-lock: warning: could not rmdir %s (unexpected files inside); leaving untouched\n' "$LOCK_DIR" >&2
    }
  else
    printf 'with-sim-lock: refusing to release %s: owner file mismatch (found: %s %s, expected: %s %s)\n' \
      "$LOCK_DIR" "${file_owner:-<empty>}" "${file_pid:-<empty>}" "$OWNER" "$$" >&2
  fi
}

on_signal() {
  local sig="$1"
  trap - INT TERM
  if [ -n "$SLEEP_PID" ] && kill -0 "$SLEEP_PID" 2>/dev/null; then
    kill "-$sig" "$SLEEP_PID" 2>/dev/null || true
    wait "$SLEEP_PID" 2>/dev/null || true
    SLEEP_PID=""
  fi
  if [ -n "$CHILD_PID" ] && kill -0 "$CHILD_PID" 2>/dev/null; then
    kill "-$sig" "$CHILD_PID" 2>/dev/null || true
    wait "$CHILD_PID" 2>/dev/null || true
    CHILD_PID=""
  fi
  release_lock
  if [ "$sig" = "INT" ]; then
    exit 130
  fi
  exit 143
}

trap 'release_lock' EXIT
trap 'on_signal INT' INT
trap 'on_signal TERM' TERM

SECONDS=0
while true; do
  if [ -e "$QA_LOCK_DIR" ]; then
    if [ "$WAIT_MODE" -ne 1 ]; then
      printf 'with-sim-lock: refused — QA lock active at %s: %s\n' \
        "$QA_LOCK_DIR" "$(read_holder "$QA_LOCK_DIR")" >&2
      exit 1
    fi
    if [ "$TIMEOUT" -gt 0 ] && [ "$SECONDS" -ge "$TIMEOUT" ]; then
      printf 'with-sim-lock: timed out after %ss waiting for QA lock %s: %s\n' \
        "$TIMEOUT" "$QA_LOCK_DIR" "$(read_holder "$QA_LOCK_DIR")" >&2
      exit 1
    fi
    sleep "$POLL_INTERVAL" &
    SLEEP_PID=$!
    set +e
    wait "$SLEEP_PID"
    set -e
    SLEEP_PID=""
    continue
  fi

  if mkdir "$LOCK_DIR" 2>/dev/null; then
    START_TIME="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
    printf '%s %s %s\n' "$OWNER" "$$" "$START_TIME" > "${OWNER_FILE}.tmp.$$"
    mv "${OWNER_FILE}.tmp.$$" "$OWNER_FILE"
    LOCK_HELD=1

    # Post-acquire double-check in case QA lock appeared concurrently.
    if [ -e "$QA_LOCK_DIR" ]; then
      release_lock
      if [ "$WAIT_MODE" -ne 1 ]; then
        printf 'with-sim-lock: refused — QA lock active at %s: %s\n' \
          "$QA_LOCK_DIR" "$(read_holder "$QA_LOCK_DIR")" >&2
        exit 1
      fi
      continue
    fi
    break
  fi

  if [ "$WAIT_MODE" -ne 1 ]; then
    printf 'with-sim-lock: refused — lock %s is held by: %s\n' \
      "$LOCK_DIR" "$(read_holder "$LOCK_DIR")" >&2
    exit 1
  fi

  if [ "$TIMEOUT" -gt 0 ] && [ "$SECONDS" -ge "$TIMEOUT" ]; then
    printf 'with-sim-lock: timed out after %ss waiting for %s (held by: %s)\n' \
      "$TIMEOUT" "$LOCK_DIR" "$(read_holder "$LOCK_DIR")" >&2
    exit 1
  fi

  sleep "$POLL_INTERVAL" &
  SLEEP_PID=$!
  set +e
  wait "$SLEEP_PID"
  set -e
  SLEEP_PID=""
done

# Run the guarded command while keeping traps responsive to INT/TERM and preserving stdin.
if [ -r /dev/fd/0 ] || [ -t 0 ]; then
  exec 3<&0
else
  exec 3</dev/null
fi
"$@" <&3 3<&- &
CHILD_PID=$!
exec 3<&-

set +e
wait "$CHILD_PID"
CMD_STATUS=$?
set -e
CHILD_PID=""

exit "$CMD_STATUS"
