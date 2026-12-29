#!/usr/bin/env bash
set -euo pipefail
base=$(git rev-parse --verify --end-of-options "${1:?base}^{commit}")
head=$(git rev-parse --verify --end-of-options "${2:?candidate}^{commit}")
[[ $(git rev-parse HEAD) == "$head" ]] || { echo "policy requires the checked-out candidate" >&2; exit 1; }
git diff --quiet "$head" -- || { echo "candidate has uncommitted changes" >&2; exit 1; }
export RATCHET_BASE="$base"
policy="${RUNNER_TEMP:-$HOME/.cache/goat2/scratch}/goat-policy-$$"
mkdir -p "$(dirname "$policy")"
mkdir "$policy"
trap 'rm -rf "$policy"' EXIT
git archive "$base" scripts patches apps/web/v1-lift-manifest.json package.json pnpm-workspace.yaml pnpm-lock.yaml | tar -xf - -C "$policy"
git show "$head:tsconfig.base.json" > "$policy/tsconfig.base.json"
(cd "$policy" && pnpm --filter @goat2/monorepo install --frozen-lockfile --ignore-scripts)
node "$policy/scripts/check-discipline.ts" "$base" "$head"
node --input-type=module - "$policy" <<'JS'
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
const root = process.argv[2];
const rules = await import(pathToFileURL(root + '/scripts/lib/ratchets.ts'));
const read = dir => JSON.parse(readFileSync(dir + '/scripts/ratchets.json', 'utf8'));
const base = read(root), candidate = read('.');
for (const id of rules.RATCHET_IDS) {
  const max = base.ratchets[id].max, next = candidate.ratchets[id].max;
  if (![max, next].every(n => Number.isSafeInteger(n) && n >= 0) || next > max) throw Error('invalid or raised ceiling: ' + id);
}
const measured = rules.measureRepoRatchets(process.cwd());
if (rules.RATCHET_IDS.includes('test-files-total')) {
  const trusted = await import(pathToFileURL(root + '/scripts/lib/ratchet-test-bloat.ts'));
  const pinned = trusted.loadBaseRatchetConfig(process.cwd());
  for (const [id, limit] of Object.entries(pinned.measured)) {
    if (measured[id].reduce((n, item) => n + (item.weight ?? 1), 0) > limit) throw Error('growth against base: ' + id);
  }
}
for (const item of rules.evaluateRatchets(measured, base)) {
  if (item.current > candidate.ratchets[item.id].max) throw Error('base checker failed: ' + item.id + ' at ' + item.current);
}
JS
if [[ ${GITHUB_ACTIONS:-} == true ]]; then pnpm install --frozen-lockfile --ignore-scripts; fi
node --test scripts/check-discipline.test.ts
node scripts/check-discipline.ts "$base" "$head"
node scripts/check-ratchets.ts
