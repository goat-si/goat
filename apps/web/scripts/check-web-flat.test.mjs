// Each rule of check-web-flat.mjs fails on a tree that breaks it, and the repository itself passes. The old lift names
// are built from pieces so this file does not match the repository-wide search for them.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { findProblems, MANIFEST } from "./check-web-flat.mjs";

const OLD = "src/" + "v1";
const OLD_ALIAS = "@" + "v1/";

function tree(files, manifest = { lifted: ["src/a.ts"], seam: ["src/index.css"], css: ["src/index.css"] }) {
  const all = { ...files, [MANIFEST]: JSON.stringify(manifest) };
  return {
    files: Object.keys(all),
    read: (file) => all[file],
    exists: (file) => file in all || Object.keys(all).some((name) => name.startsWith(file + "/")),
  };
}
const CLEAN = { "apps/web/src/a.ts": 'import { b } from "~/b.ts";\n', "apps/web/src/b.ts": "export const b = 1;\n", "apps/web/src/index.css": "@import \"tailwindcss\";\n" };

test("a flat tree with a matching manifest passes", () => {
  assert.deepEqual(findProblems(tree(CLEAN)), []);
});

test("the lift folder, its plugin, tsconfigs and alias maps may not come back", () => {
  const back = findProblems(tree({ ...CLEAN, ["apps/web/" + OLD + "/x.ts"]: "export {};\n", "apps/web/vite-plugin-v1.ts": "", "apps/web/src/aliases.json": "{}" }));
  assert.ok(back.some((line) => line.startsWith("apps/web/" + OLD + " is back")), back.join("\n"));
  assert.ok(back.some((line) => line.startsWith("apps/web/vite-plugin-v1.ts is back")), back.join("\n"));
  assert.ok(back.some((line) => line.startsWith("apps/web/src/aliases.json: ")), back.join("\n"));
});

test("an old alias import or a path into the old folder is refused with its line", () => {
  const problems = findProblems(tree({ ...CLEAN, "apps/web/src/c.tsx": "\nimport { X } from \"" + OLD_ALIAS + "surfaces\";\nconst p = \"apps/web/" + OLD + "/seam/x.ts\";\n" }));
  assert.deepEqual(problems, [
    "apps/web/src/c.tsx:2: imports an old v1 alias module; import the file by path or ~/",
    "apps/web/src/c.tsx:3: names a path in the old lift folder; the lift lives in apps/web/src",
  ]);
});

test("the manifest names real files, once, under src/, and its stylesheets are lifted or seam files", () => {
  const problems = findProblems(tree(CLEAN, { lifted: ["src/a.ts", "src/gone.ts", "lib/x.ts"], seam: ["src/a.ts"], css: ["src/b.ts", "src/other.css"] }));
  assert.deepEqual(problems, [
    MANIFEST + " lifted: src/gone.ts does not exist (remove the entry with its file)",
    MANIFEST + " lifted: lib/x.ts is not a path under src/",
    MANIFEST + ": src/a.ts is listed in both lifted and seam",
    MANIFEST + " css: src/b.ts is not a stylesheet",
    MANIFEST + " css: src/b.ts is in neither lifted nor seam",
    MANIFEST + " css: src/other.css does not exist (remove the entry with its file)",
    MANIFEST + " css: src/other.css is in neither lifted nor seam",
  ]);
  assert.deepEqual(findProblems(tree(CLEAN, { lifted: [] })), [MANIFEST + ": no seam list", MANIFEST + ": no css list"]);
});

test("the repository passes", () => {
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
  const files = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "apps/web"], { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true })
    .split("\0")
    .filter((file) => file.length > 0 && existsSync(path.join(repoRoot, file)));
  const problems = findProblems({ files, read: (file) => readFileSync(path.join(repoRoot, file), "utf8"), exists: (file) => existsSync(path.join(repoRoot, file)) });
  assert.deepEqual(problems, []);
});
