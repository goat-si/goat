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

// Each row is one source line, optionally paired with its ordered diagnostics.
type SourceRow = string | [source: string, ...details: string[]];

function checkZone(dir: string, scan: typeof goat2ClientImportFindings) {
  return (file: string, rows: SourceRow[]) => {
    const source = rows.map((row) => typeof row === 'string' ? row : row[0]).join('\n');
    const expected = rows.flatMap((row, i) => typeof row === 'string' ? [] : row.slice(1).map((detail) => [i + 1, detail]));
    const findings = scan('packages/goat2-client/' + dir + '/' + file, source);
    assert.deepEqual(findings.map((f) => [f.line, f.detail]), expected, file);
    return source;
  };
}

const checkSrc = checkZone('src', goat2ClientImportFindings);
const checkRuntime = checkZone('runtime', runtimeZoneSourceFindings);
const outsideSrc = (path: string) => 'imports ' + path + ', outside packages/goat2-client/src/';
const globalError = (action: string) => action + ': Zone B reads only the globals of packages/goat2-client/runtime/webGlobals.d.ts';
const testImports = ['import { it } from "vitest";', 'import * as fs from "node:fs";'];

test('goat2-client-impure-imports flags every import outside contracts-rs and relative files', () => {
  checkSrc('x.ts', [
    'import type { MachineRef } from "@goat2/contracts-rs";',
    'import { a } from "./a.ts";',
    'import {',
    '  b,',
    ['} from "react";', 'imports react'],
    ['export { c } from "../c.ts";', outsideSrc('../c.ts')],
    ['export * from "react-native";', 'imports react-native'],
    ['import "electron";', 'imports electron'],
    ['const lazy = await import("@goat2/contracts");', 'imports @goat2/contracts'],
    ['const req = require("node:fs");', 'imports node:fs'],
    '// import { d } from "react-dom";',
    '/* import { e } from "electron"; */',
    'const text = "import x from \'y\'";',
    'import { f } from "@goat2/contracts-rs/generated";',
    'const looks = \'require("react") import("react") ;import { x } from "react"\';',
    ['const url = "//"; import g from "https://esm.sh/react";', 'imports https://esm.sh/react'],
    ['const json = await import("react", { with: { type: "json" } });', 'imports react'],
    ['const tpl = await import(`preact`);', 'imports preact'],
    ['import h = require("react-dom");', 'imports react-dom'],
    ['export type { I } from "electron";', 'imports electron'],
  ]);
  checkSrc('x.test.ts', [
    ...testImports,
    ['import { render } from "@testing-library/react";', 'imports @testing-library/react'],
    'import { x } from "vitest/utils";',
  ]);
  // testing/ is published, so production rules apply.
  checkSrc('testing/scenario.ts', [['import { it } from "vitest";', 'imports vitest']]);
});

const esOnly = { lib: ['ESNext'], types: [] };

function checkManifest(pkg: object, expected: string[], config: object = { compilerOptions: esOnly, include: ['src'] }) {
  const findings = goat2ClientManifestFindings(JSON.stringify(pkg), JSON.stringify(config));
  assert.deepEqual(findings.map((f) => f.detail), expected);
}

test('goat2-client-impure-imports checks the manifest dependencies and the tsconfig lib', () => {
  const contracts = { '@goat2/contracts-rs': 'workspace:*' };
  checkManifest({ dependencies: contracts, devDependencies: { typescript: 'catalog:', vitest: 'catalog:' } }, []);
  checkManifest({
    dependencies: { ...contracts, react: 'catalog:' },
    peerDependencies: { 'react-native': '*' },
  }, [
    'dependencies names react',
    'peerDependencies names react-native',
    'tsconfig lib includes dom',
    'tsconfig types is not empty',
  ], { compilerOptions: { lib: ['ESNext', 'DOM'], types: ['node'] }, include: ['src'] });
  checkManifest({}, ['tsconfig lib is not set', 'tsconfig include is not set'], { compilerOptions: { types: [] } });
});

