#!/usr/bin/env bash
# Stages apps/engine-helper as a slim, shippable tree: package.json + dist/ + production node_modules.
#   usage: scripts/stage-engine-helper.sh <out-dir>
# Used by scripts/build-dev-app.sh and by any other packager of the helper (the on-demand
# install of a headless/VM node, PRD part4/plan.md "Node helpers are opt-in"). Measured 2026-11-30:
# plain `pnpm deploy --prod` + ditto = 337 MB (effect x3 = 230 MB, .d.ts/.map/src/docs); this tree = ~60 MB.
#
# Why each step exists:
#  1. pnpm deploy --prod: only production deps; the SDKs stay unbundled in node_modules because the
#     Cursor SDK loads Webpack chunks and native modules from disk.
#  2. one effect: apps/engine-helper depends on `effect` (catalog) directly, so @opencode/client's
#     exact optional peer `effect@4.0.1` resolves to that copy instead of installing a second one.
#     Fails here when a second effect shows up again.
#  3. drop pnpm's `.pnpm/@` and `.pnpm/@<scope>` hash-layout directories: a second full copy of every
#     package that nothing links to (checked below: no broken symlink may remain).
#  4. drop what no runtime reads: *.map, *.d.ts, effect's src/ and ai-docs/, READMEs/changelogs/agent
#     notes. Licences and THIRD_PARTY_NOTICES stay.
# Budget: GOAT2_ENGINE_HELPER_MAX_MB (default 100). The signed-app load check in build-dev-app.sh
# (cursor, opencode, muse and their SDKs import from the bundle) is the runtime proof.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: stage-engine-helper.sh <out-dir>}"
MAX_MB="${GOAT2_ENGINE_HELPER_MAX_MB:-100}"
cd "$REPO"

rm -rf apps/engine-helper/dist
pnpm --filter @goat2/engine-helper build
rm -rf "$OUT"
NODE_LINKER="${GOAT2_HELPER_NODE_LINKER:-}"
if [[ "$NODE_LINKER" == "hoisted" ]]; then
  pnpm_config_node_linker=hoisted pnpm --filter @goat2/engine-helper deploy --prod "$OUT"
else
  pnpm --filter @goat2/engine-helper deploy --prod "$OUT"
fi
[[ -f "$OUT/dist/main.js" ]] || { echo "engine helper build has no dist/main.js" >&2; exit 1; }

NM="$OUT/node_modules"
kb() { du -sk "$1" | cut -f1; }
BEFORE="$(kb "$OUT")"

if [[ "$NODE_LINKER" == "hoisted" ]]; then
  rm -rf "$NM/.pnpm"
  if [[ -n "$(find "$NM" -path '*/.bin/*' -prune -o -type l -print | head -1)" ]]; then
    echo "engine helper (hoisted): unexpected package symlink in node_modules:" >&2
    find "$NM" -path '*/.bin/*' -prune -o -type l -print >&2
    exit 1
  fi
else
  efx=0
  for d in "$NM"/.pnpm/effect@*; do [[ -d "$d" ]] && efx=$((efx + 1)); done
  if [[ $efx -gt 1 ]]; then
    echo "engine helper deploy has $efx copies of effect (expected 1): add the version to apps/engine-helper dependencies" >&2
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
  echo "engine helper: a symlink is broken after staging:" >&2
  find -L "$NM" -type l >&2
  exit 1
fi

find "$OUT/dist" -type f -name '*.map' -delete
find "$NM" -type f \( -name '*.map' -o -name '*.d.ts' -o -name '*.d.mts' -o -name '*.d.cts' \) -delete
rm -rf "$NM/effect/src" "$NM/effect/ai-docs"
for e in "$NM"/.pnpm/effect@*/node_modules/effect; do
  [[ -d "$e" ]] && rm -rf "$e/src" "$e/ai-docs"
done
find "$NM" -type f \( -iname 'README*' -o -iname 'CHANGELOG*' -o -name AGENTS.md -o -name CLAUDE.md \) -delete

if [[ -n "$(find "$OUT" -type f -name '*.map' -print -quit)" ]]; then
  echo "engine helper still contains *.map files after pruning:" >&2
  find "$OUT" -type f -name '*.map' >&2
  exit 1
fi

AFTER="$(kb "$OUT")"
echo "engine helper staged: $((BEFORE / 1024)) MB -> $((AFTER / 1024)) MB (budget $MAX_MB MB): $OUT"
if [[ $((AFTER / 1024)) -gt $MAX_MB ]]; then
  echo "engine helper is $((AFTER / 1024)) MB, over its $MAX_MB MB budget (GOAT2_ENGINE_HELPER_MAX_MB)" >&2
  du -sk "$NM"/.pnpm/* 2>/dev/null | sort -rn | head -8 >&2 || true
  exit 1
fi
