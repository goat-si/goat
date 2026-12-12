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
  RUNTIME_ZONE_GLOBALS,
  runtimeZoneManifestFindings,
  runtimeZoneSourceFindings,
} from './ratchet-client-core.ts';

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), '../..');

test('host-client-lines counts the web host client facade and its split folder, tests excluded', () => {
  assert.equal(isHostClientSource('apps/web/src/host/client.ts'), true);
  assert.equal(isHostClientSource('apps/web/src/host/client/feeds.ts'), true);
  assert.equal(isHostClientSource('apps/web/src/host/client/nested/x.tsx'), true);
  assert.equal(isHostClientSource('apps/web/src/host/client/fleetUsageFeed.test.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/client/feeds.spec.ts'), false);
  assert.equal(isHostClientSource('apps/web/src/host/client/testing/helper.ts'), false);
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
    'const lazy = await import("@goat2/contracts");',
    'const req = require("node:fs");',
    '// import { d } from "react-dom";',
    '/* import { e } from "electron"; */',
    'const text = "import x from \'y\'";',
    'import { f } from "@goat2/contracts-rs/generated";',
    'const looks = \'require("react") import("react") ;import { x } from "react"\';',
    'const url = "//"; import g from "https://esm.sh/react";',
    'const json = await import("react", { with: { type: "json" } });',
    'const tpl = await import(`preact`);',
    'import h = require("react-dom");',
    'export type { I } from "electron";',
  ].join('\n');
  const lines = (file: string, text: string) => goat2ClientImportFindings(file, text).map((f) => [f.line, f.detail]);
  // A finding points at the line that names the module.
  assert.deepEqual(lines('packages/goat2-client/src/x.ts', source), [
    [5, 'imports react'],
    [6, 'imports ../c.ts, outside packages/goat2-client/src/'],
    [7, 'imports react-native'],
    [8, 'imports electron'],
    [9, 'imports @goat2/contracts'],
    [10, 'imports node:fs'],
    [16, 'imports https://esm.sh/react'],
    [17, 'imports react'],
    [18, 'imports preact'],
    [19, 'imports react-dom'],
    [20, 'imports electron'],
  ]);
  // Tests may also use vitest and node: builtins, nothing else.
  assert.deepEqual(
    lines('packages/goat2-client/src/x.test.ts', 'import { it } from "vitest";\nimport * as fs from "node:fs";\nimport { render } from "@testing-library/react";\nimport { x } from "vitest/utils";'),
    [[3, 'imports @testing-library/react']],
  );
  // testing/ is a published entry of the package, held to the production rule.
  assert.deepEqual(lines('packages/goat2-client/src/testing/scenario.ts', 'import { it } from "vitest";'), [[1, 'imports vitest']]);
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
  assert.deepEqual(
    goat2ClientManifestFindings(JSON.stringify({}), JSON.stringify({ compilerOptions: { types: [] } })).map((f) => f.detail),
    ['tsconfig lib is not set'],
  );
});

test('goat2-client-runtime-zone-impure-imports allows only Zone B packages, @goat2/client subpaths and runtime/ files', () => {
  const source = [
    'import type { ThreadId } from "@goat2/contracts";',
    'import { Schema } from "effect";',
    'import * as Option from "effect/Option";',
    'import type { MachineRef } from "@goat2/contracts-rs";',
    'import { relayError } from "@goat2/contracts/relay";',
    'import { scoped } from "@goat2/client/scoped-refs";',
    'import { home } from "@goat2/client/runtime/goatBot/home";',
    'import { sibling } from "./sibling.ts";',
    'import { vcs } from "../state/vcsRef.ts";',
    'import { everything } from "@goat2/client";',
    'import { settings } from "@goat2/shared/serverSettings";',
    'import type { Models } from "@goat2/client-runtime/state/models";',
    'import { useState } from "react";',
    'import { View } from "react-native";',
    'import { ipcRenderer } from "electron";',
    'import { joinPath } from "../../src/shared/path.ts";',
    'import { it } from "vitest";',
    'const lazy = await import("@goat2/contracts-rs-extra");',
  ].join('\n');
  const lines = (file: string, text: string) => runtimeZoneSourceFindings(file, text).map((f) => [f.line, f.detail]);
  assert.deepEqual(lines('packages/goat2-client/runtime/goatBot/x.ts', source), [
    [10, 'imports @goat2/client'],
    [11, 'imports @goat2/shared/serverSettings'],
    [12, 'imports @goat2/client-runtime/state/models'],
    [13, 'imports react'],
    [14, 'imports react-native'],
    [15, 'imports electron'],
    [16, 'imports ../../src/shared/path.ts, outside packages/goat2-client/runtime/'],
    [17, 'imports vitest'],
    [18, 'imports @goat2/contracts-rs-extra'],
  ]);
  // Tests may also use vitest and node: builtins.
  assert.deepEqual(
    lines('packages/goat2-client/runtime/goatBot/x.test.ts', 'import { it } from "vitest";\nimport * as fs from "node:fs";\nimport { x } from "@effect/vitest";\nimport { s } from "@goat2/shared";'),
    [[3, 'imports @effect/vitest'], [4, 'imports @goat2/shared']],
  );
  assert.equal(runtimeZoneSourceFindings('packages/goat2-client/runtime/x.ts', source).every((f) => f.ratchet === 'goat2-client-runtime-zone-impure-imports'), true);
});