test('goat2-client-runtime-zone-impure-imports allows only Zone B packages, @goat2/client subpaths and runtime/ files', () => {
  const source = checkRuntime('goatBot/x.ts', [
    'import type { ThreadId } from "@goat2/contracts";',
    'import { Schema } from "effect";',
    'import * as Option from "effect/Option";',
    'import type { MachineRef } from "@goat2/contracts-rs";',
    'import { relayError } from "@goat2/contracts/relay";',
    'import { scoped } from "@goat2/client/scoped-refs";',
    'import { home } from "@goat2/client/runtime/goatBot/home";',
    'import { sibling } from "./sibling.ts";',
    'import { vcs } from "../state/vcsRef.ts";',
    ['import { everything } from "@goat2/client";', 'imports @goat2/client'],
    ['import { settings } from "@goat2/shared/serverSettings";', 'imports @goat2/shared/serverSettings'],
    ['import type { Models } from "@goat2/client-runtime/state/models";', 'imports @goat2/client-runtime/state/models'],
    ['import { useState } from "react";', 'imports react'],
    ['import { View } from "react-native";', 'imports react-native'],
    ['import { ipcRenderer } from "electron";', 'imports electron'],
    [
      'import { joinPath } from "../../src/shared/path.ts";',
      'imports ../../src/shared/path.ts, outside packages/goat2-client/runtime/',
    ],
    ['import { it } from "vitest";', 'imports vitest'],
    ['const lazy = await import("@goat2/contracts-rs-extra");', 'imports @goat2/contracts-rs-extra'],
  ]);
  checkRuntime('goatBot/x.test.ts', [
    ...testImports,
    ['import { x } from "@effect/vitest";', 'imports @effect/vitest'],
    ['import { s } from "@goat2/shared";', 'imports @goat2/shared'],
  ]);
  assert.equal(runtimeZoneSourceFindings('packages/goat2-client/runtime/x.ts', source).every((f) => f.ratchet === 'goat2-client-runtime-zone-impure-imports'), true);
  checkRuntime('state/y.ts', [
    ['export * as React from "react";', 'imports react', 'export * from react: Zone B has no barrels'],
    [
      'import { x } from "@goat2/client/runtime/../../client-runtime/src/state/models";',
      'imports @goat2/client/runtime/../../client-runtime/src/state/models',
    ],
    ['declare const document: { title: string };', globalError('declares document')],
    ['declare const URL: { new (input: string): { href: string } };', globalError('declares URL')],
    ['const storage = (globalThis as unknown as { localStorage: unknown }).localStorage;', globalError('reads globalThis')],
    ['const g = globalThis;', globalError('reads globalThis')],
    'export const title = () => document.title;',
  ]);
  checkRuntime('state/z.ts', [
    ['/// <amd-dependency path="react" />', 'amd-dependency directive'],
    ['import { fixture } from "./z.test.ts";', 'imports test module ./z.test.ts'],
    ['import { other } from "@goat2/client/runtime/state/vcsRef.test";', 'imports test module @goat2/client/runtime/state/vcsRef.test'],
    ['import { spec } from "../y.spec";', 'imports test module ../y.spec'],
  ]);
  checkSrc('shared/a.ts', [['import { b } from "./b.test.ts";', 'imports test module ./b.test.ts']]);
  checkRuntime('state/z.test.ts', ['import { helper } from "./helper.test.ts";']);
  checkRuntime('types.d.ts', ['export interface Row { readonly id: string }']);
  checkRuntime('y.test.ts', [
    'import { it } from "vitest";',
    'declare const DOMException: new (m: string, n: string) => Error;',
    'const g = globalThis;',
  ]);
});

