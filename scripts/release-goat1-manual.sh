#!/usr/bin/env bash
set -euo pipefail

REPO="${GOAT_REPO:-goat-si/goat}"
REF="${GOAT_RELEASE_REF:-dev}"
WORKFLOW="goat-nightly.yml"

CHANNEL="nightly"
SHA=""
PUBLISH="false"
HIGHLIGHTS=""
WATCH="false"
PRINT_ONLY="false"

usage() {
  cat <<'EOF'
Usage: scripts/release-goat1-manual.sh [options]

Trigger a manual GOAT 1 release on the non-default `dev` branch via GitHub Actions
(`.github/workflows/goat-nightly.yml`, registered via the `goat2` default-branch stub).

Options:
  --channel <nightly|stable>  Release channel (default: nightly)
  --sha <commit>              Commit SHA or ref on `dev` to build/promote.
                              For `nightly`: defaults to `origin/dev` HEAD.
                              For `stable`: optional; pass a published nightly commit to
                              bypass soak/hold rules, or omit to use release-train rules.
  --publish                   Publish to goat-si/goat-releases (and goat-si/goat mirror).
                              Without this flag, runs a signed dry-run (publish=false).
  --highlights <text>         Optional plain-text highlights for a stable release
                              (one change per line).
  --watch                     Wait for the dispatched workflow run and stream status.
  --print-only                Print the `gh workflow run` command without dispatching.
  --repo <owner/name>         GitHub repository (default: goat-si/goat)
  --ref <branch>              Workflow ref to dispatch (default: dev)
  -h, --help                  Show this help message

Examples:
  # Dry-run nightly from latest origin/dev HEAD
  bash scripts/release-goat1-manual.sh --channel nightly

  # Publish nightly from latest origin/dev HEAD and watch run
  bash scripts/release-goat1-manual.sh --channel nightly --publish --watch

  # Promote a published nightly commit to stable and watch run
  bash scripts/release-goat1-manual.sh --channel stable --sha <commit> --publish --watch
EOF
}

die() {
  echo "release-goat1-manual: error: $*" >&2
  exit 1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --channel)
      [[ $# -ge 2 ]] || die "--channel requires a value (nightly or stable)"
      CHANNEL="$2"
      shift 2
      ;;
    --sha)
      [[ $# -ge 2 ]] || die "--sha requires a commit SHA or ref"
      SHA="$2"
      shift 2
      ;;
    --publish)
      PUBLISH="true"
      shift
      ;;
    --highlights)
      [[ $# -ge 2 ]] || die "--highlights requires a value"
      HIGHLIGHTS="$2"
      shift 2
      ;;
    --watch)
      WATCH="true"
      shift
      ;;
    --print-only)
      PRINT_ONLY="true"
      shift
      ;;
    --repo)
      [[ $# -ge 2 ]] || die "--repo requires a value"
      REPO="$2"
      shift 2
      ;;
    --ref)
      [[ $# -ge 2 ]] || die "--ref requires a value"
      REF="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1 (run with --help for usage)"
      ;;
  esac
done

case "$CHANNEL" in
  nightly|stable) ;;
  *) die "invalid --channel '$CHANNEL' (expected 'nightly' or 'stable')" ;;
esac

if [[ -n "$HIGHLIGHTS" && "$CHANNEL" != "stable" ]]; then
  die "--highlights is only valid with --channel stable"
fi

resolve_print_only_sha() {
  local requested="$1"
  if [[ -n "$requested" ]]; then
    if command -v git >/dev/null 2>&1 && git rev-parse --verify --quiet "${requested}^{commit}" >/dev/null 2>&1; then
      git rev-parse "${requested}^{commit}"
      return 0
    fi
    printf '%s\n' "$requested"
    return 0
  fi
  if [[ "$CHANNEL" == "nightly" ]]; then
    if command -v gh >/dev/null 2>&1; then
      local api_sha
      if api_sha="$(gh api "repos/$REPO/commits/$REF" --jq .sha 2>/dev/null)" && [[ "$api_sha" =~ ^[0-9a-f]{40}$ ]]; then
        printf '%s\n' "$api_sha"
        return 0
      fi
    fi
    if command -v git >/dev/null 2>&1; then
      if git rev-parse --verify --quiet "origin/${REF}^{commit}" >/dev/null 2>&1; then
        git rev-parse "origin/${REF}^{commit}"
        return 0
      fi
      if git rev-parse --verify --quiet "${REF}^{commit}" >/dev/null 2>&1; then
        git rev-parse "${REF}^{commit}"
        return 0
      fi
    fi
    die "could not resolve $REF HEAD for --channel nightly; pass --sha <commit>"
  fi
  return 0
}

RESOLVED_SHA=""

if [[ "$PRINT_ONLY" == "true" ]]; then
  RESOLVED_SHA="$(resolve_print_only_sha "$SHA")"
else
  command -v gh >/dev/null 2>&1 || die "'gh' CLI is required (https://cli.github.com/)"
  gh auth status >/dev/null 2>&1 || die "'gh' is not authenticated; run 'gh auth login'"

  workflow_state="$(gh api "repos/$REPO/actions/workflows/$WORKFLOW" --jq .state 2>/dev/null || true)"
  if [[ "$workflow_state" != "active" ]]; then
    die "workflow '$WORKFLOW' on $REPO is '${workflow_state:-missing}' (expected 'active'). Ensure the workflow_dispatch stub '.github/workflows/$WORKFLOW' exists on the default branch (goat2)."
  fi

  if [[ -n "$SHA" ]]; then
    RESOLVED_SHA="$(gh api "repos/$REPO/commits/$SHA" --jq .sha 2>/dev/null || true)"
    [[ "$RESOLVED_SHA" =~ ^[0-9a-f]{40}$ ]] || die "commit '$SHA' not found on $REPO"
  elif [[ "$CHANNEL" == "nightly" ]]; then
    RESOLVED_SHA="$(gh api "repos/$REPO/commits/$REF" --jq .sha 2>/dev/null || true)"
    [[ "$RESOLVED_SHA" =~ ^[0-9a-f]{40}$ ]] || die "failed to resolve '$REF' HEAD on $REPO"
  fi

  if [[ -n "$RESOLVED_SHA" ]]; then
    compare_status="$(gh api "repos/$REPO/compare/${RESOLVED_SHA}...${REF}" --jq .status 2>/dev/null || true)"
    case "$compare_status" in
      identical|ahead) ;;
      *)
        die "commit $RESOLVED_SHA is not an ancestor of $REF on $REPO (compare status: '${compare_status:-unknown}')"
        ;;
    esac
  fi
