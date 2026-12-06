import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { inspectLine, parseDiff } from './check-discipline.ts';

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
