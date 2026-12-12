// Each rule of check-web-flat.mjs fails on a tree that breaks it, and the repository itself passes. The old lift names
// are built from pieces so this file does not match the repository-wide search for them.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  attributeClasses,
  BASE_UI_PORTAL_PARTS,
  findProblems,
  KNOWN_UNSCANNED_TAILWIND,
  LOCKFILE,
  MANIFEST,
  measureUnscannedTailwind,
  selectorClass,
  stringLiterals,
  tailwindCoverageProblems,
  unlistedSourceFiles,
} from "./check-web-flat.mjs";

const OLD = "src/" + "v1";
const OLD_ALIAS = "@" + "v1/";
const LOCK = "  '@base-ui/react@1.9.0':\n    resolution: {}\n  '@base-ui/react@1.9.0(react@19.3.0)':\n";

function tree(files, manifest = { lifted: ["src/a.ts"], seam: ["src/index.css"], css: ["src/index.css"] }) {
  const all = { [LOCKFILE]: LOCK, ...files, [MANIFEST]: JSON.stringify(manifest) };
  return {
    files: Object.keys(all).filter((file) => file.startsWith("apps/web/")),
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

test("the retired runtime-overrides folder may not come back, test files included", () => {
  for (const file of ["apps/web/src/runtime-overrides/client-runtime/state/x.ts", "apps/web/src/runtime-overrides/x.test.ts"]) {
    const back = findProblems(tree({ ...CLEAN, [file]: "export {};\n" }));
    assert.ok(back.some((line) => line.startsWith("apps/web/src/runtime-overrides is back: ")), file + ": " + back.join("\n"));
  }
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

test("a Base UI part that renders a Portal is imported only through its shim in src/popup/base-ui", () => {
  const problems = findProblems(tree({
    ...CLEAN,
    "apps/web/src/c.tsx": [
      'import { Dialog } from "@base-ui/react/dialog";',
      'import { Menu } from "@base-ui/react/menu/index.parts";',
      'import * as BaseUi from "@base-ui/react";',
      'export * from "../node_modules/@base-ui/react/popover/index.mjs";',
      'const lazy = () => import("@base-ui/react/tooltip");',
      'import { Switch } from "@base-ui/react/switch";',
      '// import { Select } from "@base-ui/react/select";',
      "/* import { Popover } from \"@base-ui/react/popover\";",
      ' * import { Menu } from "@base-ui/react/menu"; */',
      "import",
      '  * as Root from "@base-ui/react";',
      "",
    ].join("\n"),
    "apps/web/src/popup/base-ui/dialog.parts.ts": 'export * from "../../../node_modules/@base-ui/react/dialog/index.parts.mjs";\n',
    "apps/web/src/popup/base-ui/dialog.ts": 'export * from "@base-ui/react/dialog";\n',
  }));
  assert.deepEqual(problems, [
    "apps/web/src/c.tsx:1: imports @base-ui/react/dialog directly; import ~/popup/base-ui/dialog.ts, whose Portal mounts into the v1 portal root (add that shim if it is missing)",
    "apps/web/src/c.tsx:2: imports @base-ui/react/menu directly; import ~/popup/base-ui/menu.ts, whose Portal mounts into the v1 portal root (add that shim if it is missing)",
    "apps/web/src/c.tsx:3: imports the @base-ui/react root, which bypasses the portal shims; import the part (@base-ui/react/<part>)",
    "apps/web/src/c.tsx:4: reaches @base-ui/react/popover by file path outside apps/web/src/popup/base-ui/; import ~/popup/base-ui/popover.ts",
    "apps/web/src/c.tsx:5: imports @base-ui/react/tooltip directly; import ~/popup/base-ui/tooltip.ts, whose Portal mounts into the v1 portal root (add that shim if it is missing)",
    "apps/web/src/c.tsx:11: imports the @base-ui/react root, which bypasses the portal shims; import the part (@base-ui/react/<part>)",
  ]);
});

test("the portal list is pinned to the lockfile's Base UI and to the installed parts", () => {
  const bumped = tree(CLEAN);
  const read = bumped.read;
  bumped.read = (file) => (file === LOCKFILE ? LOCK.replaceAll("1.9.0", "1.10.0") : read(file));
  assert.deepEqual(findProblems(bumped), [
    LOCKFILE + " has @base-ui/react 1.10.0 but the portal pin is 1.9.0: review BASE_UI_PORTAL_PARTS in apps/web/scripts/check-web-flat.mjs",
  ]);
  const noLock = tree(CLEAN);
  const exists = noLock.exists;
  noLock.exists = (file) => file !== LOCKFILE && exists(file);
  assert.deepEqual(findProblems(noLock), [LOCKFILE + " is missing, so the Base UI portal pin cannot be checked"]);
  assert.deepEqual(findProblems({ ...tree(CLEAN), installedPortalParts: [...BASE_UI_PORTAL_PARTS] }), []);
  assert.deepEqual(findProblems({ ...tree(CLEAN), installedPortalParts: [...BASE_UI_PORTAL_PARTS, "sheet"] }), [
    "installed @base-ui/react portal parts (" + [...BASE_UI_PORTAL_PARTS, "sheet"].join(", ") + ") differ from BASE_UI_PORTAL_PARTS",
  ]);
});

test("Tailwind coverage reads the class a selector styles and the classes a file writes in strings", () => {
  assert.equal(selectorClass("[data-v1] .max-w-\\[32rem\\]"), "max-w-[32rem]");
  assert.equal(selectorClass(".group-hover\\/agent\\:block:is(:where(.group\\/agent):hover *)"), "group-hover/agent:block");
  assert.equal(selectorClass("html:has(.dark) .\\[html\\:has\\(\\.dark\\)_\\&\\]\\:opacity-100"), "[html:has(.dark)_&]:opacity-100");
  assert.equal(selectorClass(".dark-mode-extraordinary .block"), "block");
  assert.equal(selectorClass(":is(.\\*\\:flex > *)"), "*:flex");
  const source = [
    "// a comment naming w-11/12 is not a class",
    "/* nor is min-w-4 here */",
    "const blocked = !block || other;",
    'const a = <div className="w-11/12 flex" />;',
    "const b = cn(\x60max-h-[24rem] \x24{open ? 'min-w-4' : ''}\x60);",
  ].join("\n");
  assert.deepEqual(stringLiterals('x = "a//b"; // "c"\ny = \'d\';'), ["a//b", "d"]);
  assert.deepEqual(
    [...attributeClasses(["w-11/12", "min-w-4", "max-h-[24rem]", "!block", "size-4"], [["src/a.tsx", source]])],
    [["src/a.tsx", ["max-h-[24rem]", "min-w-4", "w-11/12"]]],
  );
  assert.deepEqual(
    unlistedSourceFiles(
      ["apps/web/src/a.tsx", "apps/web/src/b.tsx", "apps/web/src/b.test.tsx", "apps/web/src/test/setup.ts", "apps/web/src/x.css", "apps/web/e2e/y.ts"],
      { lifted: ["src/a.tsx"], seam: [] },
    ),
    ["src/b.tsx"],
  );
});

test("Tailwind coverage refuses a new lost class and a known entry that is no longer needed", () => {
  const known = { "src/old.tsx": ["w-11/12", "min-w-4"] };
  assert.deepEqual(tailwindCoverageProblems(new Map([["src/old.tsx", ["min-w-4", "w-11/12"]]]), known), []);
  assert.deepEqual(tailwindCoverageProblems(new Map([["src/old.tsx", ["min-w-4", "w-11/12"]], ["src/new.tsx", ["max-w-[123px]"]]]), known), [
    "apps/web/src/new.tsx uses Tailwind classes Tailwind never generates (max-w-[123px]): postcss.config.js scans only the lifted and seam files of " +
      MANIFEST + "; add the file to seam, or use classes a listed file already uses",
  ]);
  assert.deepEqual(tailwindCoverageProblems(new Map([["src/old.tsx", ["w-11/12"]]]), known), [
    "KNOWN_UNSCANNED_TAILWIND in apps/web/scripts/check-web-flat.mjs: src/old.tsx no longer loses min-w-4; delete it from the list",
  ]);
});

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const repoFiles = () =>
  execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "apps/web"], { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true })
    .split("\0")
    .filter((file) => file.length > 0 && existsSync(path.join(repoRoot, file)));

test("the repository passes", () => {
  const files = repoFiles();
  const problems = findProblems({ files, read: (file) => readFileSync(path.join(repoRoot, file), "utf8"), exists: (file) => existsSync(path.join(repoRoot, file)) });
  assert.deepEqual(problems, []);
});

const tailwindInstalled = existsSync(path.join(repoRoot, "apps", "web", "node_modules", "@tailwindcss", "postcss"));
test("the repository's unlisted files lose no Tailwind class beyond the known list", { skip: !tailwindInstalled && "needs apps/web/node_modules" }, () => {
  const manifest = JSON.parse(readFileSync(path.join(repoRoot, MANIFEST), "utf8"));
  const found = measureUnscannedTailwind(repoRoot, repoFiles(), manifest);
  assert.deepEqual(tailwindCoverageProblems(found, KNOWN_UNSCANNED_TAILWIND), []);
});
