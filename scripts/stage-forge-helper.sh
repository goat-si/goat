#!/usr/bin/env bash
# Stages apps/forge-helper as a slim, shippable tree: package.json + dist/ + production node_modules.
#   usage: scripts/stage-forge-helper.sh <out-dir>
# Used by scripts/build-dev-app.sh and by any other packager of the helper. Mirrors
# scripts/stage-engine-helper.sh:
#  1. build apps/forge-helper (vite SSR bundle to dist/main.js) and pnpm deploy --prod.
#  2. one effect: verify at most one copy of effect under node_modules/.pnpm/effect@*.
#  3. drop pnpm's `.pnpm/@` and `.pnpm/@<scope>` hash-layout duplicate directories and verify
#     no broken symlinks remain.
#  4. drop what no runtime reads: *.map (both dist/ and node_modules/), *.d.ts/.d.mts/.d.cts,
#     effect's src/ and ai-docs/, READMEs/changelogs/agent notes. Licences and notices stay.
#  5. verify zero *.map files remain and enforce the size budget (GOAT2_FORGE_HELPER_MAX_MB, default 60).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: stage-forge-helper.sh <out-dir>}"
MAX_MB="${GOAT2_FORGE_HELPER_MAX_MB:-60}"
cd "$REPO"

rm -rf apps/forge-helper/dist
pnpm --filter @goat2/forge-helper build
rm -rf "$OUT"
NODE_LINKER="${GOAT2_HELPER_NODE_LINKER:-}"
if [[ "$NODE_LINKER" == "hoisted" ]]; then
  pnpm_config_node_linker=hoisted pnpm --filter @goat2/forge-helper deploy --prod "$OUT"
else
  pnpm --filter @goat2/forge-helper deploy --prod "$OUT"
fi
[[ -f "$OUT/dist/main.js" ]] || { echo "forge helper build has no dist/main.js" >&2; exit 1; }

NM="$OUT/node_modules"
kb() { du -sk "$1" | cut -f1; }
BEFORE="$(kb "$OUT")"

if [[ "$NODE_LINKER" == "hoisted" ]]; then
  rm -rf "$NM/.pnpm"
  if [[ -n "$(find "$NM" -path '*/.bin/*' -prune -o -type l -print | head -1)" ]]; then
    echo "forge helper (hoisted): unexpected package symlink in node_modules:" >&2
    find "$NM" -path '*/.bin/*' -prune -o -type l -print >&2
    exit 1
  fi
else
  efx=0
  for d in "$NM"/.pnpm/effect@*; do [[ -d "$d" ]] && efx=$((efx + 1)); done
  if [[ $efx -gt 1 ]]; then
    echo "forge helper deploy has $efx copies of effect (expected at most 1): align effect versions in apps/forge-helper dependencies" >&2
    ls -d "$NM"/.pnpm/effect@* >&2
    exit 1
  fi

  for d in "$NM"/.pnpm/@*; do
    [[ -d "$d" ]] || continue
    name="${d##*/}"
    [[ "$name" =~ ^@[^@+]*$ ]] && rm -rf "$d"
  done
fi
if [[ -n "$(find -L "$NM" -type l 2>/dev/null | head -1)" ]]; then
  echo "forge helper: a symlink is broken after staging:" >&2
  find -L "$NM" -type l >&2
  exit 1
fi

find "$OUT" -type f -name '*.map' -delete
find "$NM" -type f \( -name '*.d.ts' -o -name '*.d.mts' -o -name '*.d.cts' \) -delete
rm -rf "$NM/effect/src" "$NM/effect/ai-docs"
for e in "$NM"/.pnpm/effect@*/node_modules/effect; do
  [[ -d "$e" ]] && rm -rf "$e/src" "$e/ai-docs"
done
find "$NM" -type f \( -iname 'README*' -o -iname 'CHANGELOG*' -o -name AGENTS.md -o -name CLAUDE.md \) -delete

if [[ -n "$(find "$OUT" -type f -name '*.map' -print -quit)" ]]; then
  echo "forge helper still contains *.map files after pruning:" >&2
  find "$OUT" -type f -name '*.map' >&2
  exit 1
fi

AFTER="$(kb "$OUT")"
echo "forge helper staged: $((BEFORE / 1024)) MB -> $((AFTER / 1024)) MB (budget $MAX_MB MB): $OUT"
if [[ $((AFTER / 1024)) -gt $MAX_MB ]]; then
  echo "forge helper is $((AFTER / 1024)) MB, over its $MAX_MB MB budget (GOAT2_FORGE_HELPER_MAX_MB)" >&2
  du -sk "$NM"/.pnpm/* 2>/dev/null | sort -rn | head -8 >&2 || true
  exit 1
fi
