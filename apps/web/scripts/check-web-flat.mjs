#!/usr/bin/env node
// Keeps apps/web flat (Stage 3 PR-6, devlog 2026-12-11-stage3-pr6-flatten-web-v1): the GOAT 1 lift lives in apps/web/src
// beside GOAT 2's own files, so no folder, alias or config may bring the old lift folder back, and
// apps/web/v1-lift-manifest.json (read by postcss.config.js and the ratchets) must name real files. Replaces the retired
// check-v1-graph.mjs. Node built-ins only: Repo Hygiene runs it without node_modules.
//   node apps/web/scripts/check-web-flat.mjs        exit 1 and one line per problem, or a summary line
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const MANIFEST = "apps/web/v1-lift-manifest.json";
/** Paths that existed only for the lift folder and must not come back. */
export const RETIRED_PATHS = [
  "apps/web/src/" + "v1",
  "apps/web/vite-plugin-v1.ts",
  "apps/web/tsconfig.v1.json",
  "apps/web/tsconfig.v1-all.json",
  "apps/web/tsconfig.v1.paths.json",
  "apps/web/scripts/tsc-v1.mjs",
  "apps/web/scripts/check-v1-graph.mjs",
];
const RETIRED_NAMES = /(?:^|\/)(?:aliases|npm-aliases|workspace-bridges)\.json$/;
const SCANNED = /\.(?:[cm]?[jt]sx?|json|css|html)$/;
// The old lift folder by path, and the v1 alias plugin's module names (built from pieces so this file does not match
// the repository-wide search for them).
const OLD_PATH = new RegExp("\\bsrc/" + "v1/");
const OLD_SPECIFIER = new RegExp("[\"'\x60]@" + "v1/");

/**
 * Problems for one tree. files: repo-relative paths under apps/web (tracked and untracked, deleted ones excluded);
 * read(file) returns its text; exists(file) tells whether a path exists.
 */
export function findProblems({ files, read, exists }) {
  const problems = [];
  for (const retired of RETIRED_PATHS) if (exists(retired)) problems.push(retired + " is back; the lift lives in apps/web/src");
  const set = new Set(files);
  for (const file of files) {
    if (file.startsWith(RETIRED_PATHS[0] + "/")) continue; // reported once above
    if (RETIRED_NAMES.test(file)) problems.push(file + ": the lift's alias and bridge maps are retired; import by path or ~/");
    if (!SCANNED.test(file) || file === MANIFEST) continue;
    const text = read(file);
    text.split("\n").forEach((line, index) => {
      if (OLD_SPECIFIER.test(line)) problems.push(file + ":" + (index + 1) + ": imports an old v1 alias module; import the file by path or ~/");
      else if (OLD_PATH.test(line)) problems.push(file + ":" + (index + 1) + ": names a path in the old lift folder; the lift lives in apps/web/src");
    });
  }
  let manifest;
  try {
    manifest = JSON.parse(read(MANIFEST));
  } catch (error) {
    return [...problems, MANIFEST + ": " + (error instanceof Error ? error.message : String(error))];
  }
  const seen = new Map();
  for (const list of ["lifted", "seam", "css"]) {
    if (!Array.isArray(manifest[list])) {
      problems.push(MANIFEST + ": no " + list + " list");
      continue;
    }
    for (const entry of manifest[list]) {
      const file = "apps/web/" + entry;
      if (typeof entry !== "string" || !entry.startsWith("src/")) problems.push(MANIFEST + " " + list + ": " + entry + " is not a path under src/");
      else if (!set.has(file)) problems.push(MANIFEST + " " + list + ": " + entry + " does not exist (remove the entry with its file)");
      if (list === "css") {
        if (!entry.endsWith(".css")) problems.push(MANIFEST + " css: " + entry + " is not a stylesheet");
        if (!seen.has(entry)) problems.push(MANIFEST + " css: " + entry + " is in neither lifted nor seam");
        continue;
      }
      if (seen.has(entry)) problems.push(MANIFEST + ": " + entry + " is listed in both " + seen.get(entry) + " and " + list);
      seen.set(entry, list);
    }
  }
  return problems;
}

function listFiles(repoRoot) {
  const raw = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "apps/web"], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    windowsHide: true,
  });
  return raw.split("\0").filter((file) => file.length > 0 && existsSync(path.join(repoRoot, file)));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
  const files = listFiles(repoRoot);
  const problems = findProblems({
    files,
    read: (file) => readFileSync(path.join(repoRoot, file), "utf8"),
    exists: (file) => existsSync(path.join(repoRoot, file)),
  });
  for (const problem of problems) console.log(problem);
  if (problems.length > 0) process.exit(1);
  console.log("check-web-flat: " + files.length + " files under apps/web, no lift folder or v1 alias import; " + MANIFEST + " names real files");
}
