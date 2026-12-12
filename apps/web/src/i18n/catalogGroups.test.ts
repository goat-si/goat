// P14-4b (devlog 2026-12-12-p14-4b-web-entry-bundle-diet): English is the core catalog (coreCatalog.ts, bundled with the
// entry) plus lazy groups (groups/*.ts) that register their strings when a module imports them, so t() finds a lazy key
// only once its group module ran. This proves on the source import graph that it always has: every module that names a
// key of a lazy group (a literal key, or a literal prefix such as "settings.search." or `settings.search.${id}`) loads,
// from every place it can load from (the entry, or the import() of a module whose static imports reach it), only after
// the group: the group is in that load's static imports, or every module that import()s it runs only once the group ran.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const src = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const enDir = join(src, "i18n", "translations", "en");
const groupsDir = join(src, "i18n", "groups");
const rel = (file: string) => relative(src, file);

// Static value imports and re-exports ("import type" carries no runtime edge), and import() of a literal path.
const STATIC_IMPORT = /^\s*(?:import|export)\s+(?!type\s)(?:[^"';]*?\sfrom\s+)?["']([^"']+)["']/gm;
const DYNAMIC_IMPORT = /\bimport\(\s*["']([^"']+)["']\s*\)/g;
// A dotted literal: a key, a key's prefix ("settings.search."), or a template head (`settings.search.${id}`).
const DOTTED_LITERAL = /(["'\x60])([A-Za-z][A-Za-z0-9]*(?:\.[A-Za-z0-9_-]+)*\.?)(?:\1|(\$\{))/g;

/** Source text with comments blanked (strings kept), so a key named in a comment requires nothing. */
function withoutComments(text: string): string {
  let out = "";
  for (let i = 0; i < text.length; ) {
    const ch = text[i]!;
    const next = text[i + 1];
    if (ch === "/" && next === "/") {
      while (i < text.length && text[i] !== "\n") i++;
    } else if (ch === "/" && next === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end === -1 ? text.length : end + 2;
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

function productionFiles(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      if (path !== join(src, "test")) productionFiles(path, out);
    } else if (/\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && !name.endsWith(".d.ts")) {
      out.push(path);
    }
  }
  return out;
}

function resolveSpecifier(from: string, spec: string, known: ReadonlySet<string>): string | null {
  // "~/x" is apps/web/src/x for every importer (vite-resolve.ts webAlias).
  const base = spec.startsWith("~/") ? join(src, spec.slice(2)) : spec.startsWith(".") ? resolve(dirname(from), spec) : null;
  if (!base) return null;
  for (const candidate of [base, base + ".ts", base + ".tsx", join(base, "index.ts"), join(base, "index.tsx")]) {
    if (known.has(candidate)) return candidate;
  }
  return null;
}

const domainFile = (domain: string) => join(enDir, domain + ".json");
const domains = readdirSync(enDir).filter((name) => name.endsWith(".json")).map((name) => name.slice(0, -5));
const keyDomain = new Map<string, string>();
for (const domain of domains) {
  for (const key of Object.keys(JSON.parse(readFileSync(domainFile(domain), "utf8")) as Record<string, string>)) keyDomain.set(key, domain);
}
const keys = [...keyDomain.keys()];

/** Each group module's domains, from its imports of ../translations/en/<domain>.json. */
const groups = new Map<string, readonly string[]>(
  readdirSync(groupsDir)
    .filter((name) => name.endsWith(".ts") && !name.includes(".test."))
    .map((name) => {
      const text = readFileSync(join(groupsDir, name), "utf8");
      return [join(groupsDir, name), [...text.matchAll(/from "\.\.\/translations\/en\/([^"]+)\.json"/g)].map((m) => m[1]!)];
    }),
);
const domainGroup = new Map<string, string>();
for (const [group, groupDomains] of groups) for (const domain of groupDomains) domainGroup.set(domain, group);

const files = productionFiles(src);
const known = new Set(files);
const staticEdges = new Map<string, string[]>();
const dynamicEdges = new Map<string, string[]>();
const needs = new Map<string, Map<string, string>>(); // file -> lazy group -> a key that needs it
for (const file of files) {
  const code = withoutComments(readFileSync(file, "utf8"));
  const resolved = (re: RegExp) => [...code.matchAll(re)].map((m) => resolveSpecifier(file, m[1]!, known)).filter((f): f is string => f !== null);
  staticEdges.set(file, resolved(STATIC_IMPORT));
  dynamicEdges.set(file, resolved(DYNAMIC_IMPORT));
  if (file.startsWith(groupsDir)) continue;
  const needed = new Map<string, string>();
  for (const match of code.matchAll(DOTTED_LITERAL)) {
    const literal = match[2]!;
    if (!literal.includes(".")) continue;
    const prefix = literal.endsWith(".") || match[3] !== undefined ? literal : literal + ".";
    const named = keys.filter((key) => key === literal && match[3] === undefined || key.startsWith(prefix));
    for (const key of named) {
      const group = domainGroup.get(keyDomain.get(key)!);
      if (group && !needed.has(group)) needed.set(group, key);
    }
  }
  if (needed.size > 0) needs.set(file, needed);
}

const closures = new Map<string, Set<string>>();
function closure(root: string): Set<string> {
  let seen = closures.get(root);
  if (seen) return seen;
  seen = new Set([root]);
  const stack = [root];
  while (stack.length > 0) {
    for (const next of staticEdges.get(stack.pop()!) ?? []) {
      if (!seen.has(next)) {
        seen.add(next);
        stack.push(next);
      }
    }
  }
  closures.set(root, seen);
  return seen;
}

const main = join(src, "main.tsx");
const roots = new Set([main, ...[...dynamicEdges.values()].flat()]);
const rootsOf = new Map<string, string[]>();
for (const root of roots) for (const file of closure(root)) rootsOf.set(file, [...(rootsOf.get(file) ?? []), root]);
const importersOf = new Map<string, string[]>();
for (const [file, targets] of dynamicEdges) for (const target of targets) importersOf.set(target, [...(importersOf.get(target) ?? []), file]);

const allGroups = new Set(groups.keys());
const own = (root: string) => new Set([...closure(root)].filter((file) => allGroups.has(file)));
/** The lazy groups surely registered once `root` loaded: its own static imports, plus what every load of each of its
 * importers has (a greatest fixpoint, so a cycle of import()s never adds a group no outside path loads). */
const available = new Map<string, Set<string>>([...roots].map((root) => [root, root === main ? own(root) : new Set(allGroups)]));
for (let changed = true; changed; ) {
  changed = false;
  for (const root of roots) {
    if (root === main) continue;
    const loads = (importersOf.get(root) ?? []).flatMap((importer) => rootsOf.get(importer) ?? []);
    const next = own(root);
    for (const group of allGroups) {
      // A root no live module import()s gets only its own groups: nothing proves what an unseen caller loaded first.
      if (loads.length > 0 && loads.every((load) => available.get(load)!.has(group))) next.add(group);
    }
    if (next.size !== available.get(root)!.size) {
      available.set(root, next);
      changed = true;
    }
  }
}

describe("lazy English catalog groups", () => {
  it("walks the real graph (sanity: the entry is large, and some module needs each lazy group)", () => {
    expect(closure(main).size).toBeGreaterThan(1000);
    expect(groups.size).toBeGreaterThan(0);
    const neededGroups = new Set([...needs.values()].flatMap((needed) => [...needed.keys()]));
    expect([...allGroups].filter((group) => !neededGroups.has(group)).map(rel)).toEqual([]);
  });

  it("splits translations/en: coreCatalog.ts leaves out exactly the domains the groups register, each once", () => {
    const excluded = [...readFileSync(join(src, "i18n", "coreCatalog.ts"), "utf8").matchAll(/"!\.\/translations\/en\/([^"]+)\.json"/g)].map((m) => m[1]!);
    const grouped = [...groups.values()].flat();
    expect(new Set(grouped).size).toBe(grouped.length);
    expect([...excluded].sort()).toEqual([...grouped].sort());
    expect(grouped.filter((domain) => !domains.includes(domain))).toEqual([]);
  });

  it("imports a lazy domain's strings and the whole English catalog only through the group modules", () => {
    const direct = files
      .filter((file) => !file.startsWith(groupsDir))
      .flatMap((file) => {
        const code = withoutComments(readFileSync(file, "utf8"));
        const wholeCatalog = /^\s*import\s+(?!type\s)[^;]*?from\s+["'][^"']*translations\/en(?:\.ts)?["']/m.test(code);
        const lazyDomains = [...code.matchAll(/translations\/en\/([^"'/]+)\.json/g)].map((m) => m[1]!).filter((domain) => domainGroup.has(domain));
        return [...(wholeCatalog ? [rel(file) + ": translations/en.ts"] : []), ...lazyDomains.map((domain) => rel(file) + ": " + domain)];
      })
      .filter((line) => !line.startsWith("i18n/coreCatalog.ts"));
    expect(direct).toEqual([]);
  });

  it("loads every module that names a lazy key only after that key's group", () => {
    const problems: string[] = [];
    for (const [file, needed] of needs) {
      for (const root of rootsOf.get(file) ?? []) {
        for (const [group, key] of needed) {
          if (!available.get(root)!.has(group)) {
            problems.push(rel(file) + " names " + key + " but " + rel(group) + " may not be loaded when " + rel(root) + " loads");
          }
        }
      }
    }
    expect(problems).toEqual([]);
  });
});

