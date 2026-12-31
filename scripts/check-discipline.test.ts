import '../packages/shared/src/testing/gitEnv.setup.ts';
import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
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
  for (const reason of ['', 'x', '12345678901']) assert(inspectLine(path, text, `// discipline-allow: ${id} ${reason}`).some(x => x.id === id));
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
  assert.equal(inspectLine('a.rs', "fn f<'a>(x: &str) { todo!() } // discipline-allow: no-stub parser fixture").length, 0);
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
test('a moved file re-checks only the lines the change adds to it', t => {
  const dir = mkdtempSync(join(tmpdir(), 'discipline-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-c', 'commit.gpgsign=false', ...args], { cwd: dir, encoding: 'utf8', windowsHide: true });
  const body = 'await sleep(20);\nexpect(1).toBe(1);\n'; // discipline-allow: test-fixed-sleep fixture text for the rename case
  git('init', '-q'); mkdirSync(join(dir, 'src')); mkdirSync(join(dir, 'lib'));
  writeFileSync(join(dir, 'src/a.test.ts'), body);
  writeFileSync(join(dir, 'src/h.ts'), '// a1\n// a2\n// a3\n// a4\n\n/**\n * b1\n * b2\n */\nexport const a = 1;\n// d1\nexport const b = 2;\n');
  git('add', '.'); git('commit', '-qm', 'base');
  const base = git('rev-parse', 'HEAD').trim();
  git('mv', 'src/a.test.ts', 'lib/a.test.ts');
  writeFileSync(join(dir, 'lib/a.test.ts'), body + 'await sleep(30);\n'); // discipline-allow: test-fixed-sleep fixture text for the rename case
  writeFileSync(join(dir, 'src/h.ts'), '// c1\n// c2\n\n// d2\nexport const a = 1;\nexport const b = 2;\n');
  git('add', '.'); git('commit', '-qm', 'move');
  assert.deepEqual(addedLines(['HEAD^', 'HEAD'], dir).filter(x => x.path === 'lib/a.test.ts'), [{ path: 'lib/a.test.ts', line: 3, text: 'await sleep(30);' }]); // discipline-allow: test-fixed-sleep fixture text for the rename case
  const cli = spawnSync(process.execPath, [fileURLToPath(new URL('./check-discipline.ts', import.meta.url)), base, 'HEAD'], { cwd: dir, encoding: 'utf8' });
  assert(!cli.stderr.includes('incomplete diff'), cli.stderr);
});
test('a large diff passes with a size note, and a train must still match its declared tree', t => {
  const dir = mkdtempSync(join(tmpdir(), 'discipline-train-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-c', 'commit.gpgsign=false', ...args], {cwd: dir, encoding: 'utf8'}).trim();
  git('init', '-q'); git('commit', '-qm', 'base', '--allow-empty');
  const base = git('rev-parse', 'HEAD'), entries = [];
  for (const pr of [1, 2]) {
    writeFileSync(join(dir, pr + '.ts'), 'work();\n'.repeat(251));
    git('add', '.'); git('commit', '-qm', 'train: aggregate');
    entries.push({pr, sha: git('rev-parse', 'HEAD')});
  }
  const manifest = join(dir, 'manifest.json');
  const check = verified => spawnSync(process.execPath, [fileURLToPath(new URL('./check-discipline.ts', import.meta.url)), base, 'HEAD'], {
    cwd: dir, encoding: 'utf8', env: {PATH: process.env.PATH, GITHUB_HEAD_REF: 'train/fake', DISCIPLINE_SKIP_PR_BUDGET: '1', DISCIPLINE_TRAIN: verified, DISCIPLINE_MANIFEST: manifest},
  });
  writeFileSync(manifest, JSON.stringify(entries));
  for (const verified of ['0', '1']) {
    const result = check(verified);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /note \[pr-oversized-diff\]: net \+502 production lines.*split/);
  }
  writeFileSync(manifest, JSON.stringify(entries.slice(0, 1)));
  const partial = check('1');
  assert.equal(partial.status, 1); assert.match(partial.stderr, /train tree differs/);
  for (const invalid of [[], [{}], entries.concat(entries)]) {
    writeFileSync(manifest, JSON.stringify(invalid));
    const result = check('1');
    assert.equal(result.status, 1); assert.match(result.stderr, /invalid verified train manifest/);
  }
});

