#!/usr/bin/env bash
# Stages apps/browser-helper as a slim, shippable tree: package.json + dist/ + production node_modules.
#   usage: scripts/stage-browser-helper.sh <out-dir>
# Used by scripts/build-dev-app.sh and by any other packager of the helper. Mirrors
# scripts/stage-forge-helper.sh and scripts/stage-engine-helper.sh:
#  1. build apps/browser-helper (tsc + compiled @goat2/secret-redaction into dist/node_modules)
#     and run pnpm deploy --prod.
#  2. verify dist/main.js and dist/node_modules/@goat2/secret-redaction/rules.json exist.
#  3. drop node_modules/@goat2/secret-redaction if present so Node resolves the compiled copy
#     in dist/node_modules/@goat2/secret-redaction.
#  4. drop pnpm's `.pnpm/@` and `.pnpm/@<scope>` hash-layout duplicate directories and verify
#     no broken symlinks remain.
#  5. drop what no runtime reads: *.map (both dist/ and node_modules/), *.d.ts/.d.mts/.d.cts,
#     READMEs/changelogs/agent notes. Licences and notices stay.
#  6. verify zero *.map files remain and enforce the size budget (GOAT2_BROWSER_HELPER_MAX_MB, default 40).
# GOAT2_HELPER_NODE_LINKER=hoisted deploys a link-free node_modules (only .bin shims stay links), as the server core
# archive and the Windows packages need (scripts/release/package-platform-release.ts copyLinkFreeHelperTree).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: stage-browser-helper.sh <out-dir>}"
MAX_MB="${GOAT2_BROWSER_HELPER_MAX_MB:-40}"
cd "$REPO"

rm -rf apps/browser-helper/dist
pnpm --filter @goat2/browser-helper build
rm -rf "$OUT"
NODE_LINKER="${GOAT2_HELPER_NODE_LINKER:-}"
if [[ "$NODE_LINKER" == "hoisted" ]]; then
  pnpm_config_node_linker=hoisted pnpm --filter @goat2/browser-helper deploy --prod "$OUT"
else
  pnpm --filter @goat2/browser-helper deploy --prod "$OUT"
fi
[[ -f "$OUT/dist/main.js" ]] || { echo "browser helper build has no dist/main.js" >&2; exit 1; }
[[ -f "$OUT/dist/node_modules/@goat2/secret-redaction/rules.json" ]] || {
  echo "browser helper build has no dist/node_modules/@goat2/secret-redaction/rules.json" >&2
  exit 1
}

NM="$OUT/node_modules"
kb() { du -sk "$1" | cut -f1; }
BEFORE="$(kb "$OUT")"

if [[ "$NODE_LINKER" == "hoisted" ]]; then
  rm -rf "$NM/.pnpm"
  if [[ -n "$(find "$NM" -path '*/.bin/*' -prune -o -type l -print | head -1)" ]]; then
    echo "browser helper (hoisted): unexpected package symlink in node_modules:" >&2
    find "$NM" -path '*/.bin/*' -prune -o -type l -print >&2
    exit 1
  fi
fi

if [[ -e "$NM/@goat2/secret-redaction" || -L "$NM/@goat2/secret-redaction" ]]; then
  rm -rf "$NM/@goat2/secret-redaction"
  rmdir "$NM/@goat2" 2>/dev/null || true
fi

for d in "$NM"/.pnpm/@*; do
  [[ -d "$d" ]] || continue
  name="${d##*/}"
  [[ "$name" =~ ^@[^@+]*$ ]] && rm -rf "$d"
done
if [[ -n "$(find -L "$NM" -type l 2>/dev/null | head -1)" ]]; then
  echo "browser helper: a symlink is broken after dropping the .pnpm hash layout:" >&2
  find -L "$NM" -type l >&2
  exit 1
fi

find "$OUT" -type f -name '*.map' -delete
find "$OUT" -type f \( -name '*.d.ts' -o -name '*.d.mts' -o -name '*.d.cts' \) -delete
find "$NM" -type f \( -iname 'README*' -o -iname 'CHANGELOG*' -o -name AGENTS.md -o -name CLAUDE.md \) -delete

if [[ -n "$(find "$OUT" -type f -name '*.map' -print -quit)" ]]; then
  echo "browser helper still contains *.map files after pruning:" >&2
  find "$OUT" -type f -name '*.map' >&2
  exit 1
fi

AFTER="$(kb "$OUT")"
echo "browser helper staged: $((BEFORE / 1024)) MB -> $((AFTER / 1024)) MB (budget $MAX_MB MB): $OUT"
if [[ $((AFTER / 1024)) -gt $MAX_MB ]]; then
  echo "browser helper is $((AFTER / 1024)) MB, over its $MAX_MB MB budget (GOAT2_BROWSER_HELPER_MAX_MB)" >&2
  du -sk "$NM"/.pnpm/* 2>/dev/null | sort -rn | head -8 >&2 || true
  exit 1
fi
