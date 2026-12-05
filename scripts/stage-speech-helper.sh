#!/usr/bin/env bash
# Stages apps/speech-helper as a slim, shippable tree: package.json + dist/ + production node_modules (transcribe-cpp,
# its platform prebuild @transcribe-cpp/<platform> and koffi with its @koromix prebuild).
#   usage: scripts/stage-speech-helper.sh <out-dir>
# Mirrors scripts/stage-forge-helper.sh: build (tsc), pnpm deploy --prod, drop pnpm's hash-layout duplicates, verify no
# broken symlink, drop *.map/*.d.ts/READMEs, prove the staged tree loads the native engine, and enforce the size budget
# (GOAT2_SPEECH_HELPER_MAX_MB, default 120: the native ggml libraries are most of it).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: stage-speech-helper.sh <out-dir>}"
MAX_MB="${GOAT2_SPEECH_HELPER_MAX_MB:-120}"
cd "$REPO"

rm -rf apps/speech-helper/dist
pnpm --filter @goat2/speech-helper build
rm -rf "$OUT"
NODE_LINKER="${GOAT2_HELPER_NODE_LINKER:-}"
if [[ "$NODE_LINKER" == "hoisted" ]]; then
  pnpm_config_node_linker=hoisted pnpm --filter @goat2/speech-helper deploy --prod "$OUT"
else
  pnpm --filter @goat2/speech-helper deploy --prod "$OUT"
fi
[[ -f "$OUT/dist/main.js" ]] || { echo "speech helper build has no dist/main.js" >&2; exit 1; }

NM="$OUT/node_modules"
kb() { du -sk "$1" | cut -f1; }
BEFORE="$(kb "$OUT")"

if [[ "$NODE_LINKER" == "hoisted" ]]; then
  rm -rf "$NM/.pnpm"
  if [[ -n "$(find "$NM" -path '*/.bin/*' -prune -o -type l -print -quit)" ]]; then
    echo "speech helper (hoisted): unexpected package symlink in node_modules:" >&2
    find "$NM" -path '*/.bin/*' -prune -o -type l -print >&2
    exit 1
  fi
else
  for d in "$NM"/.pnpm/@*; do
    [[ -d "$d" ]] || continue
    name="${d##*/}"
    [[ "$name" =~ ^@[^@+]*$ ]] && rm -rf "$d"
  done
fi
if [[ -n "$(find -L "$NM" -type l -print -quit 2>/dev/null)" ]]; then
  echo "speech helper: a symlink is broken after staging:" >&2
  find -L "$NM" -type l >&2
  exit 1
fi

find "$OUT" -type f -name '*.map' -delete
find "$NM" -type f \( -name '*.d.ts' -o -name '*.d.mts' -o -name '*.d.cts' \) -delete
find "$NM" -type f \( -iname 'README*' -o -iname 'CHANGELOG*' -o -name AGENTS.md -o -name CLAUDE.md \) -delete

# The helper must load the native engine from the staged tree alone.
PROBE="$(printf '%s\n' '{"id":1,"kind":"probe"}' | env -i PATH="$PATH" HOME="$HOME" node "$OUT/dist/main.js")" \
  || { echo "the staged speech helper failed to run" >&2; exit 1; }
[[ "$PROBE" == *'"engine":"transcribe-cpp"'* ]] \
  || { echo "the staged speech helper did not load transcribe-cpp: $PROBE" >&2; exit 1; }

AFTER="$(kb "$OUT")"
echo "speech helper staged: $((BEFORE / 1024)) MB -> $((AFTER / 1024)) MB (budget $MAX_MB MB): $OUT"
if [[ $((AFTER / 1024)) -gt $MAX_MB ]]; then
  echo "speech helper is $((AFTER / 1024)) MB, over its $MAX_MB MB budget (GOAT2_SPEECH_HELPER_MAX_MB)" >&2
  du -sk "$NM"/.pnpm/* 2>/dev/null | sort -rn | head -8 >&2 || true
  exit 1
fi
