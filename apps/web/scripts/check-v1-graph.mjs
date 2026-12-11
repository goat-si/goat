#!/usr/bin/env node
// Structural check of the GOAT 1 tree GOAT 2 now owns (apps/web/src/v1, plus the relocated GOAT 1 packages its alias map
// targets). It replaced scripts/v1-lift.py --check when Stage 3 graduated the lift lock (docs/PROVENANCE.md "Lift lock
// graduated"): the lifted files are ordinary GOAT 2 code, and the alias files are hand-maintained config.
// What still matters, each rule mutation-tested in check-v1-graph.test.mjs:
//   1. apps/web/tsconfig.v1.paths.json equals the TypeScript paths src/v1/aliases.json + src/v1/seam/npm-aliases.json
//      produce (tsc and vite-plugin-v1.ts must see one map);
//   2. every alias target exists, and the retired src/v1/workspace-bridges.json stays gone (Stage 3 PR-5);
//   3. every import in the v1 tree resolves under vite-plugin-v1.ts's rules, side-effect imports and CSS @import / url()
//      included (tsc does not see those); every source file of the GOAT 1 workspace packages the alias map targets
//      resolves as Node resolves it from its own package, which is how Vite, the phone and the package tests load it;
//      an npm subpath is checked against the package's exports wherever node_modules is installed (local runs,
//      lane-merge, the release gate, Fast TypeScript checks), and against the declared dependencies alone without it
//      (Repo Hygiene);
//   4. no file there imports a Base UI part that renders a Portal unless the alias map answers it with its
//      seam/base-ui shim (which mounts portals into the [data-v1][data-v1-portal] root);
//   5. every bridge re-export file ("// Bridge: v1 ...") is well-formed and some file of the v1 graph imports it.
//   6. the @v1/* entries vite-plugin-v1.ts answers itself (@v1/surfaces, V1_NARROW_ENTRIES) exist, and npm-aliases.json
//      gives each narrow entry the same target, so tsc sees what Vite loads.
//   7. no hidden bridge: a package source file that imports a specifier the alias map answers gets the file Node gives
//      it (tsconfig.v1.paths.json applies to package files in tsc, Vite resolves them without the map); package test
//      support (testing/, *.bench.ts) is exempt, so no v1 source and no shipped package source may import it.
// Node built-ins only: CI Repo Hygiene runs it without pnpm install.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { builtinModules } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// Portal parts of @base-ui/react 1.9.0 (each part whose index.parts.d.mts exports a Portal). Pinned to the lockfile so
// a check without node_modules sees the same list; a Base UI update fails here until the pin is reviewed.
export const BASE_UI_PORTAL_VERSION = "1.9.0";
export const BASE_UI_PORTAL_PARTS = Object.freeze([
  "alert-dialog", "autocomplete", "combobox", "context-menu", "dialog", "drawer", "menu", "navigation-menu",
  "popover", "preview-card", "select", "toast", "tooltip",
]);
export const PATHS_NOTE =
  "Hand-maintained: the TypeScript paths of src/v1/aliases.json + src/v1/seam/npm-aliases.json (vite-plugin-v1.ts " +
  "resolves the same map). Edit those two files, then this one; node apps/web/scripts/check-v1-graph.mjs checks they agree.";

const CODE_EXT = /\.(?:[cm]?[jt]sx?)$/u;
const SCANNED_EXT = /\.(?:[cm]?[jt]sx?|css)$/u;
// Vite's resolve.extensions, then the TypeScript bundler rule that "./x.js" may name x.ts.
const EXTENSIONS = [".mjs", ".js", ".mts", ".ts", ".jsx", ".tsx", ".json"];
const BRIDGE_HEADERS = ["// Bridge: v1 ", "/* Bridge: v1 "];
// The import forms scripts/v1-lift.py scanned: static import/export ... from, dynamic import(), side-effect import; in
// CSS, @import and relative url().
const IMPORT_RE =
  /(?:^|\n)\s*(?:import|export)\s[^;=]*?from\s*["']([^"']+)["']|import\(\s*["']([^"']+)["']\s*\)|(?:^|\n)\s*import\s*["']([^"']+)["']/gu;
