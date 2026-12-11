import test from 'node:test';
import assert from 'node:assert/strict';
import {
  innerStructFields,
  internalDependencyKeys,
  isLockField,
  isPubField,
  isV1SeamSource,
  rustProductionLineCount,
  v1SeamImports,
  v1SeamPkgV1ImportFinding,
  WEB_V1_INWARD_ALLOWED_TARGETS,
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

test('v1 seam imports: inward by path from GOAT 2 code, outward from lifted non-seam files', () => {
  const goat2 = [
    "import './v1/index.css';",
    "import { Icon } from '../v1/components/solar/index.tsx';",
    "import type { Port } from '@v1/surfaces';",
    "export { x } from '~/v1/lib/observeResize.ts';",
    "const lazy = import('../v1/seam/goat2/hostLoad.ts');",
    "import { client } from '../host/client.ts';",
    'import {',
    '  observeResize,',
    "} from '../v1/lib/observeResize.ts';",
  ].join('\n');
  assert.deepEqual(
    v1SeamImports('apps/web/src/settings/Page.tsx', goat2).map((item) => [item.line, item.direction]),
    [[2, 'inward'], [4, 'inward'], [5, 'inward'], [7, 'inward']],
  );
  assert.deepEqual(v1SeamImports('apps/web/src/main.tsx', goat2).map((item) => item.specifier)[0], './v1/index.css');

  // The v1 stylesheets are allowed by target, from main.tsx and from a browser test one folder down alike.
  const styles = ["import '../v1/index.css';", "import '../v1/seam/v1-entry.css';", "import '../v1/components/chat.css';"].join('\n');
  assert.deepEqual(
    v1SeamImports('apps/web/src/bot-home/Bot.browser.test.tsx', styles).map((item) => [item.target, WEB_V1_INWARD_ALLOWED_TARGETS.has(item.target)]),
    [
      ['apps/web/src/v1/index.css', true],
      ['apps/web/src/v1/seam/v1-entry.css', true],
      ['apps/web/src/v1/components/chat.css', false],
    ],
  );
  assert.ok(v1SeamImports('apps/web/src/main.tsx', goat2.split('\n')[0]!).every((item) => WEB_V1_INWARD_ALLOWED_TARGETS.has(item.target)));

  const lifted = [
    "import { useWebT } from '../../../i18n/index';",
    "import { cn } from '~/lib/utils';",
    "import { Sibling } from './Sibling.tsx';",
    "import config from '../../../../gt.config.json';",
  ].join('\n');
  assert.deepEqual(
    v1SeamImports('apps/web/src/v1/components/pullRequest/PullRequestCodeTab.tsx', lifted).map((item) => item.specifier),
    ['../../../i18n/index'],
  );
  assert.deepEqual(v1SeamImports('apps/web/src/v1/seam/goat2/forge/webI18n.ts', lifted), []);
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
  assert.deepEqual(v1SeamPkgV1ImportFinding('apps/web/src/v1/seam/thread/view.tsx', source), {
    ratchet: PKG_V1_ID,
    file: 'apps/web/src/v1/seam/thread/view.tsx',
    line: 2,
    detail: '@goat2/shared/thread, @goat2/client-runtime, @goat2/shared, @goat2/client-runtime/state',
  });
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/v1/seam/x.ts', 'import "@goat2/client-runtime";')?.line, 1);
});

test('v1-seam-pkg-v1-imports sees require, import-equals, import types, module mocks and multi-line imports', () => {
  const hit = (source: string) => v1SeamPkgV1ImportFinding('apps/web/src/v1/seam/x.ts', source)?.detail ?? null;
  assert.equal(hit('const shared = require("@goat2/shared");'), '@goat2/shared');
  assert.equal(hit('import runtime = require("@goat2/client-runtime");'), '@goat2/client-runtime');
  assert.equal(hit('type T = typeof import("@goat2/shared/thread");'), '@goat2/shared/thread');
  assert.equal(hit('vi.mock("@goat2/client-runtime/state", () => ({}));'), '@goat2/client-runtime/state');
  assert.equal(hit(['import {', '  a, // "quoted; comment"', '  b,', '} from "@goat2/shared";'].join('\n')), '@goat2/shared');
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/v1/seam/x.tsx', 'const v = <div />;\nimport("@goat2/shared");')?.line, 2);
});

test('v1-seam-pkg-v1-imports ignores import-looking comments and string contents', () => {
  const source = [
    '// import { a } from "@goat2/shared";',
    '/* export { b } from "@goat2/client-runtime"; */',
    'const doc = "import { c } from \'@goat2/shared\'";',
    'const tpl = `require("@goat2/client-runtime")`;',
    'const name = "@goat2/shared";',
  ].join('\n');
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/v1/seam/x.ts', source), null);
});

test('v1-seam-pkg-v1-imports ignores test files, other folders and other packages', () => {
  const source = 'import { a } from "@goat2/shared";';
  for (const file of [
    'apps/web/src/v1/seam/thread/view.test.tsx',
    'apps/web/src/v1/seam/thread/view.test.ts',
    'apps/web/src/v1/seam/__tests__/view.ts',
    'apps/web/src/v1/other/view.ts',
    'apps/web/src/seam/view.ts',
    'apps/web/src/v1/seam/types.d.ts',
    'apps/web/src/v1/seam/v1-entry.css',
  ]) {
    assert.equal(v1SeamPkgV1ImportFinding(file, source), null, file);
  }
  assert.equal(isV1SeamSource('apps/web/src/v1/seam/thread/view.tsx'), true);
  const unrelated = [
    'import { a } from "@goat2/sharedthing";',
    'import { b } from "@goat2/contracts";',
    'import { c } from "@goat2/client";',
    'import { d } from "./shared";',
    'const text = "@goat2/shared";',
  ].join('\n');
  assert.equal(v1SeamPkgV1ImportFinding('apps/web/src/v1/seam/x.ts', unrelated), null);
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
  const findings = ['a', 'b']
    .map((name) => v1SeamPkgV1ImportFinding(`apps/web/src/v1/seam/${name}.ts`, 'import { a } from "@goat2/shared";'))
    .filter((item): item is RatchetFinding => item !== null);
  assert.equal(findings.length, 2);
  assert.equal(status(findings, 1), 'fail');
  assert.equal(status(findings, 2), 'pass');
  assert.equal(status(findings, 3), 'lowerable');
});
