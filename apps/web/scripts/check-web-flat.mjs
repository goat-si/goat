#!/usr/bin/env node
// Keeps apps/web flat (Stage 3 PR-6, devlog 2026-12-11-stage3-pr6-flatten-web-v1): the GOAT 1 lift lives in apps/web/src
// beside GOAT 2's own files, so no folder, alias or config may bring the old lift folder back, and
// apps/web/v1-lift-manifest.json (read by postcss.config.js and the ratchets) must name real files. Replaces the retired
// check-v1-graph.mjs, and keeps two of its guards the flattening dropped (devlog 2026-12-11-wave18-regression-audit):
//   - a Base UI part that renders a Portal is imported only through its shim in src/popup/base-ui, which mounts the
//     portal into the [data-v1][data-v1-portal] root (check-v1-graph.mjs rule 4);
//   - Tailwind generates every class a source file uses: postcss.config.js scans only the manifest's lifted and seam
//     files, so a new file outside the manifest silently loses the v1 utilities it uses unless a listed file uses them.
// Node built-ins only, so Repo Hygiene runs it without node_modules; the Tailwind check needs apps/web/node_modules
// (local runs, lane-merge, the release gate) and says so when it cannot run.
//   node apps/web/scripts/check-web-flat.mjs        exit 1 and one line per problem, or a summary line
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const MANIFEST = "apps/web/v1-lift-manifest.json";
export const LOCKFILE = "pnpm-lock.yaml";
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

// Portal parts of @base-ui/react 1.9.0: each part whose index.parts.d.mts exports a Portal. Pinned to the lockfile so a
// check without node_modules sees the same list; a Base UI update fails here until the list is reviewed.
export const BASE_UI_PORTAL_VERSION = "1.9.0";
export const BASE_UI_PORTAL_PARTS = Object.freeze([
  "alert-dialog", "autocomplete", "combobox", "context-menu", "dialog", "drawer", "menu", "navigation-menu",
  "popover", "preview-card", "select", "toast", "tooltip",
]);
/** The shims that answer each portal part with its Portal mounted into the v1 portal root (portalRoot.ts). */
export const PORTAL_SHIM_DIR = "apps/web/src/popup/base-ui/";
const WEB_SRC = "apps/web/src/";
const CODE = /\.(?:[cm]?[jt]sx?)$/;
const BASE_UI_SPECIFIER = /["'\x60]@base-ui\/react(?:\/([a-z-]+))?(?:\/[^"'\x60]*)?["'\x60]/g;
const BASE_UI_FILE_PATH = /node_modules\/@base-ui\/react\/([a-z-]+)\//g;

/** A JS/TS source with its comments blanked out (newlines kept, so line numbers stay); strings are left as they are. */
export function withoutComments(text) {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    const next = text[i + 1];
    if (ch === "/" && next === "/") {
      while (i < text.length && text[i] !== "\n") {
        out += " ";
        i++;
      }
    } else if (ch === "/" && next === "*") {
      const end = text.indexOf("*/", i + 2);
      const stop = end === -1 ? text.length : end + 2;
      out += text.slice(i, stop).replace(/[^\n]/g, " ");
      i = stop;
    } else if (ch === '"' || ch === "'" || ch === "\x60") {
      let j = i + 1;
      while (j < text.length && text[j] !== ch && (ch === "\x60" || text[j] !== "\n")) j += text[j] === "\\" ? 2 : 1;
      out += text.slice(i, j + 1);
      i = j + 1;
    } else {
      out += ch;
      i++;
    }
  }
  return out;
}

/** Problems with Base UI portal parts on one line of a source file under apps/web/src outside the shim folder. */
function portalProblems(file, line, lineNumber) {
  const problems = [];
  const at = file + ":" + lineNumber + ": ";
  for (const [, part] of line.matchAll(BASE_UI_SPECIFIER)) {
    if (part === undefined) {
      problems.push(at + "imports the @base-ui/react root, which bypasses the portal shims; import the part (@base-ui/react/<part>)");
    } else if (BASE_UI_PORTAL_PARTS.includes(part)) {
      problems.push(at + "imports @base-ui/react/" + part + " directly; import ~/popup/base-ui/" + part +
        ".ts, whose Portal mounts into the v1 portal root (add that shim if it is missing)");
    }
  }
  for (const [, part] of line.matchAll(BASE_UI_FILE_PATH)) {
    if (BASE_UI_PORTAL_PARTS.includes(part)) {
      problems.push(at + "reaches @base-ui/react/" + part + " by file path outside " + PORTAL_SHIM_DIR + "; import ~/popup/base-ui/" + part + ".ts");
    }
  }
  return problems;
}