const CSS_IMPORT_RE = /@import\s+(?:url\(\s*)?["']([^"']+)["']/gu;
const CSS_URL_RE = /url\(\s*["']?(\.{1,2}\/[^"')]+)["']?\s*\)/gu;
// Entries GOAT 2 code imports that vite-plugin-v1.ts answers before the alias map.
const V1_ENTRY = "@v1/surfaces";
const V1_ENTRY_FILE = "surfaces.ts";
const NARROW_ENTRY_RE = /const V1_NARROW_ENTRIES = new Map<string, string>\(\[([\s\S]*?)\]\);/u;
const TYPE_ONLY_RE = /^\s*(?:import|export)\s+type\s/u;
// vitest.config.ts resolve.alias for the lifted Ghostty tests: v1's repo-root native/ folder lives under src/v1/native/.
const VITEST_ALIASES = [[/^(?:\.\.\/){5}native\/libghostty-vt\//u, "apps/web/src/v1/native/libghostty-vt/"]];
const TEST_FILE = /\.(?:test|spec)\.[cm]?[jt]sx?$/u;
// Package test support (fixtures and setup under testing/, benchmarks): run by the package's own runner. Rule 7 leaves it
// alone because Rule 3 keeps it out of the shipped web graph: no v1 source and no package source outside test support may
// import it (tests may).
const PACKAGE_TEST_SUPPORT = /(?:^|\/)testing\/|\.bench\.[cm]?[jt]sx?$/u;
const GLOB_RE = /import\.meta\.glob(?:Eager)?\s*(?:<[^>]*>)?\s*\(\s*(\[[^\]]*\]|["'][^"']+["'])/gu;

const posix = (file) => file.split(path.sep).join("/");

function readJson(file, problems, label) {
  try {
    return JSON.parse(readFileSync(file, "utf8"));
  } catch (error) {
    problems.push(label + " is not readable JSON: " + error.message);
    return {};
  }
}

function withoutNote(map) {
  const copy = { ...map };
  delete copy["//"];
  return copy;
}

/** apps/web/tsconfig.v1.paths.json as aliases.json + npm-aliases.json produce it (npm-aliases.json wins). */
export function expectedPathsJson(aliases, npmAliases) {
  const merged = { ...withoutNote(aliases), ...withoutNote(npmAliases) };
  const rel = (target) => "./" + posix(path.relative("apps/web", target));
  const paths = {};
  if (merged["~"] !== undefined) paths["~/*"] = [rel(merged["~"]) + "/*"];
  for (const key of Object.keys(merged).sort()) if (key !== "~") paths[key] = [rel(merged[key])];
  return JSON.stringify({ "//": PATHS_NOTE, compilerOptions: { paths } }, null, 2) + "\n";
}

function walk(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    if (entry.name === "node_modules") continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else out.push(full);
  }
  return out;
}

const isFile = (file) => existsSync(file) && statSync(file).isFile();

function resolveFile(candidate) {
  if (isFile(candidate)) return candidate;
  for (const ext of EXTENSIONS) if (isFile(candidate + ext)) return candidate + ext;
  const js = /\.(?:[cm]?js|jsx)$/u.exec(candidate);
  if (js) {
    const stem = candidate.slice(0, -js[0].length);
    for (const ext of [".ts", ".tsx", ".mts", ".cts"]) if (isFile(stem + ext)) return stem + ext;
  }
  for (const ext of EXTENSIONS) if (isFile(path.join(candidate, "index" + ext))) return path.join(candidate, "index" + ext);
  return null;
}

function packageName(spec) {
  const parts = spec.split("/");
  return spec.startsWith("@") ? parts.slice(0, 2).join("/") : parts[0];
}

function globRegExp(pattern) {
  let out = "";
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern[i];
    if (c === "*" && pattern[i + 1] === "*") { out += ".*"; i++; if (pattern[i + 1] === "/") i++; }
    else if (c === "*") out += "[^/]*";
    else if (c === "{") out += "(?:";
    else if (c === "}") out += ")";
    else if (c === "," ) out += "|";
    else out += c.replace(/[.+?^$()|[\]\\]/gu, "\\$&");
  }
  return new RegExp("^" + out + "$", "u");
}

function manifestDeps(manifest) {
  const names = new Set();
  if (!isFile(manifest)) return names;
  const json = JSON.parse(readFileSync(manifest, "utf8"));
  for (const key of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
    for (const name of Object.keys(json[key] ?? {})) names.add(name);
  }
  return names;
}

const typesPackage = (name) => "@types/" + (name.startsWith("@") ? name.slice(1).replace("/", "__") : name);

/**
 * Whether an installed package answers a bare specifier: the package folder exists in one of nodeModules (nearest
 * first) and its exports map (or, without one, its files) has the subpath. Type-only imports are erased by the build, so
 * the package or its @types package being installed is enough. Returns null when it resolves, else the reason.
 */
export function installedResolution(spec, nodeModules, typeOnly, conditions = WEB_CONDITIONS) {
  const name = packageName(spec);
  const dir = nodeModules.map((root) => path.join(root, name)).find((candidate) => existsSync(candidate));
  if (dir === undefined) {
    const types = nodeModules.some((root) => existsSync(path.join(root, typesPackage(name))));
    return typeOnly && types ? null : name + " is not installed";
  }
  if (typeOnly) return null;
  const manifest = path.join(dir, "package.json");
  const json = isFile(manifest) ? JSON.parse(readFileSync(manifest, "utf8")) : {};
  const sub = spec.slice(name.length);
  if (json.exports === undefined || json.exports === null) {
    if (sub === "" || resolveFile(path.join(dir, sub)) !== null) return null;
    return name + " has no file " + sub.slice(1);
  }
  return exportsResolution(json, sub, name, dir, conditions);
}

/** Node's PACKAGE_TARGET_RESOLVE over one exports value: the first target string the conditions select, or null. */
function exportsTarget(value, conditions) {
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    for (const entry of value) {
      const target = exportsTarget(entry, conditions);
      if (target !== null) return target;
    }
    return null;
  }
  if (value !== null && typeof value === "object") {
    for (const [condition, entry] of Object.entries(value)) {
      if (condition !== "default" && !conditions.has(condition)) continue;
      const target = exportsTarget(entry, conditions);
      if (target !== null) return target;
    }
  }
  return null;
}