test('a train folds stacked and independent members to one exact tree', t => {
  const dir = mkdtempSync(join(tmpdir(), 'discipline-stack-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-c', 'commit.gpgsign=false', ...args], {cwd: dir, encoding: 'utf8'}).trim();
  const rows = Array.from({length: 20}, (_, i) => `row${i}();`), manifest = join(dir, '.git/manifest.json');
  const branch = (name, from, text, tests = 40) => {
    git('checkout', '-q', '-B', name, from);
    writeFileSync(join(dir, 'shared.ts'), text.join('\n')); writeFileSync(join(dir, name + '.ts'), 'work();\n');
    writeFileSync(join(dir, name + '.test.ts'), 'run();\n'.repeat(tests)); git('add', '.'); git('commit', '-qm', name);
    return git('rev-parse', 'HEAD');
  };
  git('init', '-q'); git('commit', '-qm', 'root', '--allow-empty');
  const start = branch('start', 'HEAD', rows), one = rows.with(2, 'parent();'), two = rows.with(2, 'child();').with(8, 'child();');
  const parent = branch('parent', start, one), child = branch('child', parent, two), leaf = branch('leaf', child, two.with(8, 'leaf();'));
  const solo = branch('solo', start, rows.with(14, 'solo();')), base = branch('moved', start, rows.with(19, 'moved();'));
  const forkPoint = new Map([[parent, start], [child, parent], [leaf, child], [solo, start]]);
  const gate = (from, head, train = '0') => spawnSync(process.execPath, [fileURLToPath(new URL('./check-discipline.ts', import.meta.url)), from, head], {
    cwd: dir, encoding: 'utf8', env: {PATH: process.env.PATH, DISCIPLINE_TRAIN: train, DISCIPLINE_MANIFEST: manifest},
  });
  const check = (shas, train = '1') => {
    writeFileSync(manifest, JSON.stringify(shas.map((sha, i) => ({pr: i + 1, sha}))));
    return gate(base, 'HEAD', train);
  };
  for (const [sha, from] of forkPoint) assert.equal(gate(from, sha).status, 0);
  for (const [from, sha] of [[start, leaf], [start, branch('big', start, rows, 101)]]) assert.match(gate(from, sha).stderr, /test-bloat-ratio/);
  for (const members of [[parent, child, leaf], [parent, solo, child, leaf], [solo, parent, child, leaf]]) {
    git('checkout', '-q', '-B', 'train', base);
    for (const sha of members) {
      git('read-tree', '-u', '--reset', git('merge-tree', '--write-tree', '--merge-base=' + forkPoint.get(sha), 'HEAD', sha));
      git('commit', '-qm', 'member');
    }
    assert.equal(git('show', 'HEAD:shared.ts'), two.with(8, 'leaf();').with(14, members.includes(solo) ? 'solo();' : rows[14]).with(19, 'moved();').join('\n'));
    assert.equal(check(members).status, 0, check(members).stderr);
    assert.match(check(members, '0').stderr, /test-bloat-ratio/);
    assert.match(check(members.slice(0, -1)).stderr, /train tree differs/);
    writeFileSync(join(dir, 'extra.ts'), 'undeclared();\n'); git('add', '.'); git('commit', '-qm', 'extra');
    assert.match(check(members).stderr, /train tree differs/);
  }
});

