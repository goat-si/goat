// @effect-diagnostics nodeBuiltinImport:off - reads the repository's own manifests, outside Effect.
import * as NodeFS from "node:fs";
import * as NodeURL from "node:url";

import { expect, it } from "vite-plus/test";
import { parse, parseAllDocuments } from "yaml";

const REPO_ROOT = new URL("../../../../", import.meta.url);
const RUNNER_PACKAGES = ["contracts", "shared", "pen-protocol"];

/** Every older release has published high advisories (docs/design/devlog/2026-12-24-vite-plus-security-bump.md). */
const OLDEST_SAFE_VERSION = "1.11.1";

const read = (path: string) => NodeFS.readFileSync(new URL(path, REPO_ROOT), "utf8");

/** Every place that names a version. Dependabot ignores vite-plus, so these move together by hand. */
function vitePlusVersions(): Record<string, string> {
  const workspace = parse(read("pnpm-workspace.yaml"));
  const versions: Record<string, string> = {
    "pnpm-workspace.yaml catalog": workspace.catalog["vite-plus"],
    "pnpm-workspace.yaml packageExtensions":
      workspace.packageExtensions["@effect/vitest@*"].dependencies["vite-plus"],
  };
  for (const name of RUNNER_PACKAGES) {
    const path = `packages/${name}/package.json`;
    versions[path] = JSON.parse(read(path)).devDependencies["vite-plus"];
  }
  // pnpm 12 writes two documents: its own tooling first, the workspace last.
  const lockfile = parseAllDocuments(read("pnpm-lock.yaml")).at(-1)?.toJS();
  const locked = Object.keys(lockfile.packages).filter((key) => key.startsWith("vite-plus@"));
  versions["pnpm-lock.yaml"] = locked.map((key) => key.slice("vite-plus@".length)).join(", ");
  return versions;
}

function isAtLeast(version: string, minimum: string): boolean {
  const actual = version.split(".").map(Number);
  const wanted = minimum.split(".").map(Number);
  const index = wanted.findIndex((part, position) => part !== actual[position]);
  return index === -1 || (actual[index] ?? 0) > (wanted[index] ?? 0);
}

it("pins one vite-plus version everywhere, not older than the oldest accepted one", () => {
  const versions = vitePlusVersions();
  const pinned = versions["pnpm-workspace.yaml catalog"] ?? "";

  expect(pinned).toMatch(/^\d+\.\d+\.\d+$/u);
  expect(versions).toEqual(Object.fromEntries(Object.keys(versions).map((key) => [key, pinned])));
  expect(isAtLeast(pinned, OLDEST_SAFE_VERSION), `vite-plus ${pinned}`).toBe(true);
});

it.each(RUNNER_PACKAGES)("has the runner entry vite.packages.config.ts aliases in %s", (name) => {
  const entry = new URL(`packages/${name}/node_modules/vite-plus/dist/test/index.js`, REPO_ROOT);
  expect(NodeFS.existsSync(NodeURL.fileURLToPath(entry))).toBe(true);
});
