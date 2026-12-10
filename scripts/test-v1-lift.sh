#!/usr/bin/env bash
# Regression harness for scripts/v1-lift.py. Runs a copy of the script inside a scratch copy of the lift tree (the
# script's root is the folder above its own scripts/), so the checkout is never written.
#   1. write mode on a tree that passes --check changes nothing: GOAT 2 source outside apps/web/src/v1/ (the
#      apps/web/src/i18n/index.ts an adapted pull-request lift imports) is never overwritten with a bridge, and a
#      direct seam import (~/seam/goat2/...) gets no re-export file under apps/web/src/v1/goat2/;
#   2. --check fails on an orphan bridge re-export, and write mode removes it (or keeps it and fails when GOAT 2 code
#      still imports it);
#   3. --check fails on a missing bridge re-export, and write mode restores it;
#   4. a non-bridge file at a bridge path is reported and never overwritten;
#   5. a stale alias map or inventory fails --check and write mode regenerates it.
#   6. a lifted file of a workspace package (packages/v1/contracts, shared, client-runtime, provider-*, source-control-*) is checked in
#      place: drift fails --check and write mode, and write mode never rewrites it or copies it under
#      apps/web/src/v1/packages/;
#   7. a bridged workspace module (bridge: line) is listed in apps/web/src/v1/workspace-bridges.json, never gets a file
#      inside the package, and fails both modes when its seam module is missing or, when the line pins it with a
#      SHA-256, differs from the pin.
#   8. the seam modules an adapted lift was split into (split: line) are scanned as part of that lift: without the line
#      the bridges and aliases only they import fail --check, a split: line naming no adapted lift fails, and a change
#      inside the folder that keeps its imports fails until the line's SHA-256 records it.
# Needs GOAT 1 at V1_REF: GOAT_V1_LIFT_SOURCE=<git dir> or ~/Developer/goat (as scripts/v1-lift.py itself).
# V1_LIFT_SCRIPT=<path> runs another revision of the script (fail-before proof).
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
script="${V1_LIFT_SCRIPT:-$repo/scripts/v1-lift.py}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
tree="$work/tree" out="$work/out" keep="$work/keep"

# The files the script reads or writes: the lift lists, the v1 tree, GOAT 2 files a lift reaches outside it
# (src/gt.config.json, src/i18n/index.ts), the generated paths map, the lockfile and the inventory.
mkdir -p "$tree/scripts" "$tree/apps/web/src/i18n" "$tree/docs"
cp "$script" "$tree/scripts/v1-lift.py"
cp -R "$repo/scripts/v1-lift.d" "$tree/scripts/"
cp -R "$repo/apps/web/src/v1" "$tree/apps/web/src/"
cp "$repo/apps/web/src/gt.config.json" "$tree/apps/web/src/"
cp "$repo/apps/web/src/i18n/index.ts" "$tree/apps/web/src/i18n/"
cp "$repo/apps/web/tsconfig.v1.paths.json" "$tree/apps/web/"
cp "$repo/pnpm-lock.yaml" "$tree/"
cp "$repo/docs/v1-lift-inventory.md" "$tree/docs/"
# Workspace packages whose lifted files the web uses in place (scripts/v1-lift.py WORKSPACE_PKG_RE): sources only,
# plus schema/ (source-control-github/schema/github.graphql.ts, imported by the pinned GraphQL server modules).
for pkg in "$repo"/packages/v1/contracts "$repo"/packages/v1/shared "$repo"/packages/v1/client-runtime "$repo"/packages/v1/provider-* "$repo"/packages/v1/source-control-*; do
  [ -d "$pkg/src" ] || continue
  mkdir -p "$tree/packages/v1/$(basename "$pkg")"
  cp -R "$pkg/src" "$tree/packages/v1/$(basename "$pkg")/"
  cp "$pkg/package.json" "$tree/packages/v1/$(basename "$pkg")/"
  if [ -d "$pkg/schema" ]; then cp -R "$pkg/schema" "$tree/packages/v1/$(basename "$pkg")/"; fi
done
if [ -d "$repo/apps/web/node_modules/@base-ui/react" ]; then
  mkdir -p "$tree/apps/web/node_modules/@base-ui"
  ln -s "$repo/apps/web/node_modules/@base-ui/react" "$tree/apps/web/node_modules/@base-ui/react"
fi
git -C "$tree" init -q
git -C "$tree" add -A
git -C "$tree" -c user.name=t -c user.email=t@example.invalid commit -qm base

