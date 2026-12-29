import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { RULE_IDS, addedLines, countEffectiveCodeLines, inspectDiffBudget, inspectLine, measureTsFunctions, parseDiff } from './check-discipline.ts';

const examples = [
  ['test-fixed-sleep', 'src/a.test.ts', 'await sleep(20);', 'src/a.ts'], // discipline-allow: test-fixed-sleep intentional fixture
  ['test-wall-clock', 'src/a.test.ts', 'expect(Date.now()).toBe(1);', 'src/a.ts'],
  ['test-unreasoned-skip', 'src/a.test.ts', 'test.skip("x", f);', 'src/a.ts'], // discipline-allow: test-unreasoned-skip intentional fixture
  ['test-static-markup-or-css-class', 'src/a.test.tsx', 'renderToStaticMarkup(<App />);', 'src/a.tsx'], // discipline-allow: test-static-markup-or-css-class intentional fixture
  ['test-self-assertion', 'src/a.test.ts', 'expect(val).toBe(val);', 'src/a.ts'], // discipline-allow: test-self-assertion intentional fixture
  ['no-stub', 'src/a.ts', 'todo!()', 'src/a.test.ts'],
  ['no-secret-dump', 'scripts/a.sh', 'ps aux', 'src/a.ts'],
  ['no-disk-rule-break', 'scripts/a.sh', 'npm install', 'src/a.ts'], // discipline-allow: no-disk-rule-break intentional fixture
  ['suppression-reason', 'src/a.ts', '// @ts-ignore', 'docs/a.md'], // discipline-allow: suppression-reason intentional fixture
  ['comment-history-slop', 'src/a.ts', '// Wave 2 temporary fix', 'docs/a.md'],
];
test('registry matches examples 1:1', () => {
  assert.deepEqual(examples.map(e => e[0]).sort(), [...RULE_IDS].sort());
});
for (const [id, path, text, other] of examples) test(id, () => {
  assert(inspectLine(path, text).some(x => x.id === id));
  assert(!inspectLine(other, text).some(x => x.id === id));
  assert(!inspectLine(path, text, `// discipline-allow: ${id} required for fixture`).some(x => x.id === id));
  assert(inspectLine(path, text, `// discipline-allow: ${id} `).some(x => x.id === id));
});
test('parses added lines and line numbers', () => {
  assert.deepEqual(parseDiff('+++ b/a.ts\n@@ -2,0 +3,2 @@\n+x\n+y\n'), [{path:'a.ts',line:3,text:'x'}, {path:'a.ts',line:4,text:'y'}]);
});
test('accepts reasoned suppressions, skip, invariants and rejects string-spoofed allow', () => {
  assert.equal(inspectLine('a.test.ts', '#[ignore = "broken"] // why').length, 0);
  assert.equal(inspectLine('a.ts', '// @ts-ignore -- upstream type bug').length, 0);
  assert.equal(inspectLine('a.test.ts', 'expect(clock.now()).toEqual(Date.now());').length, 0);
  assert.equal(inspectLine('a.rs', '// SAFETY: lock held (PR #12)').length, 0);
  assert.equal(inspectLine('a.ts', 'const u = "https://x/Wave 2";').length, 0);
  assert(inspectLine('a.ts', 'todo!()', 'const s = "// discipline-allow: no-stub spoof";').some(x => x.id === 'no-stub'));
  assert.equal(inspectLine('a.ts', 'const re = /["\']/; // Wave 2 note').filter(x => x.id === 'comment-history-slop').length, 1);
  assert.equal(inspectLine('a.ts', 'return /["\']/;// Wave 2 note').filter(x => x.id === 'comment-history-slop').length, 1);
  assert.equal(inspectLine('a.rs', "fn f<'a>(x: &str) { todo!() } // discipline-allow: no-stub valid").length, 0);
  assert.equal(inspectLine('a.rs', '/// Note which stream each lane of a row mirrors.').length, 0);
  assert.equal(inspectLine('a.rs', '*state = "for now";').length, 0);
  assert(inspectLine('a.rs', '#[test] // Wave 2 hack').some(x => x.id === 'comment-history-slop'));
  assert(inspectLine('a.rs', 'todo!()', '*s = "// discipline-allow: no-stub spoof";').some(x => x.id === 'no-stub'));
  assert(inspectLine('a.ts', 'expect(el).toHaveStyle({ color: "red" });').length === 0); // discipline-allow: test-static-markup-or-css-class fixture
  assert(inspectLine('a.test.tsx', 'expect(el).toHaveStyle({ color: "red" });').some(x => x.id === 'test-static-markup-or-css-class')); // discipline-allow: test-static-markup-or-css-class fixture
  for (const bad of ['// Arrange', '// Phase 1:', '// Let me handle this', '// const old = 1;', '// TODO fix later', ' * @param {string} x']) {
    assert(inspectLine('a.ts', bad).some(x => x.id === 'comment-history-slop'), bad);
  }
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
test('inspectDiffBudget enforces Orca per-path no-growth, sibling/ratio/size/comment caps, T3 note, and train skip', () => {
  assert.equal(countEffectiveCodeLines('// c\n\n/* b\nc */\nconst a = 1;\n'), 1);
  const run = (opts) => inspectDiffBudget({ baseDirFiles: () => ['Composer.test.tsx'], ...opts });
  const ids = (opts) => run(opts).findings.map(x => x.id);
  const lines = (n) => 'const x = 1;\n'.repeat(n);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/big.ts', added: 5, deleted: 0 }], addedLines: [], readBaseFile: () => lines(520), readHeadFile: () => lines(525) }), ['orca-per-path-no-growth']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/big.ts', added: 0, deleted: 5 }], addedLines: [], readBaseFile: () => lines(520), readHeadFile: () => lines(515) }), []);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/fn.ts', added: 210, deleted: 0 }], addedLines: [], readHeadFile: () => `export function bigFn() {\n${lines(205)}}\n` }), ['orca-function-budget']);
  assert.equal(measureTsFunctions(`export function r() { const re = /\\{/; }\nexport function g<T>(\n  { a }: { a: T },\n): { b: T } {\n${lines(5)}  return { b: a };\n}\n`).get('g')?.lines, 10);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/wrap.ts', added: 1, deleted: 0 }], addedLines: [], readHeadFile: () => 'export type { Foo } from "./real.ts";\n' }), ['no-wrapper-reexport']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'scripts/ratchets.json', added: 1, deleted: 1 }], addedLines: [], isTrainOrMerge: true, readBaseFile: () => '{"ratchets":{"test-files-total":{"max":10}}}', readHeadFile: () => '{"ratchets":{"test-files-total":{"max":11}}}' }), ['ratchet-ceiling-raised']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 5, deleted: 0 }], addedLines: Array.from({ length: 5 }, (_, i) => ({ path: 'apps/web/src/a.ts', line: i + 1, text: '// block' })) }), ['comment-block-over-4-lines']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 5, deleted: 0 }], addedLines: ['/**', ' * a', ' * b', ' * c', ' */'].map((text, i) => ({ path: 'apps/web/src/a.ts', line: i + 1, text })) }), []);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/ComposerWave2.test.tsx', added: 40, deleted: 0 }], addedLines: [{ path: 'apps/web/src/ComposerWave2.test.tsx', line: 1, text: 'test("x", () => {});' }] }), ['test-no-duplicate-sibling-file']);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/ComposerBar.tsx', added: 120, deleted: 0 }, { status: 'A', path: 'apps/web/src/ComposerBar.test.tsx', added: 95, deleted: 0 }], addedLines: [] }), []);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 40, deleted: 0 }, { status: 'M', path: 'apps/web/src/a.test.ts', added: 160, deleted: 0 }], addedLines: [] }), ['test-bloat-ratio']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.test.ts', added: 160, deleted: 200 }], addedLines: [] }), []);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 600, deleted: 10 }], addedLines: [] }), ['pr-oversized-diff']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 600, deleted: 10 }], addedLines: [], subjects: ['refactor(web): split'] }), []);
  assert.deepEqual(ids({
    files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 70, deleted: 0 }],
    addedLines: Array.from({ length: 35 }, (_, i) => [{ path: 'apps/web/src/a.ts', line: i * 2 + 1, text: '// prose' }, { path: 'apps/web/src/a.ts', line: i * 2 + 2, text: 'const x = 1;' }]).flat(),
  }), ['comment-bloat-ratio']);
  const noteRun = run({
    files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 100, deleted: 0 }, { status: 'M', path: 'apps/web/src/a.test.ts', added: 80, deleted: 0 }],
    addedLines: Array.from({ length: 8 }, (_, i) => ({ path: 'apps/web/src/a.test.ts', line: i + 1, text: `test('t${i}', () => {});` })),
  });
  assert.deepEqual(noteRun.findings, []);
  assert.equal(noteRun.notes[0]?.id, 't3-test-growth');
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 900, deleted: 0 }], addedLines: [], isTrainOrMerge: true }), []);
});