/**
 * Whether package.json exports (of the package in dir) answer subpath sub ("" for the root) under the given runtime
 * conditions with a file that exists, patterns included; null when they do, else the reason.
 */
function exportsResolution(json, sub, name, dir, conditions) {
  return exportsFile(json, sub, name, dir, conditions).reason;
}

/** The file package.json exports answer subpath sub with ({ file, reason: null }), or why they do not ({ reason }). */
function exportsFile(json, sub, name, dir, conditions) {
  const exportsField = json.exports;
  if (exportsField === undefined || exportsField === null) return { reason: name + " has no exports for ." + sub };
  const map = typeof exportsField === "object" && !Array.isArray(exportsField) && Object.keys(exportsField).some((key) => key.startsWith("."))
    ? exportsField
    : { ".": exportsField };
  const key = "." + sub;
  let value;
  let star = "";
  if (Object.hasOwn(map, key) && !key.includes("*")) value = map[key];
  else {
    // The longest matching pattern wins, as in Node's PACKAGE_IMPORTS_EXPORTS_RESOLVE.
    let best = "";
    for (const pattern of Object.keys(map)) {
      const at = pattern.indexOf("*");
      if (at === -1) continue;
      const [head, tail] = [pattern.slice(0, at), pattern.slice(at + 1)];
      if (key.startsWith(head) && key.endsWith(tail) && key.length >= pattern.length && pattern.length > best.length) {
        best = pattern;
        star = key.slice(head.length, key.length - tail.length);
      }
    }
    if (best === "") return { reason: name + " does not export " + key };
    value = map[best];
  }
  const target = exportsTarget(value, conditions);
  if (target === null) return { reason: name + " exports " + key + " under none of " + [...conditions].join(", ") };
  const file = path.join(dir, target.replaceAll("*", star));
  return isFile(file) ? { file, reason: null } : { reason: name + " exports " + key + " as " + target.replaceAll("*", star) + ", which does not exist" };
}