test('inspectDiffBudget enforces Orca per-path no-growth, sibling/ratio/size/comment caps, T3 note, including trains', () => {
  assert.equal(countEffectiveCodeLines('// c\n\n/* b\nc */\nconst a = 1;\n'), 1);
  const run = (opts) => inspectDiffBudget({ baseDirFiles: () => ['Composer.test.tsx'], ...opts });
  const ids = (opts) => run(opts).findings.map(x => x.id);
  const lines = (n) => 'const x = 1;\n'.repeat(n);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/big.ts', added: 5, deleted: 0 }], addedLines: [], readBaseFile: () => lines(520), readHeadFile: () => lines(525) }), ['orca-per-path-no-growth']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/big.ts', added: 0, deleted: 5 }], addedLines: [], readBaseFile: () => lines(520), readHeadFile: () => lines(515) }), []);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/fn.ts', added: 210, deleted: 0 }], addedLines: [], readHeadFile: () => `export function bigFn() {\n${lines(205)}}\n` }), ['orca-function-budget']);
  assert.equal(measureTsFunctions(`export function r() { const re = /\\{/; }\nexport function g<T>(\n  { a }: { a: T },\n): { b: T } {\n${lines(5)}  return { b: a };\n}\n`).get('g')?.lines, 10);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/wrap.ts', added: 1, deleted: 0 }], addedLines: [], readHeadFile: () => 'export type { Foo } from "./real.ts";\n' }), ['no-wrapper-reexport']);
  const limits = (max) => JSON.stringify({ ratchets: { 'test-files-over-1000': { max },
    'test-files-total': { max: 1 }, 'test-lines-total': { max: 1 }, 'comment-lines-total': { max: 1 } } });
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'scripts/ratchets.json', added: 1, deleted: 1 }], addedLines: [], verifiedTrain: true, readBaseFile: () => limits(10), readHeadFile: () => limits(11) }), ['ratchet-ceiling-raised']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 5, deleted: 0 }], addedLines: Array.from({ length: 5 }, (_, i) => ({ path: 'apps/web/src/a.ts', line: i + 1, text: '// block' })) }), ['comment-block-over-4-lines']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 5, deleted: 0 }], addedLines: ['/**', ' * a', ' * b', ' * c', ' */'].map((text, i) => ({ path: 'apps/web/src/a.ts', line: i + 1, text })) }), []);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/ComposerWave2.test.tsx', added: 40, deleted: 0 }], addedLines: [{ path: 'apps/web/src/ComposerWave2.test.tsx', line: 1, text: 'test("x", () => {});' }] }), ['test-no-duplicate-sibling-file']);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'apps/web/src/EditorBar.tsx', added: 120, deleted: 0 }, { status: 'A', path: 'apps/web/src/EditorBar.test.tsx', added: 95, deleted: 0 }], addedLines: [] }), []);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added: 40, deleted: 0 }, { status: 'M', path: 'apps/web/src/a.test.ts', added: 160, deleted: 0 }], addedLines: [] }), ['test-bloat-ratio']);
  assert.deepEqual(ids({ files: [{ status: 'M', path: 'apps/web/src/a.test.ts', added: 160, deleted: 200 }], addedLines: [] }), []);
  assert.deepEqual(ids({ files: [{ status: 'A', path: 'crates/x/tests/support/h.rs', added: 120, deleted: 0 }, { status: 'M', path: 'crates/x/tests/a_tests.rs', added: 2, deleted: 300 }], addedLines: [], readBaseFile: () => lines(300), readHeadFile: () => lines(120) }), []);
  for (const [added, noted] of [[510, []], [511, ['pr-oversized-diff']], [50_000, ['pr-oversized-diff']]]) {
    const sized = run({ files: [{ status: 'M', path: 'apps/web/src/a.ts', added, deleted: 10 }], addedLines: [] });
    assert.deepEqual(sized.findings, []);
    assert.deepEqual(sized.notes.map(n => n.id), noted);
  }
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
});

import * as disciplineAst from './lib/discipline-ast.ts';

test('qualified function budgets survive line moves, JSX and method name reuse', () => {
  const code = `const View = React.memo((p: Props) => (
    <div>{p.ok && (p.x ? p.x : /if|for/.source)}</div>
  ));
  class A { run() { if (ready) go(); } }
  class B { run() {} }
  const api = { run: () => flag ?? 0 };
  function outer() { function run() {} }
  { const f = () => 0; } { const f = () => 1; }`;
  const stats = disciplineAst.measureTsFunctions(code);
  assert.deepEqual([...stats.keys()], [...disciplineAst.measureTsFunctions('\n' + code).keys()]);
  assert.equal(stats.size, 8);
  assert.deepEqual(stats.get('View'), { line: 1, lines: 3, branches: 2 });
  assert.equal(stats.get('A.run')?.branches, 1);
  assert.equal(stats.get('B.run')?.branches, 0);
  assert.equal(stats.get('api.run')?.branches, 1);
  assert.equal(stats.get('outer.run')?.line, 7);
  assert.deepEqual(disciplineAst.measureTsFunctions('const id = <T>(a: T) => {\n// if\n\nreturn a;\n}', 'file.ts').get('id'), { line: 1, lines: 3, branches: 0 });
});