lift() { (cd "$tree" && python3 -B scripts/v1-lift.py "$@") >"$out" 2>&1; }
fails=0
fail() { echo "FAIL: $1"; tail -20 "$out" | sed 's/^/  | /'; fails=$((fails + 1)); }
changes() { git -C "$tree" status --porcelain --untracked-files=all; }

lift --check || fail "baseline --check"
lift || fail "write mode exits 0 on a clean tree"
[ -z "$(changes)" ] || { changes | sed 's/^/  changed: /'; fail "write mode changed a tree that passes --check"; }

orphan="apps/web/src/v1/goat2/orphan.ts"
mkdir -p "$tree/apps/web/src/v1/goat2"
printf '// Bridge: v1 apps/web/src/goat2/orphan.ts is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table).\nexport * from "../seam/goat2/orphan.ts";\n' >"$tree/$orphan"
if lift --check; then fail "--check passes with an orphan bridge re-export"; else grep -q "orphan bridge re-export.*$orphan" "$out" || fail "--check names the orphan"; fi
lift || fail "write mode with an orphan"
[ ! -e "$tree/$orphan" ] || fail "write mode keeps the orphan bridge re-export"

# An orphan that GOAT 2 code still imports is reported and kept, so write mode never breaks a live import.
printf '// Bridge: v1 apps/web/src/goat2/orphan.ts is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table).\nexport * from "../seam/goat2/orphan.ts";\n' >"$tree/$orphan"
mkdir -p "$tree/apps/web/src/v1/seam/goat2"
printf 'export type { Orphan } from "~/goat2/orphan";\n' >"$tree/apps/web/src/v1/seam/goat2/usesOrphan.ts"
if lift --check; then fail "--check passes with an imported orphan"; else grep -q "imported by apps/web/src/v1/seam/goat2/usesOrphan.ts" "$out" || fail "--check names the orphan's importer"; fi
if lift; then fail "write mode exits 0 with an imported orphan"; fi
[ -e "$tree/$orphan" ] || fail "write mode removed an orphan GOAT 2 code imports"
rm "$tree/apps/web/src/v1/seam/goat2/usesOrphan.ts"
# The same from GOAT 2 source outside the v1 tree, and through an import.meta.glob pattern.
printf 'export type { Orphan } from "./v1/goat2/orphan.ts";\n' >"$tree/apps/web/src/usesOrphan.ts"
if lift --check; then fail "--check passes with an orphan imported from outside v1"; else grep -q "imported by apps/web/src/usesOrphan.ts" "$out" || fail "--check names the importer outside v1"; fi
rm "$tree/apps/web/src/usesOrphan.ts"
printf 'export const all = import.meta.glob("./goat2/*.ts");\n' >"$tree/apps/web/src/v1/globsOrphan.ts"
if lift; then fail "write mode exits 0 with an orphan a glob reaches"; fi
[ -e "$tree/$orphan" ] || fail "write mode removed an orphan an import.meta.glob reaches"
rm "$tree/$orphan" "$tree/apps/web/src/v1/globsOrphan.ts"

# First app bridge in the inventory's bridge table; its re-export lives at apps/web/src/v1/<path under src/>.
needed="$(sed -n '/^| apps\/web\/src\/components\/[^ ]* | /{s/^| apps\/web\/src\/\([^ ]*\) | .*/\1/p;q;}' "$tree/docs/v1-lift-inventory.md")"
needed="apps/web/src/v1/$needed"
[ -f "$tree/$needed" ] || fail "fixture: bridge re-export $needed exists"
cp "$tree/$needed" "$keep"
rm "$tree/$needed"
if lift --check; then fail "--check passes with a missing bridge re-export"; else grep -q "missing or stale: $needed" "$out" || fail "--check names the missing re-export"; fi
lift || fail "write mode with a missing re-export"
cmp -s "$tree/$needed" "$keep" || fail "write mode restores the bridge re-export byte for byte"

printf 'export const handWritten = 1;\n' >"$tree/$needed"
if lift --check; then fail "--check passes with source at a bridge path"; else grep -q "overwrite a non-bridge file: $needed" "$out" || fail "--check names the non-bridge file"; fi
if lift; then fail "write mode exits 0 when it refuses to overwrite"; fi
grep -q handWritten "$tree/$needed" || fail "write mode overwrote a non-bridge file"

