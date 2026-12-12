import test from 'node:test';
import assert from 'node:assert/strict';
import {
  innerStructFields,
  internalDependencyKeys,
  isLockField,
  isPubField,
  isV1SeamSource,
  rustProductionLineCount,
  v1SeamPkgV1ImportFinding,
} from './ratchet-part-hot-w4.ts';
import { evaluateRatchets, RATCHET_IDS, type RatchetConfig, type RatchetFinding, type RatchetId } from './ratchets.ts';

test('Inner fields: one per declaration across comments, attributes, multi-line generics and fn pointers', () => {
  const source = [
    'pub struct Other {',
    '    ignored: u8,',
    '}',
    '',
    'pub struct Inner {',
    '    doorbell: OnceLock<Doorbell>,',
    '    /// A doc comment with a field: name in it.',
    '    pub(crate) opts: HostOptions,',
    '    /* a block',
    '       comment */',
    '    #[cfg(test)]',
    '    pub(crate) merge_shutdown: tokio::sync::Mutex<',
    '        HashMap<ThreadId, u64>,',
    '    >,',
    '    pub hook: Mutex<Option<Box<dyn Fn(&Host) -> bool + Send>>>,',
    '    store: Arc<dyn ThreadStore>,',
    '    sessions: RwLock<Vec<Session>>,',
    '}',
  ].join('\n');
  const fields = innerStructFields(source);
  assert.deepEqual(fields.map((field) => field.name), ['doorbell', 'opts', 'merge_shutdown', 'hook', 'store', 'sessions']);
  assert.equal(fields[2]?.line, 12);
  assert.deepEqual(fields.filter(isLockField).map((field) => field.name), ['merge_shutdown', 'hook', 'sessions']);
  assert.deepEqual(fields.filter(isPubField).map((field) => field.name), ['hook']);
  assert.throws(() => innerStructFields('pub struct Outer {\n}\n'), /struct Inner not found/u);
});

test('internal deps: goat2-* keys of [dependencies] only, dotted tables included', () => {
  const manifest = [
    '[package]',
    'name = "goat2-host-core"',
    '[dependencies]',
    'goat2-contracts.workspace = true',
    'goat2-mesh = { workspace = true, features = ["x"] }',
    'serde.workspace = true',
    '[dependencies] # reopened with a note',
    'goat2-noted.workspace = true',
    '[dependencies.goat2-fleet]',
    'workspace = true',
    "[target.'cfg(unix)'.dependencies]",
    'goat2-unix-only.workspace = true',
    '[dev-dependencies]',
    'goat2-host-testkit.workspace = true',
  ].join('\n');
  assert.deepEqual(internalDependencyKeys(manifest), [
    { line: 4, name: 'goat2-contracts' },
    { line: 5, name: 'goat2-mesh' },
    { line: 8, name: 'goat2-noted' },
    { line: 9, name: 'goat2-fleet' },
  ]);
});

test('host-core production lines drop each test item once, wherever it sits', () => {
  // A test module at the top, production after it, a #[test] fn nested in the module, a comment between the
  // attribute and a second module, and a cfg(test) fn: 5 production lines remain.
  const source = [
    '#[cfg(test)]',
    'mod tests {',
    '    #[test]',
    '    fn a() {}',
    '}',
    'pub fn production() {',
    '    let s = "#[cfg(test)] mod fake { }";',
    '}',
    '#[cfg(test)]',
    '// The facade keeps the whole-Host test.',
    'mod more {',
    '}',
    '#[cfg(test)]',
    'fn helper() {}',
    'pub struct Kept;',
    'pub struct AlsoKept;',
  ].join('\n');
  assert.equal(rustProductionLineCount(source), 5);
  assert.equal(rustProductionLineCount('fn only() {}\n'), 1);
});

const PKG_V1_ID = 'v1-seam-pkg-v1-imports';

test('v1-seam-pkg-v1-imports counts a non-test seam file importing @goat2/shared or @goat2/client-runtime, once per file', () => {
  const source = [
    'import { a } from "react";',
    'import type { Thread } from "@goat2/shared/thread";',
    'import { b } from "@goat2/client-runtime";',
    'export { c } from "@goat2/shared";',
    'const lazy = await import("@goat2/client-runtime/state");',
  ].join('\n');
  assert.deepEqual(v1SeamPkgV1ImportFinding('apps/web/src/HintTooltip.tsx', source), {
    ratchet: PKG_V1_ID,
    file: 'apps/web/src/HintTooltip.tsx',
    line: 2,
    detail: '@goat2/shared/thread, @goat2/client-runtime, @goat2/shared, @goat2/client-runtime/state',
  });
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/surfaces.ts', 'import "@goat2/client-runtime";')?.line, 1);
});

