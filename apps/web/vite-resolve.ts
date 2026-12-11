// Resolve settings shared by the app build (vite.config.ts) and the tests (vitest.config.ts). Until Stage 3 PR-6
// (devlog 2026-12-11-stage3-pr6-flatten-web-v1) the lifted GOAT 1 files resolved through their own alias plugin; they
// now live in src like every GOAT 2 file and import each other through "~/" (apps/web/src) or relative paths.
import { fileURLToPath } from "node:url";
import type { AliasOptions } from "vite";

const srcDir = fileURLToPath(new URL("./src/", import.meta.url));

/** "~/x" is apps/web/src/x for every importer (tsconfig.json paths carry the same map). */
export const webAlias: AliasOptions = [{ find: /^~\//, replacement: srcDir }];

// Dependencies only lifted GOAT 1 code reaches that pull in CommonJS (use-sync-external-store) or that the dev server
// found late on a cold cache: pre-bundle them so the dev server serves ES modules (the production build converts
// CommonJS itself).
export const LIFTED_OPTIMIZE_DEPS: string[] = [
  "@legendapp/list/react",
  "zustand/traditional",
  "zustand/react/shallow",
  "use-sync-external-store/shim",
  "use-sync-external-store/shim/with-selector",
  // P3-D Changes tab: found mid-run on a cold cache, they reloaded the page under the browser tests.
  "@pierre/diffs",
  "@pierre/diffs/react",
  "@pierre/diffs/worker",
  "@pierre/diffs/utils/getFiletypeFromFileName",
  "@pierre/diffs/utils/parsePatchFiles",
  "effect/reactivity/Atom",
  "@base-ui/react/field",
  "@base-ui/react/switch",
  "@base-ui/react/toggle-group",
  // P3-D line comments: the legacy context parser pulls these into the browser tests on a cold cache.
  "remark-parse",
  "unified",
];