// Export conditions a production web build resolves with (Vite: import, module, browser, production, default; style for a
// CSS @import), and those under which the in-place packages' own files load (the phone bundle, their tests).
const WEB_CONDITIONS = new Set(["import", "module", "browser", "production"]);
const WEB_CSS_CONDITIONS = new Set([...WEB_CONDITIONS, "style"]);
const PACKAGE_CONDITIONS = new Set(["import", "module", "browser", "react-native", "node", "require"]);

/** Installed Base UI parts whose index.parts.d.mts exports a Portal, or null without node_modules. */
function installedPortalParts(webRoot) {
  const baseUi = path.join(webRoot, "node_modules", "@base-ui", "react");
  if (!existsSync(baseUi)) return null;
  const parts = [];
  for (const name of readdirSync(baseUi).sort()) {
    const file = path.join(baseUi, name, "index.parts.d.mts");
    if (isFile(file) && /\bPortal\b/u.test(readFileSync(file, "utf8"))) parts.push(name);
  }
  return parts;
}

/** The import specifiers of a source or CSS file, with whether each is a type-only import (erased by the build). */
function importsOf(text, isCss) {
  if (isCss) {
    return [...text.matchAll(CSS_IMPORT_RE), ...text.matchAll(CSS_URL_RE)].map((m) => ({ rawSpec: m[1], typeOnly: false }));
  }
  return [...text.matchAll(IMPORT_RE)].map((m) => ({ rawSpec: m[1] ?? m[2] ?? m[3], typeOnly: m[1] !== undefined && TYPE_ONLY_RE.test(m[0]) }));
}