test('goat2-client-runtime-zone-impure-imports refuses barrels, ambient DOM and declared globals off the allowlist', () => {
  checkRuntime('a.ts', [
    ['/// <reference lib="dom" />', 'references lib dom'],
    ['/// <reference types="node" />', 'references types node'],
    ['/// <reference path="../../src/dom.d.ts" />', 'references path ../../src/dom.d.ts'],
    ['export * from "./home.ts";', 'export * from ./home.ts: Zone B has no barrels'],
    ['export * as botNotes from "./botNotes.ts";', 'export * from ./botNotes.ts: Zone B has no barrels'],
    'export { home } from "./home.ts";',
    ['declare global { var document: unknown }', 'declare global'],
    ['declare module "react" {}', 'imports react', 'declare module react'],
    ['declare const URL: unknown;', globalError('declares URL')],
  ]);
  const unlisted = (member: string) => 'declares ' + member + ', not on the allowlist';
  const invalidDeclaration = (what: string) =>
    'declares ' + what + ': runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions';
  checkRuntime('webGlobals.d.ts', [
    'interface URL { readonly href: string; searchParams: URLSearchParams; toString(): string }',
    'declare var URL: { prototype: URL; new (url: string): URL };',
    'declare function atob(data: string): string;',
    'interface AbortSignal { readonly aborted: boolean }',
    ['declare var document: unknown, window: unknown;', 'declares global document', 'declares global window'],
    ['interface HTMLElement {}', 'declares global HTMLElement'],
    ['type Element = unknown;', 'declares global Element'],
    ['declare namespace JSX {}', 'declares global JSX'],
    ['interface URL { createObjectURL(blob: unknown): string }', unlisted('URL.createObjectURL')],
    [
      'declare var TextDecoder: { prototype: TextDecoder; new (): TextDecoder; canDecode(label: string): boolean };',
      unlisted('TextDecoder.canDecode'),
    ],
    ['interface File extends Blob { readonly name: string }', 'declares File extending another type'],
    ['declare var TextEncoder: any;', 'declares TextEncoder without a member list'],
    [
      'interface URLSearchParams { [Symbol.iterator](): IterableIterator<[string, string]>; [Symbol.asyncIterator](): unknown }',
      unlisted('URLSearchParams.[Symbol.asyncIterator]'),
    ],
    [
      'declare class URL { static canParse(url: string): boolean; constructor(url: string); href: string }',
      invalidDeclaration('URL as a class'),
    ],
    ['declare namespace URL { function canParse(url: string): boolean }', invalidDeclaration('URL as a namespace')],
    ['declare enum TextEncoder { A }', invalidDeclaration('TextEncoder as an enum')],
    ['type AbortSignal = { aborted: boolean; any: unknown };', invalidDeclaration('AbortSignal as a type alias')],
    ['declare function URL(input: string): string;', invalidDeclaration('URL as a function')],
  ]);
  const outsideGlobals = (name: string) => 'declares global ' + name + ' outside packages/goat2-client/runtime/webGlobals.d.ts';
  checkRuntime('script.ts', [
    ['var localStorage = {};', outsideGlobals('localStorage')],
    ['function fetch() {}', outsideGlobals('fetch')],
  ]);
  checkRuntime('more.d.ts', [['interface URL { canParse(url: string): boolean }', outsideGlobals('URL')]]);
  assert.deepEqual([...RUNTIME_ZONE_GLOBALS].sort(), ['AbortSignal', 'File', 'TextDecoder', 'TextEncoder', 'URL', 'URLSearchParams', 'atob', 'btoa']);
});

test('goat2-client-runtime-zone-impure-imports checks runtime/tsconfig.json and the package exports', () => {
  const pkg = (exports: Record<string, unknown>) => JSON.stringify({ exports });
  const runtime = { './runtime/*': { types: './runtime/*.ts', import: './runtime/*.ts' } };
  const config = (compilerOptions: object, base?: string) => JSON.stringify({ extends: base, compilerOptions, include: ['.'] });
  const details = (tsconfig: string | null, exports = pkg(runtime), hasFiles = true, files?: Map<string, string>) =>
    runtimeZoneManifestFindings(exports, tsconfig, hasFiles, files).map((f) => f.detail);
  const main = { '.': './src/index.ts' };
  assert.deepEqual(details(config(esOnly, '../../../tsconfig.base.json'), pkg({ ...main, ...runtime })), []);
  assert.deepEqual(details(null, pkg(main), false), []);
  assert.deepEqual(details(null), ['runtime/tsconfig.json is missing']);
  const badExports = pkg({
    '.': { types: './runtime/index.ts', import: './runtime/index.ts' },
    './runtime': './runtime/index.ts',
    './runtime/*': { types: './runtime/*.ts', import: './runtime/*.js' },
    './home': './runtime/goatBot/home.ts',
  });
  const badConfig = { compilerOptions: { lib: ['ESNext', 'DOM.Iterable', 'WebWorker'], types: ['node'] }, include: ['.', '../src'] };
  assert.deepEqual(details(JSON.stringify(badConfig), badExports), [
    'export . targets ./runtime/index.ts: Zone B is reachable only through ./runtime/*',
    'export ./runtime targets ./runtime/index.ts: Zone B is reachable only through ./runtime/*',
    'export ./runtime/* targets ./runtime/*.js: Zone B is reachable only through ./runtime/*',
    'export ./home targets ./runtime/goatBot/home.ts: Zone B is reachable only through ./runtime/*',
    'tsconfig lib includes dom.iterable',
    'tsconfig lib includes webworker',
    'tsconfig types is not empty',
    'tsconfig include ../src leaves packages/goat2-client/runtime/',
  ]);
  assert.deepEqual(details(config({})), ['tsconfig lib is not set', 'tsconfig types is not empty']);
  const paths = { '@goat2/contracts': ['./dom.ts'] };
  const base = { paths, jsx: 'react-jsx', jsxImportSource: 'react', lib: ['ESNext', 'DOM'] };
  const inherited = new Map([['/virtual/base.json', JSON.stringify({ compilerOptions: base })]]);
  assert.deepEqual(
    details(config({ types: [] }, '/virtual/base.json'), pkg(runtime), true, inherited),
    ['tsconfig lib includes dom', 'tsconfig sets paths', 'tsconfig sets jsx', 'tsconfig sets jsxImportSource'],
  );
  const missing = details(config(esOnly, './missing.json')).map((d) => d.replace(/'.*missing\.json'/u, "'missing.json'"));
  assert.deepEqual(missing, ["tsconfig error: Cannot read file 'missing.json'."]);
  assert.deepEqual(details(JSON.stringify({ compilerOptions: esOnly })), ['tsconfig include is not set']);
  // Options that remap an allowed specifier or inject an import the scanner never sees.
  const remapped = config({
    ...esOnly, paths, baseUrl: '.', typeRoots: ['./types'], customConditions: ['react-native'],
    jsx: 'react-jsx', jsxImportSource: 'preact', moduleResolution: 'bundler', module: 'preserve',
  });
  const keys = ['paths', 'baseUrl', 'typeRoots', 'customConditions', 'jsx', 'jsxImportSource'];
  assert.deepEqual(details(remapped), keys.map((key) => 'tsconfig sets ' + key));
});

