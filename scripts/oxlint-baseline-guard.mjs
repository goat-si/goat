import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const baselinePath = 'scripts/oxlint-baseline.json';

function validate(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Baseline must be an object');
  for (const [key, count] of Object.entries(value)) {
    if (!Number.isSafeInteger(count) || count <= 0) throw new Error(`Invalid baseline count for ${key}`);
  }
}

export function compareBaselines(previous, current) {
  validate(previous);
  validate(current);
  return Object.entries(current).flatMap(([key, count]) => {
    if (!Object.hasOwn(previous, key)) return [`${key}: new entry (${count})`];
    return count > previous[key] ? [`${key}: ${previous[key]} -> ${count}`] : [];
  });
}

export function evaluateGuard(previous, current, allowIncrease) {
  const increases = compareBaselines(previous, current);
  return { ok: increases.length === 0 || allowIncrease, increases };
}

function main() {
  // Fail closed if the checkout is not the merge commit or its parent is unavailable.
  execFileSync('git', ['rev-parse', '--verify', 'HEAD^2'], { stdio: 'ignore' });
  execFileSync('git', ['cat-file', '-e', 'HEAD^1^{commit}'], { stdio: 'ignore' });
  const current = JSON.parse(readFileSync(baselinePath, 'utf8'));
  validate(current);
  const parentEntry = execFileSync('git', ['ls-tree', 'HEAD^1', '--', baselinePath], { encoding: 'utf8' });
  if (!parentEntry.trim()) {
    console.log('First-parent baseline does not exist; accepting initial baseline.');
    return;
  }
  const previous = JSON.parse(execFileSync('git', ['show', `HEAD^1:${baselinePath}`], { encoding: 'utf8' }));
  const result = evaluateGuard(previous, current, process.env.ALLOW_LINT_BASELINE_INCREASE === 'true');
  if (result.increases.length) console.log(`Oxlint baseline increases:\n${result.increases.join('\n')}`);
  if (!result.ok) throw new Error('Fix the increases or request the lint-baseline-increase label.');
  console.log(result.increases.length ? 'Baseline increase permitted by label.' : 'Oxlint baseline did not increase.');
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { main(); } catch (error) { console.error(`Oxlint baseline guard: ${error.message}`); process.exitCode = 1; }
}