test('wrapper detection follows multiline exports and imported local aliases only', () => {
  for (const code of ['export {\n A, B\n} from "./a";\nexport * from "./b";', 'import { A as B } from "./a";\nexport { B as A };', 'import X from "./x"; export default X;']) {
    assert(disciplineAst.isWrapper(code, 'wrap.ts'), code);
  }
  for (const code of ['export {};', 'import "./side-effect"; export * from "./a";', 'import X from "./x"; export default X();', 'export * from "./a"; export const y = 1;']) {
    assert(!disciplineAst.isWrapper(code, 'wrap.ts'), code);
  }
});

test('test syntax records every occurrence, excludes strings, real data IO and stronger checks', () => {
  const scan = (code) => disciplineAst.testQuality(code, 'a.test.tsx').map(({ id, line }) => [id, line]);
  assert.deepEqual(scan(`vi.mock('a'); vi.doMock('b');
fs.readFileSync(new URL('./view.tsx', import.meta.url), 'utf8');
const file = path.join(root, 'impl.ts');
readFileSync(file);
expect(spy).toHaveBeenCalled();
expect(obj.x).toStrictEqual(obj.x); assert.deepEqual(obj.x, obj.x);
it.skipIf(bad)('name', f); test.skip.each(rows)('case', f);
expect(el.classList.contains('on')).toBe(true);
expect(html).toContain('px-2');
renderToStaticMarkup(<App />);`), [
    ['test-module-mock', 1], ['test-module-mock', 1], ['test-source-oracle', 2], ['test-source-oracle', 4],
    ['test-bare-called', 5], ['test-self-assertion', 6], ['test-self-assertion', 6],
    ['test-unreasoned-skip', 7], ['test-unreasoned-skip', 7],
    ['test-static-markup-or-css-class', 8], ['test-static-markup-or-css-class', 9], ['test-static-markup-or-css-class', 10],
  ]);
  assert.deepEqual(scan(`const text = "vi.mock('a'); expect(x).toBe(x);";
const re = /test.skip|renderToString|sleep/; // discipline-allow: test-unreasoned-skip comment parser fixture it.skip('reason')
fs.readFileSync(join(root, 'records.json')); readFileSync(new URL('./data.csv', import.meta.url));
expect(spy).not.toHaveBeenCalled(); expect(spy).toHaveBeenCalledWith(1);
expect(lookup('px-2')).toBe('ok'); expect(obj.x).toBe(other.x); expect(next()).toBe(next());`), []);
});

test('asserted clocks respect scoped fake timers, timeout polling excludes ordinary DOM waits', () => {
  const ids = (code) => disciplineAst.testQuality(code, 'a.test.ts').map(f => f.id);
  assert.deepEqual(ids(`test('fake', () => { vi.useFakeTimers(); expect(
    Date.now()).toBe(0); });
test('real', () => { expect(
  Date.now() - start
).toBeLessThan(80); assert.ok(
  performance.now() < deadline
); });`), ['test-wall-clock', 'test-wall-clock']);
  assert.deepEqual(ids(`describe('fake', () => {
  beforeEach(() => vi.useFakeTimers());
  it('fixed', () => { expect(
    Date.now()).toBe(0); });
  it('restored', () => { vi.useRealTimers(); expect(
    Date.now()).toBe(0); });
});
const elapsed = performance.now() - start; expect(elapsed).toBeLessThan(20);`), ['test-wall-clock', 'test-wall-clock']);
  assert.deepEqual(ids(`await expect.poll(check, { timeout: 1000 }).toBe(true);
await retry(check, { timeout: 100 });
await waitFor(() => expect(screen.getByRole('button')).toBeVisible());
await waitFor(() => expect(screen.getByText('ok')).toBeVisible(), {timeout: 100});
await page.getByText('ready').waitFor({ timeout: 1000 });`), ['test-polling-timeout', 'test-polling-timeout']);
});