/**
 * Problems for one tree. files: repo-relative paths under apps/web (tracked and untracked, deleted ones excluded);
 * read(file) returns its text; exists(file) tells whether a path exists; installedPortalParts lists the installed Base
 * UI parts that export a Portal, or is null without node_modules.
 */
export function findProblems({ files, read, exists, installedPortalParts = null }) {
  const problems = [];
  for (const retired of RETIRED_PATHS) if (exists(retired)) problems.push(retired + " is back; the lift lives in apps/web/src");
  const set = new Set(files);
  for (const file of files) {
    if (file.startsWith(RETIRED_PATHS[0] + "/")) continue; // reported once above
    if (RETIRED_NAMES.test(file)) problems.push(file + ": the lift's alias and bridge maps are retired; import by path or ~/");
    if (!SCANNED.test(file) || file === MANIFEST) continue;
    const text = read(file);
    const checkPortals = file.startsWith(WEB_SRC) && CODE.test(file) && !file.startsWith(PORTAL_SHIM_DIR);
    text.split("\n").forEach((line, index) => {
      if (OLD_SPECIFIER.test(line)) problems.push(file + ":" + (index + 1) + ": imports an old v1 alias module; import the file by path or ~/");
      else if (OLD_PATH.test(line)) problems.push(file + ":" + (index + 1) + ": names a path in the old lift folder; the lift lives in apps/web/src");
    });
    if (checkPortals) withoutComments(text).split("\n").forEach((line, index) => problems.push(...portalProblems(file, line, index + 1)));
  }
  if (!exists(LOCKFILE)) problems.push(LOCKFILE + " is missing, so the Base UI portal pin cannot be checked");
  else {
    const versions = new Set([...read(LOCKFILE).matchAll(/'@base-ui\/react@([^'(:]+)/g)].map((match) => match[1]));
    if (versions.size !== 1 || !versions.has(BASE_UI_PORTAL_VERSION)) {
      problems.push(LOCKFILE + " has @base-ui/react " + ([...versions].join(", ") || "none") + " but the portal pin is " +
        BASE_UI_PORTAL_VERSION + ": review BASE_UI_PORTAL_PARTS in apps/web/scripts/check-web-flat.mjs");
    }
  }
  if (installedPortalParts !== null && installedPortalParts.join(",") !== BASE_UI_PORTAL_PARTS.join(",")) {
    problems.push("installed @base-ui/react portal parts (" + installedPortalParts.join(", ") + ") differ from BASE_UI_PORTAL_PARTS");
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

/** Installed Base UI parts whose index.parts.d.mts exports a Portal, or null without node_modules. */
export function readInstalledPortalParts(webRoot) {
  const baseUi = path.join(webRoot, "node_modules", "@base-ui", "react");
  if (!existsSync(baseUi)) return null;
  return readdirSync(baseUi)
    .sort()
    .filter((name) => {
      const types = path.join(baseUi, name, "index.parts.d.mts");
      return existsSync(types) && /\bPortal\b/.test(readFileSync(types, "utf8"));
    });
}

// Tailwind @source coverage. Classes GOAT 2 files outside the manifest use that Tailwind never generates, measured
// 2026-12-11 (devlog 2026-12-11-web-flat-guards): each is a style that silently does not apply. Fix forward by adding the
// file to the manifest's seam list once its UI is checked inside [data-v1], then delete its entry here: the check also
// fails on an entry that is no longer needed, so this list only shrinks.
export const KNOWN_UNSCANNED_TAILWIND = Object.freeze({
  "src/agents/AgentDetail.tsx": ["w-11/12"],
  "src/agents/AgentListRow.tsx": ["group-focus-within:opacity-0", "min-w-4"],
  "src/agents/AgentTimelineSection.tsx": ["group-hover/agent:block"],
  "src/agents/AgentTranscript.tsx": ["from-background"],
  "src/agents/AgentsVirtualList.tsx": ["focus-within:border-foreground/30", "focus-within:ring-1", "focus-within:ring-ring", "max-w-28"],
  "src/media-gen/MediaGenCard.tsx": [
    "group-focus-within/media:opacity-100", "group-focus-within/media:pointer-events-auto", "group-hover/media:duration-0",
    "group-hover/media:opacity-100", "group-hover/media:pointer-events-auto", "max-h-[24rem]", "max-w-[32rem]",
  ],
  "src/media-gen/RailMedia.tsx": ["size-[15px]"],
  "src/threads/ContextUsageRing.tsx": ["duration-500", "transition-[stroke-dashoffset,stroke]"],
  "src/threads/thread-mode/useMainComposerBridge.tsx": ["hover:bg-black/[0.04]"],
});
const TEST_SOURCE = /(?:^|\/)(?:test|__tests__)\/|\.(?:test|spec)\.[cm]?[jt]sx?$/;

/** Source files under apps/web/src that ship and are not in the manifest, as web-relative paths (src/...). */
export function unlistedSourceFiles(files, manifest) {
  const listed = new Set([...(manifest.lifted ?? []), ...(manifest.seam ?? [])]);
  return files
    .filter((file) => file.startsWith(WEB_SRC) && CODE.test(file) && !TEST_SOURCE.test(file))
    .map((file) => file.slice("apps/web/".length))
    .filter((file) => !listed.has(file));
}

/**
 * The class a generated selector styles, unescaped: the last class outside parentheses (the selector's subject; group,
 * peer and :has() classes sit inside parentheses), or the longest class when every class is inside parentheses.
 */
export function selectorClass(selector) {
  const outside = [];
  const all = [];
  let depth = 0;
  for (let i = 0; i < selector.length; i++) {
    const ch = selector[i];
    if (ch === "\\") i++;
    else if (ch === "(") depth++;
    else if (ch === ")") depth--;
    else if (ch === ".") {
      let j = i + 1;
      let name = "";
      while (j < selector.length && (selector[j] === "\\" || !/[\s.:#()[\]>+~,]/.test(selector[j]))) {
        if (selector[j] === "\\") {
          name += selector[j + 1] ?? "";
          j += 2;
        } else name += selector[j++];
      }
      all.push(name);
      if (depth === 0) outside.push(name);
      i = j - 1;
    }
  }
  return outside.at(-1) ?? all.reduce((best, name) => (name.length > best.length ? name : best), "");
}

/** The contents of a JS/TS source's string and template literals, comments left out. */
export function stringLiterals(text) {
  const out = [];
  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    const next = text[i + 1];
    if (ch === "/" && next === "/") {
      while (i < text.length && text[i] !== "\n") i++;
    } else if (ch === "/" && next === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end === -1 ? text.length : end + 2;
    } else if (ch === '"' || ch === "'" || ch === "\x60") {
      let j = i + 1;
      let body = "";
      while (j < text.length && text[j] !== ch) {
        if (text[j] === "\\") {
          body += text.slice(j, j + 2);
          j += 2;
        } else {
          if (ch !== "\x60" && text[j] === "\n") break;
          body += text[j++];
        }
      }
      out.push(body);
      i = j + 1;
    } else i++;
  }
  return out;
}

/** For each file, the classes it uses as a whitespace-separated token inside a string literal. */
export function attributeClasses(classes, sources) {
  const found = new Map();
  for (const [file, text] of sources) {
    const tokens = new Set(stringLiterals(text).flatMap((literal) => literal.split(/[\s"'\x60{}]+/)));
    const used = classes.filter((name) => tokens.has(name)).sort();
    if (used.length > 0) found.set(file, used);
  }
  return found;
}

/** Problems from the classes unlisted files use that Tailwind never generates, against the known list. */
export function tailwindCoverageProblems(found, known = KNOWN_UNSCANNED_TAILWIND) {
  const problems = [];
  for (const [file, classes] of [...found].sort(([a], [b]) => a.localeCompare(b))) {
    const fresh = classes.filter((name) => !(known[file] ?? []).includes(name));
    if (fresh.length > 0) {
      problems.push("apps/web/" + file + " uses Tailwind classes Tailwind never generates (" + fresh.join(", ") + "): postcss.config.js " +
        "scans only the lifted and seam files of " + MANIFEST + "; add the file to seam, or use classes a listed file already uses");
    }
  }
  for (const [file, classes] of Object.entries(known)) {
    for (const name of classes) {
      if (!(found.get(file) ?? []).includes(name)) {
        problems.push("KNOWN_UNSCANNED_TAILWIND in apps/web/scripts/check-web-flat.mjs: " + file + " no longer loses " + name + "; delete it from the list");
      }
    }
  }
  return problems;
}

/** The selectors Tailwind generates through postcss.config.js for src/index.css, scanning extra files as well. */
async function tailwindSelectors(webRoot, extraFiles) {
  const requireFromWeb = createRequire(path.join(webRoot, "package.json"));
  const postcss = createRequire(requireFromWeb.resolve("@tailwindcss/postcss"))("postcss");
  const config = (await import(pathToFileURL(path.join(webRoot, "postcss.config.js")).href)).default;
  const entry = path.join(webRoot, "src", "index.css");
  const extraSources = {
    postcssPlugin: "check-web-flat-extra-sources",
    Once(root, { AtRule }) {
      for (const file of extraFiles) root.append(new AtRule({ name: "source", params: JSON.stringify(path.join(webRoot, file).split(path.sep).join("/")) }));
    },
  };
  const result = await postcss([extraSources, ...config.plugins]).process(readFileSync(entry, "utf8"), { from: entry });
  const selectors = new Set();
  result.root.walkRules((rule) => {
    for (const selector of rule.selectors ?? []) selectors.add(selector);
  });
  return [...selectors];
}

/**
 * The classes each unlisted file uses that Tailwind never generates, or null without apps/web/node_modules. Tailwind's
 * PostCSS plugin keeps its result per stylesheet for the life of the process, so each build runs in its own process.
 */
export function measureUnscannedTailwind(repoRoot, files, manifest) {
  const webRoot = path.join(repoRoot, "apps", "web");
  if (!existsSync(path.join(webRoot, "node_modules", "@tailwindcss", "postcss"))) return null;
  const unlisted = unlistedSourceFiles(files, manifest);
  const build = (extra) =>
    JSON.parse(execFileSync(process.execPath, [fileURLToPath(import.meta.url), "--tailwind-selectors", JSON.stringify(extra)], {
      cwd: repoRoot,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      windowsHide: true,
    }));
  const generated = new Set(build([]));
  const missing = [...new Set(build(unlisted).filter((selector) => !generated.has(selector)).map(selectorClass))].filter(Boolean);
  return attributeClasses(missing, unlisted.map((file) => [file, readFileSync(path.join(webRoot, file), "utf8")]));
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

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain && process.argv[2] === "--tailwind-selectors") {
  const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  process.stdout.write(JSON.stringify(await tailwindSelectors(webRoot, JSON.parse(process.argv[3] ?? "[]"))));
} else if (isMain) {
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
  const files = listFiles(repoRoot);
  const read = (file) => readFileSync(path.join(repoRoot, file), "utf8");
  const problems = findProblems({
    files,
    read,
    exists: (file) => existsSync(path.join(repoRoot, file)),
    installedPortalParts: readInstalledPortalParts(path.join(repoRoot, "apps", "web")),
  });
  let tailwindLine = "Tailwind generates every class unlisted files use (known gaps: KNOWN_UNSCANNED_TAILWIND)";
  let manifest = null;
  try {
    manifest = JSON.parse(read(MANIFEST));
  } catch {
    // findProblems already reported the unreadable manifest.
  }
  const unscanned = manifest ? measureUnscannedTailwind(repoRoot, files, manifest) : null;
  if (unscanned === null) tailwindLine = "NOT RUN: Tailwind @source coverage (needs apps/web/node_modules: pnpm install)";
  else problems.push(...tailwindCoverageProblems(unscanned));
  for (const problem of problems) console.log(problem);
  if (problems.length > 0) process.exit(1);
  console.log("check-web-flat: " + files.length + " files under apps/web, no lift folder or v1 alias import; " + MANIFEST +
    " names real files; Base UI portal parts only through " + PORTAL_SHIM_DIR + "; " + tailwindLine);
}
