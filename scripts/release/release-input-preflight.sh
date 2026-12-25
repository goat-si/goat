#!/usr/bin/env bash
# Checks the inputs of a goat2-release.yml run in seconds, before anything else in its prepare job: the tag or the
# dispatch inputs, the publish variable and stable hold, and that the commit is on goat2. It reports every problem at
# once. prepare still checks the same things and more (CI, promotion, soak) and is the final word before any builder
# starts. This script only says it sooner, and refuses inputs prepare would silently ignore.
#
# Reads the environment prepare's "Validate release trigger and metadata" step reads (EVENT_NAME, REF_NAME, EVENT_SHA,
# INPUT_*, GOAT2_STABLE_HOLD, GH_TOKEN) and GOAT2_RELEASES_PUBLISH. Needs bash and gh. The one network call, the
# ancestry compare, ends after GOAT2_PREFLIGHT_API_SECONDS (default 3). Tests: release-input-preflight.test.ts.
set -uo pipefail

nightly_ver_re='^((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*))-nightly\.([0-9]{8}\.)?(0|[1-9][0-9]*)$'
nightly_tag_re='^goat2-v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-nightly\.([0-9]{8}\.)?(0|[1-9][0-9]*)$'
stable_ver_re='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'

started=$SECONDS
problems=0

# An input as it may appear in a message: one line of at most 80 printable characters that the runner does not read as
# a workflow command.
shown() {
  local text
  text="$(printf '%s' "$1" | LC_ALL=C tr -c '[:print:]' '?')"
  text="${text//::/: :}"
  text="${text//##[/# #[}"
  [ "${#text}" -le 80 ] || text="${text:0:80}..."
  printf '%s' "$text"
}

problem() {
  problems=$((problems + 1))
  echo "::error::release preflight: $1"
}

# Whether the YYYYMMDD part of a nightly version, when it has one, is a day that exists.
nightly_date_exists() {
  local day month year last
  [[ "$1" =~ -nightly\.([0-9]{4})([0-9]{2})([0-9]{2})\. ]] || return 0
  year=$((10#${BASH_REMATCH[1]})) month=$((10#${BASH_REMATCH[2]})) day=$((10#${BASH_REMATCH[3]}))
  case "$month" in
    1|3|5|7|8|10|12) last=31 ;;
    4|6|9|11) last=30 ;;
    2) last=28; if ((year % 4 == 0 && (year % 100 != 0 || year % 400 == 0))); then last=29; fi ;;
    *) return 1 ;;
  esac
  ((day >= 1 && day <= last))
}

check_version() {
  local version="$1" channel="$2" what="$3"
  if [ "$channel" = nightly ]; then
    if [[ ! "$version" =~ $nightly_ver_re ]]; then
      problem "$what '$(shown "$version")' is not a nightly version (X.Y.Z-nightly.YYYYMMDD.N)"
    elif ! nightly_date_exists "$version"; then
      problem "$what '$(shown "$version")' names a day that does not exist"
    fi
  elif [[ ! "$version" =~ $stable_ver_re ]]; then
    problem "$what '$(shown "$version")' is not a stable version (X.Y.Z)"
  fi
}

# Whether $1 is on goat2: 0 yes, 1 no, 2 unknown (no answer in time, or an API error).
on_goat2() {
  local reply_file reply gh_pid waited=0 limit=$(( ${GOAT2_PREFLIGHT_API_SECONDS:-3} * 10 ))
  reply_file="$(mktemp)" || return 2
  gh api "repos/goat-si/goat/compare/goat2...$1" --jq '"\(.status) \(.ahead_by)"' > "$reply_file" 2>/dev/null &
  gh_pid=$!
  # macOS has no timeout(1), and the tests also run there.
  while kill -0 "$gh_pid" 2>/dev/null; do
    if [ "$waited" -ge "$limit" ]; then
      kill "$gh_pid" 2>/dev/null
      wait "$gh_pid" 2>/dev/null
      rm -f "$reply_file"
      return 2
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
  if ! wait "$gh_pid"; then
    rm -f "$reply_file"
    return 2
  fi
  reply="$(cat "$reply_file")"
  rm -f "$reply_file"
  case "$reply" in
    "identical 0"|"behind 0") return 0 ;;
    "ahead "[0-9]*|"diverged "[0-9]*) return 1 ;;
    *) return 2 ;;
  esac
}

channel=""
dry_run=false
commit=""

