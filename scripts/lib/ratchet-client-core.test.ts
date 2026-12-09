import test from 'node:test';
import assert from 'node:assert/strict';
import * as NodePath from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  CLIENT_CORE_RATCHET_IDS,
  goat2ClientImportFindings,
  goat2ClientManifestFindings,
  isHostClientSource,
  measureClientCoreRatchets,
} from './ratchet-client-core.ts';

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), '../..');

test('host-client-lines counts the web host client facade and its split folder, tests excluded', () => {
  assert.equal(isHostClientSource('apps/web/src/host/client.ts'), true);
  assert.equal(isHostClientSource('apps/web/src/host/client/feeds.ts'), true);
  assert.equal(isHostClientSource('apps/web/src/host/client/nested/x.tsx'), true);
  assert.equal(isHostClientSource('apps/web/src/host/client/fleetUsageFeed.test.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/client.test.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/client.test-utils.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/clientResilience.test.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/clientFoo.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/store.ts'), false);
});

test('goat2-client-impure-imports flags every import outside contracts-rs and relative files', () => {
  const source = [
    'import type { MachineRef } from "@goat2/contracts-rs";',
    'import { a } from "./a.ts";',
    'import {',
    '  b,',
    '} from "react";',
    'export { c } from "../c.ts";',
    'export * from "react-native";',
    'import "electron";',
    'const lazy = await import("@goat/contracts");',
    'const req = require("node:fs");',
    '// import { d } from "react-dom";',
    '/* import { e } from "electron"; */',
    'const text = "import x from \'y\'";',
    'import { f } from "@goat2/contracts-rs/generated";',
  ].join('\n');
  const lines = (file: string, text: string) => goat2ClientImportFindings(file, text).map((f) => [f.line, f.detail]);
  // A finding points at the line that names the module.
  assert.deepEqual(lines('packages/goat2-client/src/x.ts', source), [
    [5, 'imports react'],
    [7, 'imports react-native'],
    [8, 'imports electron'],
    [9, 'imports @goat/contracts'],
    [10, 'imports node:fs'],
  ]);
  // Tests may also use vitest and node: builtins, nothing else.
  assert.deepEqual(
    lines('packages/goat2-client/src/x.test.ts', 'import { it } from "vitest";\nimport * as fs from "node:fs";\nimport { render } from "@testing-library/react";'),
    [[3, 'imports @testing-library/react']],
  );
});

test('goat2-client-impure-imports checks the manifest dependencies and the tsconfig lib', () => {
  const clean = goat2ClientManifestFindings(
    JSON.stringify({ dependencies: { '@goat2/contracts-rs': 'workspace:*' }, devDependencies: { typescript: 'catalog:', vitest: 'catalog:' } }),
    JSON.stringify({ compilerOptions: { lib: ['ESNext'], types: [] } }),
  );
  assert.deepEqual(clean, []);
  const dirty = goat2ClientManifestFindings(
    JSON.stringify({ dependencies: { '@goat2/contracts-rs': 'workspace:*', react: 'catalog:' }, peerDependencies: { 'react-native': '*' } }),
    JSON.stringify({ compilerOptions: { lib: ['ESNext', 'DOM'], types: ['node'] } }),
  );
  assert.deepEqual(dirty.map((f) => f.detail), [
    'dependencies names react',
    'peerDependencies names react-native',
    'tsconfig lib includes DOM',
    'tsconfig types is not empty',
  ]);
});

test('the repo measures both client-core ratchets', () => {
  const measured = measureClientCoreRatchets(repoRoot);
  assert.deepEqual(Object.keys(measured).sort(), [...CLIENT_CORE_RATCHET_IDS].sort());
  const files = measured['host-client-lines'].map((f) => f.file);
  assert.ok(files.includes('apps/web/src/host/client.ts'));
  assert.ok(files.includes('apps/web/src/host/client/feeds.ts'));
  assert.ok(files.every((file) => !file.includes('.test')));
  assert.deepEqual(measured['goat2-client-impure-imports'], []);
});
