import assert from "node:assert/strict";
import { test } from "node:test";

import { auditUnreachedModules, isReported, type ModuleRepo } from "./unreached-modules.ts";

const MAIN = "apps/web/src/main.tsx";
const repoOf = (files: Record<string, string>): ModuleRepo => ({ files: Object.keys(files), read: (file) => files[file] });
const audit = (files: Record<string, string>): string[] => auditUnreachedModules(repoOf(files), [MAIN]).sort();

test("a new component only its test imports is reported, and wiring it into the screen clears it", () => {
  const files = {
    [MAIN]: "import { OldPicker } from \"./OldPicker\";\nOldPicker();",
    "apps/web/src/OldPicker.tsx": "export function OldPicker() {}",
    "apps/web/src/NewPicker.tsx": "export function NewPicker() {}",
    "apps/web/src/NewPicker.test.tsx": "import { NewPicker } from \"./NewPicker\";\nNewPicker();",
  };
  assert.deepEqual(audit(files), ["file:apps/web/src/NewPicker.tsx"]);
  // The swap: the screen draws the new one, so the old one is what is left over.
  assert.deepEqual(audit({ ...files, [MAIN]: "import { NewPicker } from \"./NewPicker\";\nNewPicker();" }), ["file:apps/web/src/OldPicker.tsx"]);
});

test("a comment, an unrelated name and an import by another dead module are no use", () => {
  assert.deepEqual(audit({
    [MAIN]: "// Card replaces the old row\nimport { used } from \"./live\";\nused({ Card: 1 });",
    "apps/web/src/live.ts": "export const used = (x: unknown) => x;\nexport const onlyTests = 1;\nexport const alsoOnlyTests = onlyTests;",
    "apps/web/src/Card.tsx": "import { useCard } from \"./useCard\";\nexport const Card = () => useCard();",
    "apps/web/src/useCard.ts": "export const useCard = () => 1;",
  }), [
    "export:apps/web/src/live.ts#alsoOnlyTests",
    "export:apps/web/src/live.ts#onlyTests",
    "file:apps/web/src/Card.tsx",
    "file:apps/web/src/useCard.ts",
  ]);
});

test("every way the product loads a module counts as a use", () => {
  assert.deepEqual(audit({
    "packages/kit/package.json": JSON.stringify({ name: "@goat2/kit", exports: { ".": { types: "./src/index.ts", import: "./src/index.ts" }, "./deep/*": "./src/deep/*.ts" } }),
    [MAIN]: [
      "import * as space from \"./space\";",
      "import { kit } from \"@goat2/kit\";",
      "import { deep } from \"@goat2/kit/deep/one\";",
      "import { aliased } from \"~/aliased\";",
      "import \"./effect\";",
      "const Lazy = lazy(() => import(\"./Lazy.tsx\").then((m) => ({ default: m.Lazy })));",
      "const { picked } = await import(\"./picked\");",
      "const whole = await import(\"./whole\");",
      "require(\"./required.ts\").bridge();",
      "new Worker(new URL(\"./job.worker.ts\", import.meta.url));",
      "run(space.member, kit, deep, aliased, Lazy, picked, whole);",
    ].join("\n"),
    "packages/kit/src/index.ts": "export { kit } from \"./kit.ts\";",
    "packages/kit/src/kit.ts": "export const kit = 1;",
    "packages/kit/src/deep/one.ts": "export const deep = 1;",
    "apps/web/src/space.ts": "export const member = 1;",
    "apps/web/src/aliased.ts": "const inner = 1;\nexport { inner as aliased };",
    "apps/web/src/effect.ts": "import { register } from \"./register\";\nregister();",
    "apps/web/src/register.ts": "export const register = () => {};",
    "apps/web/src/Lazy.tsx": "export const Lazy = () => null;",
    "apps/web/src/picked.ts": "export const picked = 1;",
    "apps/web/src/whole.ts": "export const anything = 1;",
    "apps/web/src/required.ts": "export const bridge = () => {};",
    "apps/web/src/job.worker.ts": "export const job = 1;",
  }), []);
});

test("a lazy import that names its export leaves the module's other exports to be checked", () => {
  assert.deepEqual(audit({
    [MAIN]: "void import(\"./views\").then((m) => m.Shown());",
    "apps/web/src/views.tsx": "export const Shown = () => null;\nexport const Forgotten = () => null;",
  }), ["export:apps/web/src/views.tsx#Forgotten"]);
});

test("a use inside code nothing runs is no use, in the entry file too", () => {
  assert.deepEqual(audit({
    [MAIN]: "import { NewPicker } from \"./NewPicker\";\nimport \"./screen\";\nfunction unused() { NewPicker(); }",
    "apps/web/src/screen.tsx": "const later = () => import(\"./Later\");",
    "apps/web/src/NewPicker.tsx": "export const NewPicker = () => null;",
    "apps/web/src/Later.tsx": "export const Later = () => null;",
  }), ["export:apps/web/src/NewPicker.tsx#NewPicker", "file:apps/web/src/Later.tsx"]);
});

test("an unread const that calls something runs that call, so what it calls is used", () => {
  assert.deepEqual(audit({
    [MAIN]: "import \"./setup\";",
    "apps/web/src/setup.ts": "import { register } from \"./register\";\nconst registration = register();\nconst unusedHelper = () => skipped();\nimport { skipped } from \"./register\";",
    "apps/web/src/register.ts": "export const register = () => 1;\nexport const skipped = () => 2;",
  }), ["export:apps/web/src/register.ts#skipped"]);
});

test("build scripts are consumers; types, test support, parity pairs, contracts and generated code are not reported", () => {
  assert.deepEqual(audit({
    [MAIN]: "start();",
    "scripts/build.ts": "import { forBuild } from \"../packages/kit/src/build.ts\";\nforBuild();",
    "packages/kit/src/build.ts": "export const forBuild = () => {};",
    "apps/web/src/shapes.ts": "export type A = 1;\nexport interface B { a: A }\nexport declare const ambient: B;",
    "apps/web/src/store.ts": "export function resetStoreForTests() {}",
    "apps/web/src/chatTestHarness.tsx": "export const mount = () => {};",
    "apps/web/src/slot-features/x/manifest.ts": "export default {};",
    "packages/goat2-client/src/pair.ts": "// Parity-Pair: crates/x/src/pair.rs\nexport const pair = 1;",
    "packages/contracts/src/wire.ts": "export const Schema = 1;",
    "packages/x/src/generated/api.ts": "export const api = 1;",
  }), []);
  assert.equal(isReported("apps/web/src/a.test.tsx"), false);
  assert.equal(isReported("apps/web/e2e/a.ts"), false);
});

test("a missing shipped entry is an error, so the scan cannot pass by reading nothing", () => {
  assert.throws(() => auditUnreachedModules(repoOf({}), [MAIN]), /shipped entry apps\/web\/src\/main\.tsx is missing/u);
});
