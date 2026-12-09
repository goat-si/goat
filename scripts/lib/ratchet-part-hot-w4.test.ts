import test from 'node:test';
import assert from 'node:assert/strict';
import {
  innerStructFields,
  internalDependencyKeys,
  isLockField,
  isPubField,
  rustProductionLineCount,
  v1SeamImports,
  WEB_V1_INWARD_ALLOWED_TARGETS,
} from './ratchet-part-hot-w4.ts';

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