export function checkV1Graph(repoRoot) {
  const problems = [];
  const webRoot = path.join(repoRoot, "apps", "web");
  const v1Dir = path.join(webRoot, "src", "v1");
  const seamDir = path.join(v1Dir, "seam");
  const repo = (file) => posix(path.relative(repoRoot, file));

  // Rule 1: the TypeScript paths equal the alias maps.
  const aliases = readJson(path.join(v1Dir, "aliases.json"), problems, "apps/web/src/v1/aliases.json");
  const npmAliases = readJson(path.join(seamDir, "npm-aliases.json"), problems, "apps/web/src/v1/seam/npm-aliases.json");
  const pathsFile = path.join(webRoot, "tsconfig.v1.paths.json");
  const expectedPaths = expectedPathsJson(aliases, npmAliases);
  if (!isFile(pathsFile) || readFileSync(pathsFile, "utf8") !== expectedPaths) {
    problems.push("apps/web/tsconfig.v1.paths.json does not match aliases.json + seam/npm-aliases.json: write the paths " +
      "they produce (expectedPathsJson in apps/web/scripts/check-v1-graph.mjs)");
  }

  // Rule 2: alias targets exist (same map as vite-plugin-v1.ts load()), and the package bridges stay retired.
  const lifted = withoutNote(aliases);
  const map = { ...lifted, ...withoutNote(npmAliases) };
  if (lifted["~"] !== "apps/web/src/v1") problems.push('apps/web/src/v1/aliases.json must map "~" to apps/web/src/v1');
  for (const [file, label] of [[lifted, "aliases.json"], [withoutNote(npmAliases), "seam/npm-aliases.json"]]) {
    for (const [spec, target] of Object.entries(file)) {
      if (spec === "~") continue;
      if (!isFile(path.join(repoRoot, target))) problems.push("alias target missing: " + spec + " -> " + target + " (" + label + ")");
    }
  }
  if (existsSync(path.join(v1Dir, "workspace-bridges.json"))) {
    problems.push("apps/web/src/v1/workspace-bridges.json is retired (Stage 3 PR-5): packages resolve their own imports, " +
      "so move a web-only module into apps/web or pass what differs as a parameter");
  }
  // The GOAT 1 workspace packages the alias map targets; Rule 3 checks their files with Node's rules.
  const packageRoots = [...new Set(Object.values(lifted).map((t) => /^packages\/(?:contracts|shared|client-runtime|pen-protocol)\//u.exec(t)?.[0]).filter(Boolean))]
    .map((root) => path.join(repoRoot, root));

  // Rule 4 inputs: the portal parts, pinned to the lockfile and to node_modules when installed.
  const lockFile = path.join(repoRoot, "pnpm-lock.yaml");
  const lockVersions = isFile(lockFile)
    ? new Set([...readFileSync(lockFile, "utf8").matchAll(/'@base-ui\/react@([^'(:]+)/gu)].map((m) => m[1]))
    : new Set();
  if (lockVersions.size !== 1 || !lockVersions.has(BASE_UI_PORTAL_VERSION)) {
    problems.push("pnpm-lock.yaml has @base-ui/react " + ([...lockVersions].join(", ") || "none") + ", the portal pin is " +
      BASE_UI_PORTAL_VERSION + ": review BASE_UI_PORTAL_PARTS in apps/web/scripts/check-v1-graph.mjs");
  }
  const installed = installedPortalParts(webRoot);
  if (installed && installed.join(",") !== BASE_UI_PORTAL_PARTS.join(",")) {
    problems.push("installed @base-ui/react portal parts (" + installed.join(", ") + ") differ from BASE_UI_PORTAL_PARTS");
  }
  const portalParts = new Set(BASE_UI_PORTAL_PARTS);
  const baseUiShim = path.join(seamDir, "base-ui");

  // Rule 6: the entries vite-plugin-v1.ts answers before the alias map.
  const goat2Seam = path.join(seamDir, "goat2");
  if (!isFile(path.join(goat2Seam, V1_ENTRY_FILE))) problems.push(V1_ENTRY + " entry missing: apps/web/src/v1/seam/goat2/" + V1_ENTRY_FILE);
  const pluginFile = path.join(webRoot, "vite-plugin-v1.ts");
  const narrow = isFile(pluginFile) ? NARROW_ENTRY_RE.exec(readFileSync(pluginFile, "utf8")) : null;
  if (narrow === null) problems.push("apps/web/vite-plugin-v1.ts has no V1_NARROW_ENTRIES map this check can read");
  else {
    for (const [, spec, file] of narrow[1].matchAll(/\["(@v1\/[^"]+)",\s*"([^"]+)"\]/gu)) {
      const target = "apps/web/src/v1/seam/goat2/" + file;
      if (!isFile(path.join(repoRoot, target))) problems.push("narrow entry " + spec + " missing: " + target);
      if (map[spec] !== target) problems.push("narrow entry " + spec + " is " + target + " in vite-plugin-v1.ts but " + (map[spec] ?? "absent") + " in seam/npm-aliases.json");
    }
  }

  // Rule 3: the import graph. Bare specifiers resolve from apps/web (vite-plugin-v1.ts webImporter): the web's own
  // dependencies, or the root workspace's, which Node finds one folder up.
  const rootDeps = manifestDeps(path.join(repoRoot, "package.json"));
  const declared = new Set([...manifestDeps(path.join(webRoot, "package.json")), ...rootDeps]);
  const webNodeModules = [path.join(webRoot, "node_modules"), path.join(repoRoot, "node_modules")];
  const installedMode = existsSync(webNodeModules[0]);
  const builtins = new Set(builtinModules);
  const tree = walk(v1Dir).filter((file) => SCANNED_EXT.test(file));
  const queue = [...tree];
  const scanned = new Set();
  const importers = new Map(); // resolved file -> Set(importer) for every edge of the v1 graph
  let imports = 0;
  const edge = (importer, target) => {
    if (!importers.has(target)) importers.set(target, new Set());
    importers.get(target).add(importer);
    if (!scanned.has(target) && isFile(target) && SCANNED_EXT.test(target) && !target.includes(path.sep + "node_modules" + path.sep)) {
      if (target.startsWith(v1Dir + path.sep)) queue.push(target);
    }
  };
  const checkNodeModulesPath = (importer, spec, file) => {
    const rest = posix(file).split("/node_modules/").pop();
    const name = packageName(rest);
    if (!declared.has(name)) problems.push("unresolved " + spec + " in " + repo(importer) + " (" + name + " is not a dependency of apps/web)");
    const part = /^@base-ui\/react\/([a-z-]+)\//u.exec(rest)?.[1];
    if (part && portalParts.has(part) && !importer.startsWith(baseUiShim + path.sep)) {
      problems.push("Base UI portal part reached through node_modules outside seam/base-ui: " + spec + " in " + repo(importer));
    }
    if (existsSync(path.join(webRoot, "node_modules")) && !isFile(file)) {
      problems.push("unresolved " + spec + " in " + repo(importer));
    }
  };
  while (queue.length > 0) {
    const importer = queue.shift();
    if (scanned.has(importer)) continue;
    scanned.add(importer);
    const text = readFileSync(importer, "utf8");
    if (!importer.startsWith(v1Dir + path.sep)) continue;
    const isCss = importer.endsWith(".css");
    for (const { rawSpec, typeOnly } of importsOf(text, isCss)) {
      imports++;
      const spec = rawSpec.split("?")[0];
      if (spec.startsWith("\0") || spec.startsWith("virtual:") || /^[a-z][a-z0-9+.-]*:/iu.test(spec) && !spec.startsWith("node:")) continue;
      if (spec.startsWith("/") || spec.startsWith("#") || spec === "") continue; // public assets, fragments
      if (spec.startsWith("node:") || builtins.has(spec)) continue;
      // perf.md #10 override in vite-plugin-v1.ts.
      if (spec === "../../lib/lruCache" && importer.endsWith(path.join("components", "chat", "MarkdownCodeBlock.tsx"))) {
        const target = path.join(seamDir, "lib", "highlightLruCache.ts");
        if (!isFile(target)) problems.push("unresolved " + rawSpec + " in " + repo(importer) + " (seam/lib/highlightLruCache.ts)");
        else edge(importer, target);
        continue;
      }
      let target = null;
      let named = null;
      const vitestAlias = TEST_FILE.test(importer) ? VITEST_ALIASES.find(([find]) => find.test(spec)) : undefined;
      if (spec === V1_ENTRY) named = path.join(seamDir, "goat2", "surfaces.ts");
      else if (vitestAlias) named = path.join(repoRoot, spec.replace(vitestAlias[0], vitestAlias[1]));
      else if (spec.startsWith("~/")) named = path.join(repoRoot, lifted["~"] ?? "apps/web/src/v1", spec.slice(2));
      else if (map[spec] !== undefined) named = path.join(repoRoot, map[spec]);
      if (named !== null) {
        target = resolveFile(named);
        if (target === null) { problems.push("unresolved " + rawSpec + " in " + repo(importer)); continue; }
        edge(importer, target);
        continue;
      }
      if (spec.startsWith(".")) {
        const candidate = path.resolve(path.dirname(importer), spec);
        if (candidate.includes(path.sep + "node_modules" + path.sep)) { checkNodeModulesPath(importer, rawSpec, candidate); continue; }
        target = resolveFile(candidate);
        if (target === null) { problems.push("unresolved " + rawSpec + " in " + repo(importer)); continue; }
        edge(importer, target);
        continue;
      }
      // Bare npm specifier, not aliased.
      const part = /^@base-ui\/react\/([a-z-]+)$/u.exec(spec)?.[1];
      if (part && portalParts.has(part)) {
        problems.push("Base UI portal part without a shim: " + spec + " in " + repo(importer) + " (add seam/base-ui/" + part +
          ".ts and its aliases.json entry, or use a part without a Portal)");
        continue;
      }
      if (spec === "@base-ui/react") {
        problems.push("@base-ui/react root import bypasses the portal shims: import the part (@base-ui/react/<part>) in " + repo(importer));
        continue;
      }
      const name = packageName(spec);
      if (!declared.has(name) && !declared.has(typesPackage(name))) {
        problems.push("unresolved " + rawSpec + " in " + repo(importer) + " (not aliased and " + name + " is not a dependency of apps/web)");
        continue;
      }
      const reason = installedMode ? installedResolution(spec, webNodeModules, typeOnly, isCss ? WEB_CSS_CONDITIONS : WEB_CONDITIONS) : null;
      if (reason !== null) problems.push("unresolved " + rawSpec + " in " + repo(importer) + " (" + reason + ")");
    }
    // import.meta.glob patterns count as edges for the orphan rule.
    for (const m of text.matchAll(GLOB_RE)) {
      for (const pm of m[1].matchAll(/["'](\.{1,2}\/[^"']+|~\/[^"']+)["']/gu)) {
        const pattern = pm[1].startsWith("~/") ? path.join(v1Dir, pm[1].slice(2)) : path.resolve(path.dirname(importer), pm[1]);
        const re = globRegExp(posix(pattern));
        for (const file of tree) if (re.test(posix(file))) edge(importer, file);
      }
    }
  }

  // Rule 3, the package roots: every source file resolves as Node resolves it from its own package (its dependencies,
  // or itself by name through its exports), whether the web loads it or not. Their tests run under the package's own
  // runner, which resolves them. Rule 7 rides along: an import the alias map answers must land where Node lands it.
  const workspacePackages = new Map();
  for (const entry of existsSync(path.join(repoRoot, "packages")) ? readdirSync(path.join(repoRoot, "packages")) : []) {
    const manifest = path.join(repoRoot, "packages", entry, "package.json");
    if (!isFile(manifest)) continue;
    const json = JSON.parse(readFileSync(manifest, "utf8"));
    if (typeof json.name === "string") workspacePackages.set(json.name, { json, dir: path.dirname(manifest) });
  }
  const hiddenBridge = (importer, rawSpec, spec) => {
    const aliased = map[spec];
    if (aliased === undefined || PACKAGE_TEST_SUPPORT.test(posix(importer))) return;
    const name = packageName(spec);
    const workspace = workspacePackages.get(name);
    const nodeFile = workspace ? exportsFile(workspace.json, spec.slice(name.length), name, workspace.dir, PACKAGE_CONDITIONS).file : undefined;
    const aliasFile = resolveFile(path.join(repoRoot, aliased));
    if (nodeFile !== undefined && aliasFile !== null && path.resolve(nodeFile) === path.resolve(aliasFile)) return;
    problems.push("hidden bridge: " + repo(importer) + " imports " + rawSpec + ", which the v1 alias map answers with " + aliased +
      " while Vite loads " + (nodeFile !== undefined ? repo(nodeFile) : "the package's own resolution") + " (tsc applies the map to package files)");
  };
  const packageScanned = new Set();
  const isTestSupport = (file) => packageRoots.some((root) => file.startsWith(root)) && PACKAGE_TEST_SUPPORT.test(posix(file));
  // Package test support stays out of the shipped web graph, which is what lets Rule 7 skip it.
  for (const [target, users] of importers) {
    if (!isTestSupport(target)) continue;
    for (const user of users) if (!TEST_FILE.test(user)) problems.push("web file " + repo(user) + " imports package test support " + repo(target));
  }
  const supportImport = (importer, rawSpec, file) => {
    if (file && isTestSupport(file) && !PACKAGE_TEST_SUPPORT.test(posix(importer))) {
      problems.push("package source " + repo(importer) + " imports test support " + rawSpec + " (" + repo(file) + "): keep test support out of shipped code");
    }
  };
  for (const root of packageRoots) {
    const deps = new Set([...manifestDeps(path.join(root, "package.json")), ...rootDeps]);
    const self = isFile(path.join(root, "package.json")) ? JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")) : {};
    const nodeModules = [path.join(root, "node_modules"), path.join(repoRoot, "node_modules")];
    for (const importer of walk(root).filter((file) => SCANNED_EXT.test(file) && !TEST_FILE.test(file))) {
      packageScanned.add(importer);
      for (const { rawSpec, typeOnly } of importsOf(readFileSync(importer, "utf8"), importer.endsWith(".css"))) {
        imports++;
        const spec = rawSpec.split("?")[0];
        if (spec === "" || spec.startsWith("/") || spec.startsWith("#") || /^[a-z][a-z0-9+.-]*:/iu.test(spec) || builtins.has(spec)) continue;
        if (spec.startsWith(".")) {
          const file = resolveFile(path.resolve(path.dirname(importer), spec));
          if (file === null) problems.push("unresolved " + rawSpec + " in " + repo(importer));
          else supportImport(importer, rawSpec, file);
          continue;
        }
        const name = packageName(spec);
        hiddenBridge(importer, rawSpec, spec);
        const workspace = workspacePackages.get(name);
        if (workspace) supportImport(importer, rawSpec, exportsFile(workspace.json, spec.slice(name.length), name, workspace.dir, PACKAGE_CONDITIONS).file);
        if (name === self.name) {
          const reason = exportsResolution(self, spec.slice(name.length), name, root, PACKAGE_CONDITIONS);
          if (reason !== null) problems.push("unresolved " + rawSpec + " in " + repo(importer) + " (" + reason + ")");
          continue;
        }
        if (!deps.has(name) && !deps.has(typesPackage(name))) {
          problems.push("unresolved " + rawSpec + " in " + repo(importer) + " (" + name + " is not a dependency of " + repo(root) + ")");
          continue;
        }
        const reason = installedMode ? installedResolution(spec, nodeModules, typeOnly, PACKAGE_CONDITIONS) : null;
        if (reason !== null) problems.push("unresolved " + rawSpec + " in " + repo(importer) + " (" + reason + ")");
      }
    }
  }

  // Rule 4 for aliased parts: an alias that answers a portal part must be its shim.
  for (const part of portalParts) {
    const target = map["@base-ui/react/" + part];
    if (target !== undefined && target !== "apps/web/src/v1/seam/base-ui/" + part + ".ts") {
      problems.push("@base-ui/react/" + part + " is aliased to " + target + ", not its portal shim apps/web/src/v1/seam/base-ui/" + part + ".ts");
    }
  }

  // Rule 5: bridge re-export files.
  for (const file of tree) {
    if (file.startsWith(seamDir + path.sep)) continue;
    const head = readFileSync(file, "utf8").slice(0, 16);
    if (!BRIDGE_HEADERS.some((h) => head.startsWith(h))) continue;
    const rel = path.relative(v1Dir, file);
    const seamFile = path.join(seamDir, rel);
    const body = readFileSync(file, "utf8");
    const v1Path = posix(rel).startsWith("packages/") ? posix(rel) : "apps/web/src/" + posix(rel);
    let spec = posix(path.relative(path.dirname(file), seamFile));
    if (!spec.startsWith(".")) spec = "./" + spec;
    let expected;
    if (file.endsWith(".css")) {
      expected = "/* Bridge: v1 " + v1Path + " is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table). */\n@import \"" + spec + "\";\n";
    } else {
      expected = "// Bridge: v1 " + v1Path + " is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table).\nexport * from \"" + spec + "\";\n";
      if (isFile(seamFile) && /^export default /mu.test(readFileSync(seamFile, "utf8"))) expected += "export { default } from \"" + spec + "\";\n";
    }
    if (!isFile(seamFile)) problems.push("bridge re-export has no seam module: " + repo(file) + " (seam/" + posix(rel) + ")");
    else if (body !== expected) problems.push("bridge re-export is not the one-line re-export of seam/" + posix(rel) + ": " + repo(file));
    const users = [...(importers.get(file) ?? [])].filter((user) => user !== file);
    if (users.length === 0) problems.push("orphan bridge re-export (no file of the v1 graph imports it): " + repo(file));
  }

  problems.sort();
  return { problems, stats: { treeFiles: tree.length, scanned: scanned.size + packageScanned.size, imports } };
}

const invokedDirectly = process.argv[1] !== undefined && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (invokedDirectly) {
  const rootFlag = process.argv.indexOf("--root");
  const repoRoot = rootFlag !== -1 ? path.resolve(process.argv[rootFlag + 1]) : path.resolve(fileURLToPath(new URL("../../..", import.meta.url)));
  const { problems, stats } = checkV1Graph(repoRoot);
  for (const problem of problems) console.log(problem);
  console.log("check-v1-graph: " + stats.scanned + " files scanned (" + stats.treeFiles + " in apps/web/src/v1), " + stats.imports +
    " imports, " + problems.length + " problems");
  process.exit(problems.length > 0 ? 1 : 0);
}