case "${EVENT_NAME:-}" in
  push)
    ref="${REF_NAME:-}"
    if [[ "$ref" =~ ^goat2-(dryrun-)?v(.+)$ ]]; then
      [ -z "${BASH_REMATCH[1]}" ] || dry_run=true
      version="${BASH_REMATCH[2]}"
      channel=stable
      [[ "$version" != *-* ]] || channel=nightly
      check_version "$version" "$channel" "the version of tag"
    else
      problem "tag '$(shown "$ref")' is neither goat2-v<version> nor goat2-dryrun-v<version>"
    fi
    commit="${EVENT_SHA:-}"
    if [[ ! "$commit" =~ ^[0-9a-f]{40}$ ]]; then
      problem "the tagged commit '$(shown "$commit")' is not a full commit SHA"
      commit=""
    fi
    ;;
  workflow_dispatch)
    channel="${INPUT_CHANNEL:-nightly}"
    case "$channel" in
      nightly|stable) [ -z "${INPUT_VERSION:-}" ] || check_version "$INPUT_VERSION" "$channel" "version" ;;
      *) problem "channel '$(shown "$channel")' is neither nightly nor stable" ;;
    esac
    [ "${INPUT_PUBLISH:-false}" = true ] || dry_run=true
    case "${INPUT_PUBLISH:-false}" in
      true|false) ;;
      *) problem "publish '$(shown "$INPUT_PUBLISH")' is neither true nor false" ;;
    esac
    case "${INPUT_STAGE:-stable}" in
      stable) ;;
      rc) [ "$channel" = stable ] || problem "stage 'rc' needs channel stable (a nightly would ignore it)" ;;
      *) problem "stage '$(shown "$INPUT_STAGE")' is neither stable nor rc" ;;
    esac
    if [ -n "${INPUT_NIGHTLY_TAG:-}" ]; then
      if [ "$channel" != stable ]; then
        problem "nightly_tag needs channel stable"
      elif [[ ! "$INPUT_NIGHTLY_TAG" =~ $nightly_tag_re ]] || ! nightly_date_exists "$INPUT_NIGHTLY_TAG"; then
        problem "nightly_tag '$(shown "$INPUT_NIGHTLY_TAG")' is not a published nightly's tag (goat2-vX.Y.Z-nightly.YYYYMMDD.N)"
      fi
    fi
    override="$(printf '%s' "${INPUT_HOTFIX_OVERRIDE:-}" | tr '\n' ' ' | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')"
    if [ -n "$override" ]; then
      if [ "$channel" != stable ]; then
        problem "hotfix_override needs channel stable (a nightly has no soak time to waive)"
      elif [ "${#override}" -lt 8 ]; then
        problem "hotfix_override needs an incident and a reason of at least 8 characters, or it waives nothing"
      fi
    fi
    if [ -n "${INPUT_SHA:-}" ]; then
      if [[ "$INPUT_SHA" =~ ^[0-9a-fA-F]{7,40}$ ]]; then
        commit="$INPUT_SHA"
      else
        problem "sha '$(shown "$INPUT_SHA")' is not a commit SHA of 7 to 40 hex digits"
      fi
    fi
    ;;
  *) problem "event '$(shown "${EVENT_NAME:-}")' starts no release" ;;
esac

if [ "$dry_run" = false ]; then
  if [ "${GOAT2_RELEASES_PUBLISH:-}" != true ]; then
    problem "this run would build everything and publish nothing: the repository variable GOAT2_RELEASES_PUBLISH is not 'true'"
  fi
  hold="$(printf '%s' "${GOAT2_STABLE_HOLD:-}" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')"
  if [ "$channel" = stable ]; then
    case "$hold" in
      ""|false|0|off) ;;
      *) problem "stable releases are on hold (repository variable GOAT2_STABLE_HOLD)" ;;
    esac
  fi
fi

# A dispatch without sha builds goat2's own tip.
if [ -n "$commit" ]; then
  on_goat2 "$commit"
  case $? in
    0) ;;
    1) problem "commit ${commit:0:12} is not on goat2" ;;
    *) echo "::notice::release preflight: GitHub did not say in time whether ${commit:0:12} is on goat2. The next step checks it." ;;
  esac
fi

if [ "$problems" -gt 0 ]; then
  echo "release preflight: $problems problem(s), nothing was built"
  exit 1
fi
echo "release preflight: inputs are fine ($((SECONDS - started)) s)"