test('goat2-client-impure-imports keeps src/ inside src/, without lib references or declared globals', () => {
  const runtimeImport = 'import { home } from "../../runtime/goatBot/home.ts";';
  const goldenImport = 'import vector from "../../fixtures/golden/phone-hello.json" with { type: "json" };';
  checkSrc('shared/x.ts', [
    ['/// <reference lib="dom" />', 'references lib dom'],
    'import { a } from "./a.ts";',
    'import { b } from "../hostClient/b.ts";',
    [runtimeImport, outsideSrc('../../runtime/goatBot/home.ts')],
    [
      'import { model } from "../../../client-runtime/src/state/models.ts";',
      outsideSrc('../../../client-runtime/src/state/models.ts'),
    ],
    [goldenImport, outsideSrc('../../fixtures/golden/phone-hello.json')],
    'export * from "./c.ts";',
    ['declare global { var document: unknown }', 'declare global'],
  ]);
  // Tests may read the package's golden fixtures, never the other zone.
  checkSrc('shared/x.test.ts', [goldenImport, [runtimeImport, outsideSrc('../../runtime/goatBot/home.ts')]]);
  checkSrc('globals.d.ts', [['declare var URL: unknown;', 'declares global URL']]);
  // TypeScript's pre-processor skips export * as ns from: the AST reads it.
  checkSrc('forge-definitions/x.ts', [
    'export * as github from "./github.ts";',
    ['export * as React from "react";', 'imports react'],
    [
      'export * as v1 from "../../../client-runtime/src/state/models.ts";',
      outsideSrc('../../../client-runtime/src/state/models.ts'),
    ],
    ['export type * as Contracts from "@goat2/contracts";', 'imports @goat2/contracts'],
    ['import { a } from "@goat2/contracts-rs/../shared/x";', 'imports @goat2/contracts-rs/../shared/x'],
  ]);
  const outsideExports = (entry: string) => 'export ' + entry + ': exports reach only ./src/ and ./runtime/';
  checkManifest({ exports: {
    '.': './src/index.ts',
    './oracle': { import: './oracle/cli.ts' },
    './golden': './fixtures/golden/phone-hello.json',
    './runtime/*': './runtime/*.ts',
  } }, [
    outsideExports('./oracle targets ./oracle/cli.ts'),
    outsideExports('./golden targets ./fixtures/golden/phone-hello.json'),
  ]);
  const notes = { './runtime-notes': './src/runtimeNotes.ts' };
  const frame = { browser: './src/../../client-runtime/src/device/frame.ts', import: './src/shared/path.ts' };
  checkManifest({ exports: { './frame': frame, ...notes } }, [outsideExports('./frame targets ./src/../../client-runtime/src/device/frame.ts')]);
  assert.deepEqual(runtimeZoneManifestFindings(JSON.stringify({ exports: notes }), null, false), []);
  const dependencies = { '@goat2/contracts-rs': 'workspace:*', '@goat2/contracts': 'workspace:*', effect: 'catalog:', '@goat2/shared': 'workspace:*' };
  checkManifest({ dependencies }, [
    'dependencies names @goat2/shared',
    'tsconfig include runtime leaves packages/goat2-client/src/',
  ], { compilerOptions: { lib: ['ESNext', 'ES2022.Intl'], types: [] }, include: ['src', 'runtime'] });
});

test('the repo measures every client-core ratchet', () => {
  const measured = measureClientCoreRatchets(repoRoot);
  assert.deepEqual(Object.keys(measured).sort(), [...CLIENT_CORE_RATCHET_IDS].sort());
  const files = measured['host-client-lines'].map((f) => f.file);
  assert.ok(files.includes('apps/web/src/host/client.ts'));
  assert.ok(files.includes('apps/web/src/host/client/platform.ts'));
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