function changes(path, before, after, options = {}) {
  const addedLines = after.split('\n').map((text, i) => ({path, text, line: i + 1}));
  const files = [{path, status: before ? 'M' : 'A', added: addedLines.length, deleted: 0}];
  return inspectDiffBudget({files, addedLines, readBaseFile: () => before, readHeadFile: () => after,
    inspectAdded: true, ...options}).findings.map(f => f.id);
}

test('native test limits reject a single extra line and ignore formatting', () => {
  for (const path of ['tests/a.rs', 'ATests.swift', 'src/testDebug/F.kt', 'a_test.go']) {
    const cap = path.endsWith('.rs') ? 1000 : 800, code = 'run();\n'.repeat(cap);
    const over = code + 'run();\n';
    const hit = (a, b) => changes(path, a, b).includes('orca-per-path-no-growth');
    assert(!hit('', code) && hit('', over) && !hit(over, over + '// why') && hit(over, over + 'run();'), path);
  }
  const inline = '#[cfg(all(test, unix))]\nmod specs {\n' + 'run();\n'.repeat(510) + 'thread::sleep(d);\n}'; // discipline-allow: test-fixed-sleep inline module fixture
  assert.deepEqual(changes('src/lib.rs', '', inline), ['test-fixed-sleep', 'test-bloat-ratio']);
  for (const [path, text] of [['ATests.swift', 'throw XCTSkip("why")'], ['ATest.kt', '@Ignore'], ['ATest.java', '@Disabled']]) {
    assert.deepEqual(changes(path, '', text), ['test-unreasoned-skip']);
    assert.deepEqual(changes(path, '', 'expect(className).toContain("name")'), []);
  }
});

test('legacy metrics shrink per function and per test rule without borrowing', () => {
  for (const body of ['run();\n'.repeat(201), 'if (a) b();'.repeat(41)]) {
    const fn = s => 'const View = memo(() => {\n' + s + '\n});';
    assert.deepEqual(changes('v.ts', fn(body), fn(body)), []);
    assert.deepEqual(changes('v.ts', fn(body), fn(body + 'if (c) d();')), ['orca-function-budget']);
  }
  const path = 'v.test.ts', mock = "vi.mock('x');", read = "readFileSync('src/app.ts');";
  assert.deepEqual(changes(path, mock, mock), []);
  assert.deepEqual(changes(path, mock, read, {verifiedTrain: true}), ['test-source-oracle']);
  assert.deepEqual(changes(path, mock, "readFileSync('src/component')"), ['test-source-oracle']);
  assert.deepEqual(changes(path, mock, mock + mock), ['test-module-mock']);
  const waived = '// discipline-allow: test-module-mock OS boundary under test\n' + mock;
  assert.deepEqual(changes(path, waived, mock + '\n' + waived), ['test-module-mock']);
  assert.deepEqual(changes(path, mock, waived + '\n' + mock), []);
  assert.deepEqual(changes(path, '', '// discipline-allow: test-module-mock isolated OS boundary\n' + mock + read), ['test-source-oracle']);
});

test('waivers are local and cannot lift the file cap', () => {
  const code = 'run();\n'.repeat(501);
  assert.deepEqual(changes('a.ts', '', '// file-size-ok: old escape\n' + code, {verifiedTrain: true}), ['orca-per-path-no-growth']);
  assert.deepEqual(changes('a.rs', '', '/// Contract\n'.repeat(6)), []);
  assert.deepEqual(changes('a.rs', '', '// detail\n\n'.repeat(5)), ['comment-block-over-4-lines']);
  const files = ['a.spec.ts', 'a.test.ts'].map(path => ({path, status: 'A', added: 3, deleted: 0}));
  assert.equal(inspectDiffBudget({files, addedLines: []}).findings.length, 2);
  assert.throws(() => changes('scripts/ratchets.json', '{}', '{'));
});