test('goat2-client-runtime-zone-impure-imports refuses barrels, ambient DOM and declared globals off the allowlist', () => {
  const lines = (file: string, text: string) => runtimeZoneSourceFindings(file, text).map((f) => [f.line, f.detail]);
  assert.deepEqual(
    lines(
      'packages/goat2-client/runtime/a.ts',
      [
        '/// <reference lib="dom" />',
        '/// <reference types="node" />',
        '/// <reference path="../../src/dom.d.ts" />',
        'export * from "./home.ts";',
        'export * as botNotes from "./botNotes.ts";',
        'export { home } from "./home.ts";',
        'declare global { var document: unknown }',
        'declare module "react" {}',
        'declare const URL: unknown;',
      ].join('\n'),
    ),
    [
      [1, 'references lib dom'],
      [2, 'references types node'],
      [3, 'references path ../../src/dom.d.ts'],
      [4, 'export * from ./home.ts: Zone B has no barrels'],
      [5, 'export * from ./botNotes.ts: Zone B has no barrels'],
      [7, 'declare global'],
      [8, 'imports react'],
      [8, 'declare module react'],
    ],
  );
  // A declaration file (or a script without imports or exports) adds globals to the zone's program: only the allowlist.
  assert.deepEqual(
    lines(
      'packages/goat2-client/runtime/webGlobals.d.ts',
      [
        'interface URL { readonly href: string }',
        'declare var URL: { prototype: URL; new (url: string): URL };',
        'declare function atob(data: string): string;',
        'interface AbortSignal { readonly aborted: boolean }',
        'declare var document: unknown, window: unknown;',
        'interface HTMLElement {}',
        'type Element = unknown;',
        'declare namespace JSX {}',
      ].join('\n'),
    ),
    [
      [5, 'declares global document'],
      [5, 'declares global window'],
      [6, 'declares global HTMLElement'],
      [7, 'declares global Element'],
      [8, 'declares global JSX'],
    ],
  );
  assert.deepEqual(lines('packages/goat2-client/runtime/script.ts', 'var localStorage = {};\nfunction fetch() {}'), [
    [1, 'declares global localStorage'],
    [2, 'declares global fetch'],
  ]);
  assert.deepEqual([...RUNTIME_ZONE_GLOBALS].sort(), ['AbortSignal', 'File', 'TextDecoder', 'TextEncoder', 'URL', 'URLSearchParams', 'atob', 'btoa']);
});

