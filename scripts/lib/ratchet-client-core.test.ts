import test from 'node:test';
import assert from 'node:assert/strict';
import * as NodePath from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  CLIENT_CORE_RATCHET_IDS,
  clientZoneSources,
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
    JSON.stringify({ compilerOptions: { lib: ['ESNext'], types: [] }, include: ['src'] }),
  );
  assert.deepEqual(clean, []);
  const dirty = goat2ClientManifestFindings(
    JSON.stringify({ dependencies: { '@goat2/contracts-rs': 'workspace:*', react: 'catalog:' }, peerDependencies: { 'react-native': '*' } }),
    JSON.stringify({ compilerOptions: { lib: ['ESNext', 'DOM'], types: ['node'] }, include: ['src'] }),
  );
  assert.deepEqual(dirty.map((f) => f.detail), [
    'dependencies names react',
    'peerDependencies names react-native',
    'tsconfig lib includes dom',
    'tsconfig types is not empty',
  ]);
  assert.deepEqual(
    goat2ClientManifestFindings(JSON.stringify({}), JSON.stringify({ compilerOptions: { types: [] } })).map((f) => f.detail),
    ['tsconfig lib is not set', 'tsconfig include is not set'],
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
  assert.deepEqual(
    lines(
      'packages/goat2-client/runtime/state/y.ts',
      [
        'export * as React from "react";',
        'import { x } from "@goat2/client/runtime/../../client-runtime/src/state/models";',
        'declare const document: { title: string };',
        'declare const URL: { new (input: string): { href: string } };',
        'const storage = (globalThis as unknown as { localStorage: unknown }).localStorage;',
        'const g = globalThis;',
        'export const title = () => document.title;',
      ].join('\n'),
    ),
    [
      [1, 'imports react'],
      [1, 'export * from react: Zone B has no barrels'],
      [2, 'imports @goat2/client/runtime/../../client-runtime/src/state/models'],
      [3, 'declares document: Zone B reads only the globals of packages/goat2-client/runtime/webGlobals.d.ts'],
      [4, 'declares URL: Zone B reads only the globals of packages/goat2-client/runtime/webGlobals.d.ts'],
      [5, 'reads globalThis: Zone B reads only the globals of packages/goat2-client/runtime/webGlobals.d.ts'],
      [6, 'reads globalThis: Zone B reads only the globals of packages/goat2-client/runtime/webGlobals.d.ts'],
    ],
  );
  // Production code never imports a test module, which may use vitest and node: (both zones); no amd-dependency directives.
  assert.deepEqual(
    lines(
      'packages/goat2-client/runtime/state/z.ts',
      '/// <amd-dependency path="react" />\nimport { fixture } from "./z.test.ts";\nimport { other } from "@goat2/client/runtime/state/vcsRef.test";\nimport { spec } from "../y.spec";',
    ),
    [
      [1, 'amd-dependency directive'],
      [2, 'imports test module ./z.test.ts'],
      [3, 'imports test module @goat2/client/runtime/state/vcsRef.test'],
      [4, 'imports test module ../y.spec'],
    ],
  );
  assert.deepEqual(goat2ClientImportFindings('packages/goat2-client/src/shared/a.ts', 'import { b } from "./b.test.ts";').map((f) => f.detail), ['imports test module ./b.test.ts']);
  assert.deepEqual(lines('packages/goat2-client/runtime/state/z.test.ts', 'import { helper } from "./helper.test.ts";'), []);
  // A module declaration file declares module-scoped names, not globals.
  assert.deepEqual(lines('packages/goat2-client/runtime/types.d.ts', 'export interface Row { readonly id: string }'), []);
  // Tests run in Node and may declare what they construct there (runtime/storageMigration.test.ts: DOMException).
  assert.deepEqual(
    lines('packages/goat2-client/runtime/y.test.ts', 'import { it } from "vitest";\ndeclare const DOMException: new (m: string, n: string) => Error;\nconst g = globalThis;'),
    [],
  );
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
      [9, 'declares URL: Zone B reads only the globals of packages/goat2-client/runtime/webGlobals.d.ts'],
    ],
  );
  // Only runtime/webGlobals.d.ts adds globals to the zone's program: allowlisted names with their listed members.
  assert.deepEqual(
    lines(
      'packages/goat2-client/runtime/webGlobals.d.ts',
      [
        'interface URL { readonly href: string; searchParams: URLSearchParams; toString(): string }',
        'declare var URL: { prototype: URL; new (url: string): URL };',
        'declare function atob(data: string): string;',
        'interface AbortSignal { readonly aborted: boolean }',
        'declare var document: unknown, window: unknown;',
        'interface HTMLElement {}',
        'type Element = unknown;',
        'declare namespace JSX {}',
        'interface URL { createObjectURL(blob: unknown): string }',
        'declare var TextDecoder: { prototype: TextDecoder; new (): TextDecoder; canDecode(label: string): boolean };',
        'interface File extends Blob { readonly name: string }',
        'declare var TextEncoder: any;',
        'interface URLSearchParams { [Symbol.iterator](): IterableIterator<[string, string]>; [Symbol.asyncIterator](): unknown }',
      'declare class URL { static canParse(url: string): boolean; constructor(url: string); href: string }',
      'declare namespace URL { function canParse(url: string): boolean }',
      'declare enum TextEncoder { A }',
      'type AbortSignal = { aborted: boolean; any: unknown };',
      'declare function URL(input: string): string;',
      ].join('\n'),
    ),
    [
      [5, 'declares global document'],
      [5, 'declares global window'],
      [6, 'declares global HTMLElement'],
      [7, 'declares global Element'],
      [8, 'declares global JSX'],
      [9, 'declares URL.createObjectURL, not on the allowlist'],
      [10, 'declares TextDecoder.canDecode, not on the allowlist'],
      [11, 'declares File extending another type'],
      [12, 'declares TextEncoder without a member list'],
      [13, 'declares URLSearchParams.[Symbol.asyncIterator], not on the allowlist'],
      [14, 'declares URL as a class: runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions'],
      [15, 'declares URL as a namespace: runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions'],
      [16, 'declares TextEncoder as an enum: runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions'],
      [17, 'declares AbortSignal as a type alias: runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions'],
      [18, 'declares URL as a function: runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions'],
    ],
  );
  assert.deepEqual(lines('packages/goat2-client/runtime/script.ts', 'var localStorage = {};\nfunction fetch() {}'), [
    [1, 'declares global localStorage outside packages/goat2-client/runtime/webGlobals.d.ts'],
    [2, 'declares global fetch outside packages/goat2-client/runtime/webGlobals.d.ts'],
  ]);
  assert.deepEqual(lines('packages/goat2-client/runtime/more.d.ts', 'interface URL { canParse(url: string): boolean }'), [
    [1, 'declares global URL outside packages/goat2-client/runtime/webGlobals.d.ts'],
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
      'tsconfig lib includes dom.iterable',
      'tsconfig lib includes webworker',
      'tsconfig types is not empty',
      'tsconfig include ../src leaves packages/goat2-client/runtime/',
    ],
  );
  assert.deepEqual(details(pkg(runtimeExport), JSON.stringify({ compilerOptions: {}, include: ['.'] })), ['tsconfig lib is not set', 'tsconfig types is not empty']);
  // Options inherited through extends count: TypeScript resolves the chain.
  const inherited = new Map([
    ['/virtual/base.json', JSON.stringify({ compilerOptions: { paths: { '@goat2/contracts': ['./dom.ts'] }, jsx: 'react-jsx', jsxImportSource: 'react', lib: ['ESNext', 'DOM'] } })],
  ]);
  assert.deepEqual(
    runtimeZoneManifestFindings(
      pkg(runtimeExport),
      JSON.stringify({ extends: '/virtual/base.json', compilerOptions: { types: [] }, include: ['.'] }),
      true,
      inherited,
    ).map((f) => f.detail),
    ['tsconfig lib includes dom', 'tsconfig sets paths', 'tsconfig sets jsx', 'tsconfig sets jsxImportSource'],
  );
  assert.deepEqual(
    details(pkg(runtimeExport), JSON.stringify({ extends: './missing.json', compilerOptions: { lib: ['ESNext'], types: [] }, include: ['.'] })).map((d) => d.replace(/'.*missing\.json'/u, "'missing.json'")),
    ["tsconfig error: Cannot read file 'missing.json'."],
  );
  assert.deepEqual(details(pkg(runtimeExport), JSON.stringify({ compilerOptions: { lib: ['ESNext'], types: [] } })), ['tsconfig include is not set']);
  // Options that remap an allowed specifier or inject an import the scanner never sees.
  assert.deepEqual(
    details(
      pkg(runtimeExport),
      JSON.stringify({
        compilerOptions: {
          lib: ['ESNext'], types: [], paths: { '@goat2/contracts': ['./dom.ts'] }, baseUrl: '.', typeRoots: ['./types'],
          customConditions: ['react-native'], jsx: 'react-jsx', jsxImportSource: 'preact', moduleResolution: 'bundler', module: 'preserve',
        },
        include: ['.'],
      }),
    ),
    ['tsconfig sets paths', 'tsconfig sets baseUrl', 'tsconfig sets typeRoots', 'tsconfig sets customConditions', 'tsconfig sets jsx', 'tsconfig sets jsxImportSource'],
  );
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
  // TypeScript's pre-processor skips export * as ns from: the AST reads it.
  assert.deepEqual(
    lines(
      'packages/goat2-client/src/forge-definitions/x.ts',
      [
        'export * as github from "./github.ts";',
        'export * as React from "react";',
        'export * as v1 from "../../../client-runtime/src/state/models.ts";',
        'export type * as Contracts from "@goat2/contracts";',
        'import { a } from "@goat2/contracts-rs/../shared/x";',
      ].join('\n'),
    ),
    [
      [2, 'imports react'],
      [3, 'imports ../../../client-runtime/src/state/models.ts, outside packages/goat2-client/src/'],
      [4, 'imports @goat2/contracts'],
      [5, 'imports @goat2/contracts-rs/../shared/x'],
    ],
  );
  // The manifest may name Zone B's packages; src/ still may not import them (above).
  assert.deepEqual(
    goat2ClientManifestFindings(
      JSON.stringify({
        exports: { '.': './src/index.ts', './oracle': { import: './oracle/cli.ts' }, './golden': './fixtures/golden/phone-hello.json', './runtime/*': './runtime/*.ts' },
      }),
      JSON.stringify({ compilerOptions: { lib: ['ESNext'], types: [] }, include: ['src'] }),
    ).map((f) => f.detail),
    ['export ./oracle targets ./oracle/cli.ts: exports reach only ./src/ and ./runtime/', 'export ./golden targets ./fixtures/golden/phone-hello.json: exports reach only ./src/ and ./runtime/'],
  );
  assert.deepEqual(
    goat2ClientManifestFindings(
      JSON.stringify({ exports: { './frame': { browser: './src/../../client-runtime/src/device/frame.ts', import: './src/shared/path.ts' }, './runtime-notes': './src/runtimeNotes.ts' } }),
      JSON.stringify({ compilerOptions: { lib: ['ESNext'], types: [] }, include: ['src'] }),
    ).map((f) => f.detail),
    ['export ./frame targets ./src/../../client-runtime/src/device/frame.ts: exports reach only ./src/ and ./runtime/'],
  );
  assert.deepEqual(runtimeZoneManifestFindings(JSON.stringify({ exports: { './runtime-notes': './src/runtimeNotes.ts' } }), null, false), []);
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
  const scanned = clientZoneSources(repoRoot);
  assert.ok(scanned.zoneA.includes('packages/goat2-client/src/index.ts'));
  assert.ok(scanned.zoneA.includes('packages/goat2-client/src/shared/modelShortName.ts'));
  assert.ok(scanned.zoneB.includes('packages/goat2-client/runtime/webGlobals.d.ts'));
  assert.ok(scanned.zoneB.includes('packages/goat2-client/runtime/goatBot/face.ts'));
  assert.ok(scanned.zoneB.includes('packages/goat2-client/runtime/storageMigration.test.ts'));
});