fi

cmd=(gh workflow run "$WORKFLOW" -R "$REPO" --ref "$REF" -f "channel=$CHANNEL" -f "publish=$PUBLISH")
if [[ -n "$RESOLVED_SHA" ]]; then
  cmd+=(-f "sha=$RESOLVED_SHA")
fi
if [[ -n "$HIGHLIGHTS" ]]; then
  cmd+=(-f "highlights=$HIGHLIGHTS")
fi

print_cmd() {
  local first=true
  for arg in "$@"; do
    if [[ "$first" == "true" ]]; then
      printf '%q' "$arg"
      first=false
    else
      printf ' %q' "$arg"
    fi
  done
  printf '\n'
}

if [[ "$PRINT_ONLY" == "true" ]]; then
  print_cmd "${cmd[@]}"
  exit 0
fi

echo "Dispatching GOAT 1 manual release:"
echo "  repo:    $REPO"
echo "  ref:     $REF"
echo "  channel: $CHANNEL"
echo "  sha:     ${RESOLVED_SHA:-<release-train default>}"
echo "  publish: $PUBLISH"
printf '  command: '
print_cmd "${cmd[@]}"

dispatch_epoch="$(date -u +%s)"
"${cmd[@]}"
echo "Workflow dispatched."

if [[ "$WATCH" != "true" ]]; then
  echo "Check status: gh run list -R $REPO --workflow $WORKFLOW --branch $REF -L 5"
  exit 0
fi

echo "Waiting for workflow run to appear..."
run_id=""
for _ in $(seq 1 30); do
  run_id="$(
    gh api "repos/$REPO/actions/workflows/$WORKFLOW/runs?branch=$REF&event=workflow_dispatch&per_page=10" \
      --jq ".workflow_runs[] | select((.created_at | fromdateiso8601) >= $((dispatch_epoch - 5))) | .id" \
      2>/dev/null | head -n 1 || true
  )"
  if [[ -n "$run_id" ]]; then
    break
  fi
  sleep 2
done

if [[ -z "$run_id" ]]; then
  die "dispatched workflow, but could not locate the new run within 60s. Check: gh run list -R $REPO --workflow $WORKFLOW --branch $REF -L 5"
fi

echo "Watching run $run_id (https://github.com/$REPO/actions/runs/$run_id)..."
gh run watch "$run_id" -R "$REPO" --exit-status
