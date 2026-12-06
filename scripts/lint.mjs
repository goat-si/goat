import { spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';

const baselinePath = 'scripts/oxlint-baseline.json';
const result = spawnSync(process.execPath, ['node_modules/oxlint/bin/oxlint', '--format', 'json', '--threads', '2'], { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 });
if (result.error || result.status !== 0) {
  console.error(result.error || result.stderr || result.stdout);
  process.exit(1);
}
let diagnostics;
try { diagnostics = JSON.parse(result.stdout).diagnostics; } catch { console.error('Could not parse oxlint output'); process.exit(1); }
if (!Array.isArray(diagnostics)) throw new Error('oxlint did not return diagnostics');
const counts = {};
for (const d of diagnostics) {
  if (!d.filename || !d.code) throw new Error('oxlint returned a diagnostic without file or rule');
  const key = `${d.filename}::${d.code}`;
  counts[key] = (counts[key] ?? 0) + 1;
}
const baseline = JSON.parse(readFileSync(baselinePath, 'utf8'));
if (process.argv.includes('--lower')) {
  const lowered = Object.fromEntries(Object.entries(baseline).filter(([key]) => counts[key] > 0).map(([key, count]) => [key, Math.min(count, counts[key])]));
  writeFileSync(baselinePath, `${JSON.stringify(lowered, null, 2)}\n`);
  console.log('Lowered existing oxlint baseline counts; new violations must still be fixed.');
  process.exit(0);
}
let failed = false;
for (const key of new Set([...Object.keys(counts), ...Object.keys(baseline)])) {
  const actual = counts[key] ?? 0, expected = baseline[key] ?? 0;
  if (actual !== expected) {
    console.error(`${key}: ${expected} baseline -> ${actual} current`);
    failed = true;
  }
}
if (failed) {
  console.error('Fix new violations; after removing existing violations run pnpm lint:lower and commit the reduced baseline.');
  process.exit(1);
}
console.log(`oxlint: ${diagnostics.length} baseline violations across ${Object.keys(counts).length} file/rule pairs`);