test('v1-seam-pkg-v1-imports sees require, import-equals, import types, module mocks and multi-line imports', () => {
  const hit = (source: string) => v1SeamPkgV1ImportFinding('apps/web/src/surfaces.ts', source)?.detail ?? null;
  assert.equal(hit('const shared = require("@goat2/shared");'), '@goat2/shared');
  assert.equal(hit('import runtime = require("@goat2/client-runtime");'), '@goat2/client-runtime');
  assert.equal(hit('type T = typeof import("@goat2/shared/thread");'), '@goat2/shared/thread');
  assert.equal(hit('vi.mock("@goat2/client-runtime/state", () => ({}));'), '@goat2/client-runtime/state');
  assert.equal(hit(['import {', '  a, // "quoted; comment"', '  b,', '} from "@goat2/shared";'].join('\n')), '@goat2/shared');
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/HintTooltip.tsx', 'const v = <div />;\nimport("@goat2/shared");')?.line, 2);
});

test('v1-seam-pkg-v1-imports also counts relative paths that reach packages/shared or packages/client-runtime', () => {
  const hit = (source: string) => v1SeamPkgV1ImportFinding('apps/web/src/surfaces.ts', source)?.detail ?? null;
  assert.equal(hit('import { a } from "../../../packages/shared/src/a";'), '../../../packages/shared/src/a');
  assert.equal(hit('export * from "../../../packages/client-runtime/src/state/index.ts";'), '../../../packages/client-runtime/src/state/index.ts');
  assert.equal(hit('import runtime from "../../../packages/client-runtime";'), '../../../packages/client-runtime');
  assert.equal(hit('const s = () => import("../../../packages/shared/src/git.ts");'), '../../../packages/shared/src/git.ts');
  assert.equal(hit('import { a } from "../../../packages/contracts/src/a";'), null);
  assert.equal(hit('import { a } from "./shared/a";\nimport { b } from "../client-runtime/b";'), null);
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/surfaces.ts', 'export const a = 1;\nimport { b } from "../../../packages/shared/src/b";')?.line, 2);
});

test('v1-seam-pkg-v1-imports ignores import-looking comments and string contents', () => {
  const source = [
    '// import { a } from "@goat2/shared";',
    '/* export { b } from "@goat2/client-runtime"; */',
    'const doc = "import { c } from \'@goat2/shared\'";',
    'const tpl = `require("@goat2/client-runtime")`;',
    'const name = "@goat2/shared";',
  ].join('\n');
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/surfaces.ts', source), null);
});

test('v1-seam-pkg-v1-imports ignores test files, other folders and other packages', () => {
  const source = 'import { a } from "@goat2/shared";';
  for (const file of [
    'apps/web/src/thread/view.test.tsx',
    'apps/web/src/thread/view.test.ts',
    'apps/web/src/__tests__/view.ts',
    'apps/web/src/other/view.ts',
    'apps/web/src/app/Workspace.tsx',
    'apps/web/src/components/ChatView.tsx',
    'apps/web/src/types.d.ts',
    'apps/web/src/lift-entry.css',
  ]) {
    assert.equal(v1SeamPkgV1ImportFinding(file, source), null, file);
  }
  assert.equal(isV1SeamSource('apps/web/src/surfaces.ts'), true);
  assert.equal(isV1SeamSource('apps/web/src/narrowEntries.test.ts'), false);
  const unrelated = [
    'import { a } from "@goat2/sharedthing";',
    'import { b } from "@goat2/contracts";',
    'import { c } from "@goat2/client";',
    'import { d } from "./shared";',
    'const text = "@goat2/shared";',
  ].join('\n');
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/surfaces.ts', unrelated), null);
});

test('v1-seam-pkg-v1-imports fails the check once the count exceeds its ceiling', () => {
  const status = (findings: RatchetFinding[], max: number) => {
    const measured = Object.fromEntries(RATCHET_IDS.map((id) => [id, [] as RatchetFinding[]])) as Record<RatchetId, RatchetFinding[]>;
    measured[PKG_V1_ID] = findings;
    const config = {
      baselineCommit: 'test',
      ratchets: Object.fromEntries(RATCHET_IDS.map((id) => [id, { max: id === PKG_V1_ID ? max : 0, description: id }])),
    } as RatchetConfig;
    return evaluateRatchets(measured, config).find((item) => item.id === PKG_V1_ID)?.status;
  };
  const findings = ['surfaces', 'solarEntry']
    .map((name) => v1SeamPkgV1ImportFinding(`apps/web/src/${name}.ts`, 'import { a } from "@goat2/shared";'))
    .filter((item): item is RatchetFinding => item !== null);
  assert.equal(findings.length, 2);
  assert.equal(status(findings, 1), 'fail');
  assert.equal(status(findings, 2), 'pass');
  assert.equal(status(findings, 3), 'lowerable');
});

