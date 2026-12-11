// @effect-diagnostics nodeBuiltinImport:off - parses real source files on disk.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

const mobileRoot = NodePath.resolve(__dirname, "..");
const srcRoot = NodePath.join(mobileRoot, "src");
const requireFromMobile = NodeModule.createRequire(NodePath.join(mobileRoot, "package.json"));
const babel: {
  parseSync: (code: string, options: Record<string, unknown>) => { program: { body: BabelNode[] } };
} = requireFromMobile("@babel/core");

type PlatformName = "android" | "ios";

interface BabelNode {
  readonly type: string;
  readonly importKind?: string;
  readonly exportKind?: string;
  readonly source?: { readonly value?: string } | null;
  readonly specifiers?: ReadonlyArray<BabelNode>;
  readonly declaration?: BabelNode | null;
  readonly declarations?: ReadonlyArray<BabelNode>;
  readonly id?: {
    readonly name?: string;
    readonly properties?: ReadonlyArray<{ readonly value?: { readonly name?: string } }>;
  } | null;
  readonly imported?: { readonly name?: string; readonly value?: string };
  readonly exported?: { readonly name?: string; readonly value?: string };
  readonly local?: { readonly name?: string };
}

const sourceFiles = NodeFS.readdirSync(srcRoot, { recursive: true })
  .map(String)
  .filter((file) => /\.tsx?$/.test(file) && !/\.(test\.tsx?|d\.ts)$/.test(file))
  .map((file) => `src/${file.split(NodePath.sep).join("/")}`)
  .sort();

const sourceFileSet = new Set(sourceFiles);
const astCache = new Map<string, { program: { body: BabelNode[] } }>();

function parseFile(relPath: string) {
  let ast = astCache.get(relPath);
  if (!ast) {
    const code = NodeFS.readFileSync(NodePath.join(mobileRoot, relPath), "utf8");
    ast = babel.parseSync(code, {
      filename: relPath,
      babelrc: false,
      configFile: false,
      parserOpts: { plugins: ["typescript", "jsx"] },
    });
    astCache.set(relPath, ast);
  }
  return ast;
}

function resolveMetroTarget(fromRel: string, specifier: string, platform: PlatformName): string | null {
  const fromDir = NodePath.dirname(NodePath.join(mobileRoot, fromRel));
  const resolvedBase = NodePath.resolve(fromDir, specifier);
  const relBase = NodePath.relative(mobileRoot, resolvedBase).split(NodePath.sep).join("/");
  // Strip explicit .ts/.tsx if present so Metro extension precedence still applies consistently.
  const stem = relBase.replace(/\.(tsx?)$/, "");
  const candidates = [
    `${stem}.${platform}.tsx`,
    `${stem}.${platform}.ts`,
    `${stem}.native.tsx`,
    `${stem}.native.ts`,
    `${stem}.tsx`,
    `${stem}.ts`,
    `${stem}/index.${platform}.tsx`,
    `${stem}/index.${platform}.ts`,
    `${stem}/index.native.tsx`,
    `${stem}/index.native.ts`,
    `${stem}/index.tsx`,
    `${stem}/index.ts`,
  ];
  return candidates.find((candidate) => sourceFileSet.has(candidate)) ?? null;
}

function collectRuntimeExports(
  relPath: string,
  platform: PlatformName,
  seen = new Set<string>(),
): Set<string> {
  const visitKey = `${platform}:${relPath}`;
  if (seen.has(visitKey)) return new Set();
  seen.add(visitKey);

  const ast = parseFile(relPath);
  const exports = new Set<string>();
  for (const node of ast.program.body) {
    if (node.type === "ExportDefaultDeclaration") {
      exports.add("default");
      continue;
    }
    if (node.type === "ExportNamedDeclaration" && node.exportKind !== "type") {
      if (node.declaration) {
        if (node.declaration.id?.name) exports.add(node.declaration.id.name);
        if (node.declaration.declarations) {
          for (const decl of node.declaration.declarations) {
            if (decl.id?.name) exports.add(decl.id.name);
            else if (decl.id?.properties) {
              for (const prop of decl.id.properties) {
                if (prop.value?.name) exports.add(prop.value.name);
              }
            }
          }
        }
      }
      if (node.specifiers) {
        for (const spec of node.specifiers) {
          if (spec.exportKind === "type") continue;
          const exportedName = spec.exported?.name ?? spec.exported?.value;
          if (exportedName) exports.add(exportedName);
        }
      }
      continue;
    }
    if (node.type === "ExportAllDeclaration" && node.exportKind !== "type") {
      const target = node.source?.value;
      if (target && target.startsWith(".")) {
        const resolved = resolveMetroTarget(relPath, target, platform);
        if (resolved) {
          for (const name of collectRuntimeExports(resolved, platform, seen)) {
            exports.add(name);
          }
        } else {
          exports.add("*");
        }
      } else {
        exports.add("*");
      }
    }
  }
  return exports;
}

describe("Metro platform-resolved runtime exports", () => {
  it("resolves every relative runtime import on both Android and iOS without missing exports", () => {
    const missing: string[] = [];

    for (const relPath of sourceFiles) {
      const platforms: readonly PlatformName[] = /\.android\.tsx?$/.test(relPath)
        ? ["android"]
        : /\.ios\.tsx?$/.test(relPath)
          ? ["ios"]
          : ["android", "ios"];
      const ast = parseFile(relPath);

      for (const node of ast.program.body) {
        let specifier: string | undefined;
        const importedNames: string[] = [];

        if (node.type === "ImportDeclaration" && node.importKind !== "type") {
          specifier = node.source?.value;
          for (const spec of node.specifiers ?? []) {
            if (spec.importKind === "type") continue;
            if (spec.type === "ImportDefaultSpecifier") {
              importedNames.push("default");
            } else if (spec.type === "ImportSpecifier") {
              const importedName = spec.imported?.name ?? spec.imported?.value;
              if (importedName) importedNames.push(importedName);
            }
          }
        } else if (node.type === "ExportNamedDeclaration" && node.exportKind !== "type" && node.source) {
          specifier = node.source.value;
          for (const spec of node.specifiers ?? []) {
            if (spec.exportKind === "type") continue;
            if (spec.local?.name) importedNames.push(spec.local.name);
          }
        }

        if (!specifier || !specifier.startsWith(".") || importedNames.length === 0) continue;

        for (const platform of platforms) {
          const target = resolveMetroTarget(relPath, specifier, platform);
          if (!target) continue;
          const targetExports = collectRuntimeExports(target, platform);
          if (targetExports.has("*")) continue;
          for (const name of importedNames) {
            if (!targetExports.has(name)) {
              missing.push(
                `[${platform}] ${relPath} imports "${name}" from "${specifier}" -> ${target} (missing runtime export)`,
              );
            }
          }
        }
      }
    }

    expect(missing).toEqual([]);
  });
});
