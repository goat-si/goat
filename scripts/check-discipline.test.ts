import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { addedLines, inspectLine, parseDiff } from './check-discipline.ts';

const examples = [
  ['test-fixed-sleep', 'src/a.test.ts', 'await sleep(20);', 'src/a.ts'], // discipline-allow: test-fixed-sleep intentional fixture
  ['test-wall-clock', 'src/a.test.ts', 'expect(Date.now()).toBe(1);', 'src/a.ts'],
  ['test-unreasoned-skip', 'src/a.test.ts', 'test.skip("x", f);', 'src/a.ts'], // discipline-allow: test-unreasoned-skip intentional fixture
  ['no-stub', 'src/a.ts', 'todo!()', 'src/a.test.ts'],
  ['no-secret-dump', 'scripts/a.sh', 'ps aux', 'src/a.ts'],
  ['no-disk-rule-break', 'scripts/a.sh', 'npm install', 'src/a.ts'], // discipline-allow: no-disk-rule-break intentional fixture
  ['suppression-reason', 'src/a.ts', '// @ts-ignore', 'docs/a.md'], // discipline-allow: suppression-reason intentional fixture
];
for (const [id, path, text, other] of examples) test(id, () => {
  assert(inspectLine(path, text).some(x => x.id === id));
  assert(!inspectLine(other, text).some(x => x.id === id));
  assert(!inspectLine(path, text, `// discipline-allow: ${id} required for fixture`).some(x => x.id === id));
  assert(inspectLine(path, text, `// discipline-allow: ${id} `).some(x => x.id === id));
});
test('parses added lines and line numbers', () => {
  assert.deepEqual(parseDiff('+++ b/a.ts\n@@ -2,0 +3,2 @@\n+x\n+y\n'), [{path:'a.ts',line:3,text:'x'}, {path:'a.ts',line:4,text:'y'}]);
});
test('accepts reasoned suppressions, skip and injected clock', () => {
  assert.equal(inspectLine('a.test.ts', '#[ignore = "broken"] // why').length, 0);
  assert.equal(inspectLine('a.ts', '// @ts-ignore -- upstream type bug').length, 0);
  assert.equal(inspectLine('a.test.ts', 'expect(clock.now()).toEqual(Date.now());').length, 0);
});
test('a moved file re-checks only the lines the change adds to it', () => {
  const dir = mkdtempSync(join(tmpdir(), 'discipline-'));
  try {
    const git = (...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-c', 'commit.gpgsign=false', ...args], { cwd: dir, encoding: 'utf8', windowsHide: true });
    const body = 'await sleep(20);\nexpect(1).toBe(1);\n'; // discipline-allow: test-fixed-sleep fixture text for the rename case
    git('init', '-q');
    mkdirSync(join(dir, 'src'));
    writeFileSync(join(dir, 'src/a.test.ts'), body);
    git('add', '.'); git('commit', '-qm', 'base');
    mkdirSync(join(dir, 'lib'));
    git('mv', 'src/a.test.ts', 'lib/a.test.ts');
    writeFileSync(join(dir, 'lib/a.test.ts'), body + 'await sleep(30);\n'); // discipline-allow: test-fixed-sleep fixture text for the rename case
    git('add', '.'); git('commit', '-qm', 'move');
    assert.deepEqual(addedLines(['HEAD^', 'HEAD'], dir), [{ path: 'lib/a.test.ts', line: 3, text: 'await sleep(30);' }]); // discipline-allow: test-fixed-sleep fixture text for the rename case
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