test('goat2-client-runtime-zone-impure-imports checks runtime/tsconfig.json and the package exports', () => {
  const pkg = (exports: Record<string, unknown>) => JSON.stringify({ exports });
  const runtimeExport = { './runtime/*': { types: './runtime/*.ts', import: './runtime/*.ts' } };
  const tsconfig = JSON.stringify({ extends: '../../../tsconfig.base.json', compilerOptions: { lib: ['ESNext'], types: [] }, include: ['.'] });
  const details = (packageJson: string, runtimeTsconfig: string | null, hasRuntimeFiles = true) =>
    runtimeZoneManifestFindings(packageJson, runtimeTsconfig, hasRuntimeFiles).map((f) => f.detail);
  assert.deepEqual(details(pkg({ '.': './src/index.ts', ...runtimeExport }), tsconfig), []);
  assert.deepEqual(details(pkg({ '.': './src/index.ts' }), null, false), []);
  assert.deepEqual(details(pkg(runtimeExport), null), ['runtime/tsconfig.json is missing']);
  assert.deepEqual(
    details(
      pkg({
        '.': { types: './runtime/index.ts', import: './runtime/index.ts' },
        './runtime': './runtime/index.ts',
        './runtime/*': { types: './runtime/*.ts', import: './runtime/*.js' },
        './home': './runtime/goatBot/home.ts',
      }),
      JSON.stringify({ compilerOptions: { lib: ['ESNext', 'DOM.Iterable', 'WebWorker'], types: ['node'] }, include: ['.', '../src'] }),
    ),
    [
      'export . targets ./runtime/index.ts: Zone B is reachable only through ./runtime/*',
      'export ./runtime targets ./runtime/index.ts: Zone B is reachable only through ./runtime/*',
      'export ./runtime/* targets ./runtime/*.js: Zone B is reachable only through ./runtime/*',
      'export ./home targets ./runtime/goatBot/home.ts: Zone B is reachable only through ./runtime/*',
      'tsconfig lib includes DOM.Iterable',
      'tsconfig lib includes WebWorker',
      'tsconfig types is not empty',
      'tsconfig include ../src leaves packages/goat2-client/runtime/',
    ],
  );
  assert.deepEqual(details(pkg(runtimeExport), JSON.stringify({ compilerOptions: {} })), ['tsconfig lib is not set', 'tsconfig types is not empty']);
});

test('goat2-client-impure-imports keeps src/ inside src/, without lib references or declared globals', () => {
  const lines = (file: string, text: string) => goat2ClientImportFindings(file, text).map((f) => [f.line, f.detail]);
  assert.deepEqual(
    lines(
      'packages/goat2-client/src/shared/x.ts',
      [
        '/// <reference lib="dom" />',
        'import { a } from "./a.ts";',
        'import { b } from "../hostClient/b.ts";',
        'import { home } from "../../runtime/goatBot/home.ts";',
        'import { model } from "../../../client-runtime/src/state/models.ts";',
        'import vector from "../../fixtures/golden/phone-hello.json" with { type: "json" };',
        'export * from "./c.ts";',
        'declare global { var document: unknown }',
      ].join('\n'),
    ),
    [
      [1, 'references lib dom'],
      [4, 'imports ../../runtime/goatBot/home.ts, outside packages/goat2-client/src/'],
      [5, 'imports ../../../client-runtime/src/state/models.ts, outside packages/goat2-client/src/'],
      [6, 'imports ../../fixtures/golden/phone-hello.json, outside packages/goat2-client/src/'],
      [8, 'declare global'],
    ],
  );
  // Tests may read the package's golden fixtures, never the other zone.
  assert.deepEqual(
    lines('packages/goat2-client/src/shared/x.test.ts', 'import vector from "../../fixtures/golden/phone-hello.json" with { type: "json" };\nimport { home } from "../../runtime/goatBot/home.ts";'),
    [[2, 'imports ../../runtime/goatBot/home.ts, outside packages/goat2-client/src/']],
  );
  assert.deepEqual(lines('packages/goat2-client/src/globals.d.ts', 'declare var URL: unknown;'), [[1, 'declares global URL']]);
  // The manifest may name Zone B's packages; src/ still may not import them (above).
  assert.deepEqual(
    goat2ClientManifestFindings(
      JSON.stringify({ dependencies: { '@goat2/contracts-rs': 'workspace:*', '@goat2/contracts': 'workspace:*', effect: 'catalog:', '@goat2/shared': 'workspace:*' } }),
      JSON.stringify({ compilerOptions: { lib: ['ESNext', 'ES2022.Intl'], types: [] }, include: ['src', 'runtime'] }),
    ).map((f) => f.detail),
    ['dependencies names @goat2/shared', 'tsconfig include runtime leaves packages/goat2-client/src/'],
  );
});

test('the repo measures every client-core ratchet', () => {
  const measured = measureClientCoreRatchets(repoRoot);
  assert.deepEqual(Object.keys(measured).sort(), [...CLIENT_CORE_RATCHET_IDS].sort());
  const files = measured['host-client-lines'].map((f) => f.file);
  assert.ok(files.includes('apps/web/src/host/client.ts'));
  assert.ok(files.includes('apps/web/src/host/client/hostClient.ts'));
  assert.ok(files.every((file) => !file.includes('.test')));
  assert.deepEqual(measured['goat2-client-impure-imports'], []);
  assert.deepEqual(measured['goat2-client-runtime-zone-impure-imports'], []);
});