cp "$keep" "$tree/$needed"
# Generated files: a hand edit of the alias map or the inventory fails --check and write mode restores it.
for gen in apps/web/src/v1/aliases.json apps/web/src/v1/workspace-bridges.json docs/v1-lift-inventory.md; do
  cp "$tree/$gen" "$keep"
  printf '\n' >>"$tree/$gen"
  if lift --check; then fail "--check passes with a stale $gen"; else grep -q "$gen is stale" "$out" || fail "--check names stale $gen"; fi
  lift || fail "write mode with a stale $gen"
  cmp -s "$tree/$gen" "$keep" || fail "write mode restores $gen"
done

# A verbatim (never adapted) lifted file of a workspace package that outlives the forge packages.
ws="packages/v1/contracts/src/sourceControl.ts"
[ -f "$tree/$ws" ] || fail "fixture: workspace package file $ws exists"
cp "$tree/$ws" "$keep"
printf '// drift\n' >>"$tree/$ws"
if lift --check; then fail "--check passes with a drifted workspace package file"; else
  grep -qF "lifted file differs from v1: packages/contracts/src/sourceControl.ts (used in place at $ws" "$out" ||
    fail "--check names the drifted workspace package file"; fi
if lift; then fail "write mode exits 0 with a drifted workspace package file"; fi
grep -q '^// drift$' "$tree/$ws" || fail "write mode rewrote a workspace package file"
cp "$keep" "$tree/$ws"
[ ! -e "$tree/apps/web/src/v1/packages/contracts" ] || fail "write mode copied a workspace package under apps/web/src/v1/packages/"
lift --check || fail "--check after restoring the workspace package file"

ws="packages/v1/contracts/src/acpRegistry.ts"
cp "$tree/$ws" "$keep"
printf '// drift\n' >>"$tree/$ws"
if lift --check; then fail "--check passes with a drifted contracts file"; else
  grep -qF "lifted file differs from v1: packages/contracts/src/acpRegistry.ts (used in place at $ws" "$out" ||
    fail "--check names the drifted contracts file"; fi
if lift; then fail "write mode exits 0 with a drifted contracts file"; fi
grep -q '^// drift$' "$tree/$ws" || fail "write mode rewrote a contracts file"
cp "$keep" "$tree/$ws"
ws="packages/v1/client-runtime/src/modelShortName.ts"
cp "$tree/$ws" "$keep"
printf '// drift
' >>"$tree/$ws"
if lift --check; then fail "--check passes with a drifted client-runtime file"; else
  grep -qF "lifted file differs from v1: packages/client-runtime/src/modelShortName.ts (used in place at $ws" "$out" ||
    fail "--check names the drifted client-runtime file"; fi
if lift; then fail "write mode exits 0 with a drifted client-runtime file"; fi
grep -q '^// drift$' "$tree/$ws" || fail "write mode rewrote a client-runtime file"
cp "$keep" "$tree/$ws"
[ ! -e "$tree/apps/web/src/v1/packages" ] || fail "write mode recreated apps/web/src/v1/packages/"

# An alias-only package bridge needs no mirror; a relative import of the same module does.
alias='@goat/provider-acp-registry/localPresets'
mirror='apps/web/src/v1/packages/provider-acp-registry/src/localPresets.ts'
adapted='apps/web/src/v1/components/settings/AddProviderInstanceDialog.tsx'
list="$tree/scripts/v1-lift.d/providers.txt"
grep -qF "\"$alias\"" "$tree/apps/web/src/v1/aliases.json" || fail "fixture: provider alias exists"
[ ! -e "$tree/$mirror" ] || fail "alias-only bridge created a mirror"
cp "$tree/$adapted" "$work/adapted"
cp "$list" "$work/providers"
printf '\nimport "../../../../../packages/provider-acp-registry/src/localPresets.ts";\n' >>"$tree/$adapted"
digest="$(shasum -a 256 "$tree/$adapted" | cut -d' ' -f1)"
python3 - "$list" "$digest" <<'PY'
import pathlib, re, sys
p = pathlib.Path(sys.argv[1])
s = p.read_text()
s = re.sub(r'(adapted:apps/web/src/components/settings/AddProviderInstanceDialog\.tsx )\w+',
           lambda m: m.group(1) + sys.argv[2], s)
p.write_text(s)
PY
lift || fail "relative package bridge write mode"
[ -f "$tree/$mirror" ] || fail "relative package bridge has no mirror"
lift --check || fail "relative package bridge --check"
cp "$work/adapted" "$tree/$adapted"
cp "$work/providers" "$list"
lift || fail "remove relative bridge mirror after restoring alias-only import"
[ ! -e "$tree/$mirror" ] || fail "alias-only bridge kept its mirror"

