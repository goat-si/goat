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
git archive "$base" scripts patches apps/web/v1-lift-manifest.json package.json pnpm-workspace.yaml pnpm-lock.yaml \
  'apps/*/package.json' 'packages/*/package.json' 'tools/*/package.json' | tar -xf - -C "$policy"
if [[ ! -e "$policy/scripts/run-policy.sh" ]]; then
  git show "$head:tsconfig.base.json" > "$policy/tsconfig.base.json"
  git diff --exit-code --quiet "$base" "$head" -- scripts/check-layers.py scripts/check-frontend-layers.py
fi
(cd "$policy" && pnpm --filter @goat2/monorepo --filter @goat2/web install --frozen-lockfile --ignore-scripts)
node "$policy/scripts/check-discipline.ts" "$base" "$head"
NODE_PATH="$policy/apps/web/node_modules" PYTHONSAFEPATH=1 node --input-type=module - "$policy" <<'JS'
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
const root = process.argv[2];
const rules = await import(pathToFileURL(root + '/scripts/lib/ratchets.ts'));
const read = dir => JSON.parse(readFileSync(dir + '/scripts/ratchets.json', 'utf8'));
const base = read(root), candidate = read('.');
const load = name => import(pathToFileURL(root + '/scripts/lib/' + name + '.ts'));
const trusted = rules.RATCHET_IDS.includes('test-files-over-1000') ? await load('ratchet-test-bloat') : null;
for (const id of rules.RATCHET_IDS) {
  const max = base.ratchets[id].max, next = candidate.ratchets[id].max;
  if (![max, next].every(n => Number.isSafeInteger(n) && n >= 0) ||
      (next > max && !trusted?.REPORT_ONLY_RATCHET_IDS.has(id))) throw Error('invalid or raised ceiling: ' + id);
}
const baseline = (dir, file) => JSON.parse(readFileSync(dir + '/scripts/' + file, 'utf8'));
const files = execFileSync('git', ['ls-files', '-z'], {encoding:'utf8', maxBuffer: 64 * 1024 * 1024}).split('\0').filter(Boolean);
const readFile = file => {
  try { return readFileSync(file, 'utf8'); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
};
const seams = await load('unwired-seams');
const known = baseline(root, 'unwired-seams-baseline.json');
const proposed = baseline('.', 'unwired-seams-baseline.json');
const actual = seams.auditUnwiredSeams({files, read: readFile});
for (const entry of seams.evaluateSeams(actual, known)) {
  const next = proposed.seams[entry.id];
  if (entry.status === 'fail' || !Number.isSafeInteger(next.count) || next.count !== next.items.length ||
      next.count > entry.max || next.items.some(item => !known.seams[entry.id].items.includes(item) && !entry.moved.includes(item))) {
    throw Error('base seam check failed: ' + entry.id);
  }
}
const perf = await load('perf-guards');
const perfFiles = perf.listPerfGuardRepoFiles(process.cwd());
const guards = perf.measurePerfGuards({files: perfFiles, read: readFile});
const allow = baseline(root, 'perf-guards-allowlist.json'), next = baseline('.', 'perf-guards-allowlist.json');
for (const entry of perf.evaluatePerfGuards(guards, allow, file => perfFiles.includes(file))) {
  const sites = new Set(allow.guards[entry.id].map(item => item.site));
  if (entry.newViolations.length || next.guards[entry.id].some(item => !sites.has(item.site))) {
    throw Error('base performance guard failed: ' + entry.id);
  }
}
const regex = await load('regex-linear-scan');
const previous = baseline(root, 'regex-linear-baseline.json');
const scan = regex.scanRegexLinearRepo(process.cwd());
if (regex.compareBaselineToTrustedBase(previous, baseline('.', 'regex-linear-baseline.json')).status === 'fail' ||
    regex.evaluateRegexLinear(scan.violations, previous).added.length || scan.badAllowComments.length) {
  throw Error('base linear regex check failed');
}
const measured = rules.measureRepoRatchets(process.cwd());
if (trusted) {
  const pinned = trusted.loadBaseRatchetConfig(process.cwd());
  for (const [id, limit] of Object.entries(pinned.measured)) {
    if (measured[id].reduce((n, item) => n + (item.weight ?? 1), 0) > limit) throw Error('growth against base: ' + id);
  }
}
const liftedBase = baseline(root, 'lifted-v1-package-files.json').files ?? {};
const liftedNext = baseline('.', 'lifted-v1-package-files.json').files ?? {};
const liftedBaseSet = new Set(Object.entries(liftedBase).flatMap(([d, list]) => list.map(f => d + f)));
for (const [d, list] of Object.entries(liftedNext)) {
  if (!Array.isArray(list)) throw Error('invalid lifted-v1-package-files.json');
  for (const f of list) {
    if (!liftedBaseSet.has(d + f)) throw Error('lifted-v1-package-files.json gained entry: ' + d + f);
    if (!files.includes(d + f)) throw Error('base checker failed: lifted-v1-package-stale-files: ' + d + f);
  }
}
for (const item of rules.evaluateRatchets(measured, base)) {
  if (item.status === 'report' || item.id === 'lifted-v1-package-stale-files') continue;
  if (item.current > candidate.ratchets[item.id].max) throw Error('base checker failed: ' + item.id + ' at ' + item.current);
}
JS
if [[ ${GITHUB_ACTIONS:-} == true ]]; then pnpm install --frozen-lockfile --ignore-scripts; fi
node --test scripts/check-discipline.test.ts
node scripts/check-discipline.ts "$base" "$head"
node scripts/check-ratchets.ts