# A client-runtime module the web answers from the seam (bridge: line, or a module lifted files import but the lift
# never copies) is listed in workspace-bridges.json; no re-export file is written inside packages/v1/client-runtime.
for bridged in device/stream.ts state/runtime.ts; do
  grep -qF "\"packages/v1/client-runtime/src/$bridged\": \"apps/web/src/v1/seam/packages/client-runtime/src/$bridged\"" \
    "$tree/apps/web/src/v1/workspace-bridges.json" || fail "workspace-bridges.json lists client-runtime $bridged"
done

# A pinned bridge (bridge:<path> <sha256>) holds an adapted lift in its seam module: a drift fails both modes.
pinned="apps/web/src/v1/seam/packages/client-runtime/src/device/stream.ts"
cp "$tree/$pinned" "$keep"
printf '// drift\n' >>"$tree/$pinned"
if lift --check; then fail "--check passes with a drifted pinned seam"; else
  grep -qF "seam module differs from its pinned SHA-256: seam/packages/client-runtime/src/device/stream.ts" "$out" ||
    fail "--check names the drifted pinned seam"; fi
if lift; then fail "write mode exits 0 with a drifted pinned seam"; fi
cp "$keep" "$tree/$pinned"
lift --check || fail "--check after restoring the pinned seam"


bridged="packages/v1/shared/src/themePalettes.ts" seam="apps/web/src/v1/seam/packages/shared/src/themePalettes.ts"
grep -qF "\"$bridged\": \"$seam\"" "$tree/apps/web/src/v1/workspace-bridges.json" || fail "workspace-bridges.json lists $bridged"
grep -qF '"@goat/shared/themePalettes": "'"$seam"'"' "$tree/apps/web/src/v1/aliases.json" || fail "aliases.json answers @goat/shared/themePalettes from the seam"
cp "$tree/$seam" "$keep"
rm "$tree/$seam"
if lift --check; then fail "--check passes with a missing workspace bridge seam"; else
  grep -qF "bridge not implemented: seam/packages/shared/src/themePalettes.ts" "$out" || fail "--check names the missing workspace bridge seam"; fi
if lift; then fail "write mode exits 0 with a missing workspace bridge seam"; fi
cp "$keep" "$tree/$seam"
lift || fail "write mode after restoring the workspace bridge seam"
grep -qF "\"$bridged\": \"$seam\"" "$tree/apps/web/src/v1/workspace-bridges.json" || fail "write mode lists $bridged again"
[ -z "$(git -C "$tree" status --porcelain --untracked-files=all -- packages/v1)" ] || fail "the lift wrote inside packages/v1"
lift --check || fail "--check after restoring the workspace bridge seam"

lists="$(grep -l '^split:' "$tree"/scripts/v1-lift.d/*.txt | head -1)"
if [ -n "$lists" ]; then
  cp "$lists" "$keep"
  grep -v '^split:' "$keep" >"$lists"
  if lift --check; then fail "--check passes without the split: line"; else
    grep -q 'no lifted file needs\|is stale' "$out" || fail "--check names what the split modules import"; fi
  cp "$keep" "$lists"
  lift --check || fail "--check after restoring the split: line"
  printf 'split:apps/web/src/components/NoSuchFile.tsx apps/web/src/v1/seam/goat2\n' >>"$lists"
  if lift --check; then fail "--check passes with a split: line for no adapted lift"; else
    grep -qF "split: line names no adapted: lift: apps/web/src/components/NoSuchFile.tsx" "$out" ||
      fail "--check names the split: line without an adapted lift"; fi
  cp "$keep" "$lists"
  lift --check || fail "--check after removing the bad split: line"
  folder="$(grep -h '^split:' "$lists" | head -1 | awk '{print $2}')"
  part="$(find "$tree/$folder" -type f -name '*.tsx' | sort | head -1)"
  cp "$part" "$work/part"
  printf '// body-only change\n' >>"$part"
  if lift --check; then fail "--check passes with a changed split module"; else
    grep -qF "split folder differs from its pinned SHA-256: $folder" "$out" || fail "--check names the changed split folder"; fi
  cp "$work/part" "$part"
  lift --check || fail "--check after restoring the split module"
fi

[ "$fails" -eq 0 ] || { echo "test-v1-lift: $fails failure(s)"; exit 1; }
echo "test-v1-lift: ok"
