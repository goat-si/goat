// @effect-diagnostics nodeBuiltinImport:off - walks preloaded route graphs on disk.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  resetDetailRoutePreloadsForTests,
  scheduleDetailRouteGroupPreload,
} from "../../deferred-route-screens";

vi.mock("react-native", () => ({ View: "View" }));

const MOBILE_ROOT = NodePath.resolve(__dirname, "../../..");
const WORKSPACE_ROOT = NodePath.resolve(MOBILE_ROOT, "../..");
const babel = NodeModule.createRequire(NodePath.join(MOBILE_ROOT, "package.json"))("@babel/core") as {
  parseSync(code: string, options: Record<string, unknown>): unknown;
  traverse(ast: unknown, visitors: Record<string, (path: unknown) => void>): void;
};

const FORBIDDEN_IDLE_PACKAGES = [
  "react-native-webview",
  "expo-video",
  "expo-document-picker",
  "expo-image-manipulator",
  "expo-image-picker",
  "expo-sqlite",
  "expo-web-browser",
  "expo-sharing",
];

const FORBIDDEN_IDLE_FILES = [
  "apps/mobile/modules/goat-pen/index.ts",
  "apps/mobile/src/native/lazy/penNative.ts",
];

const FUNCTIONS = new Set([
  "FunctionExpression",
  "ArrowFunctionExpression",
  "FunctionDeclaration",
  "ObjectMethod",
  "ClassMethod",
  "ClassPrivateMethod",
]);

function runsAtInit(path: { parentPath: { node: { type: string; callee?: unknown }; parentPath: unknown } | null }): boolean {
  for (
    let current = path.parentPath;
    current !== null;
    current = current.parentPath as typeof current
  ) {
    if (!FUNCTIONS.has(current.node.type)) continue;
    const parent = (current.parentPath as { node?: { type?: string; callee?: unknown } } | null)?.node;
    if (parent?.type !== "CallExpression" || parent.callee !== current.node) return false;
  }
  return true;
}

function staticImportsOf(file: string): ReadonlyArray<string> {
  const ast = babel.parseSync(NodeFS.readFileSync(file, "utf8"), {
    babelrc: false,
    configFile: false,
    filename: file,
    sourceType: "module",
    parserOpts: {
      plugins: [/\.[cm]?tsx?$/.test(file) ? "typescript" : "flow", ...(/\.[cm]?ts$/.test(file) ? [] : ["jsx"])],
    },
  });
  const specifiers: Array<string> = [];
  const pushSource = (node: { readonly source?: { readonly type?: string; readonly value?: unknown } }) => {
    if (node.source?.type === "StringLiteral" && typeof node.source.value === "string") {
      specifiers.push(node.source.value);
    }
  };
  babel.traverse(ast, {
    ImportDeclaration: (path: unknown) => {
      const node = (path as { node: { importKind?: string; specifiers?: Array<{ importKind?: string }> } }).node;
      if (node.importKind === "type") return;
      if (node.specifiers?.length && node.specifiers.every((s) => s.importKind === "type")) return;
      pushSource(node as never);
    },
    ExportNamedDeclaration: (path: unknown) => {
      const node = (path as { node: { exportKind?: string; specifiers?: Array<{ exportKind?: string }> } }).node;
      if (node.exportKind === "type") return;
      if (node.specifiers?.length && node.specifiers.every((s) => s.exportKind === "type")) return;
      pushSource(node as never);
    },
    ExportAllDeclaration: (path: unknown) => {
      const node = (path as { node: { exportKind?: string } }).node;
      if (node.exportKind !== "type") pushSource(node as never);
    },
    CallExpression: (path: unknown) => {
      const typed = path as {
        node: {
          callee?: { type?: string; name?: string };
          arguments?: ReadonlyArray<{ type?: string; value?: unknown }>;
        };
        parentPath: { node: { type: string; callee?: unknown }; parentPath: unknown } | null;
      };
      const first = typed.node.arguments?.[0];
      if (
        typed.node.callee?.type === "Identifier" &&
        typed.node.callee.name === "require" &&
        first?.type === "StringLiteral" &&
        typeof first.value === "string" &&
        runsAtInit(typed)
      ) {
        specifiers.push(first.value);
      }
    },
  });
  return specifiers;
}

function resolveRelative(fromFile: string, specifier: string, platform: "ios" | "android"): string | null {
  const base = NodePath.resolve(NodePath.dirname(fromFile), specifier);
  const candidates = [
    base,
    base.replace(/\.[cm]?js$/, ".ts"),
    base.replace(/\.[cm]?js$/, ".tsx"),
    `${base}.${platform}.ts`,
    `${base}.${platform}.tsx`,
    `${base}.native.ts`,
    `${base}.native.tsx`,
    `${base}.ts`,
    `${base}.tsx`,
    NodePath.join(base, `index.${platform}.ts`),
    NodePath.join(base, `index.${platform}.tsx`),
    NodePath.join(base, "index.ts"),
    NodePath.join(base, "index.tsx"),
  ];
  return candidates.find((c) => NodeFS.statSync(c, { throwIfNoEntry: false })?.isFile()) ?? null;
}

function collectTransitiveGraph(
  entries: ReadonlyArray<string>,
  platform: "ios" | "android",
): { readonly files: ReadonlySet<string>; readonly packages: ReadonlySet<string> } {
  const seen = new Set<string>();
  const packages = new Set<string>();
  const queue = entries.map((entry) => NodePath.join(WORKSPACE_ROOT, entry));
  while (queue.length > 0) {
    const file = queue.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    if (!/\.[cm]?[jt]sx?$/.test(file) || file.endsWith(".d.ts")) continue;
    for (const specifier of staticImportsOf(file)) {
      if (specifier.startsWith(".")) {
        const next = resolveRelative(file, specifier, platform);
        if (next) queue.push(next);
      } else {
        const parts = specifier.split("/");
        packages.add(specifier.startsWith("@") ? parts.slice(0, 2).join("/") : parts[0]!);
      }
    }
  }
  return {
    files: new Set([...seen].map((file) => NodePath.relative(WORKSPACE_ROOT, file))),
    packages,
  };
}

describe("useDetailRoutePreload", () => {
  afterEach(() => {
    resetDetailRoutePreloadsForTests();
  });

  it("schedules each detail group at most once in idle time and swallows load failures", () => {
    const queued: Array<() => void> = [];
    const requestIdle = (run: () => void) => {
      queued.push(run);
    };
    const preload = vi.fn().mockImplementationOnce(() => {
      throw new Error("simulated module load failure");
    });

    scheduleDetailRouteGroupPreload("thread", requestIdle, preload);
    scheduleDetailRouteGroupPreload("thread", requestIdle, preload);
    expect(queued).toHaveLength(1);

    expect(() => queued[0]!()).not.toThrow();
    expect(preload).toHaveBeenCalledTimes(1);
    expect(preload).toHaveBeenCalledWith("thread");

    // Subsequent calls remain deduplicated once attempted.
    scheduleDetailRouteGroupPreload("thread", requestIdle, preload);
    expect(queued).toHaveLength(1);
  });

  it("no-ops cleanly when requestIdleCallback is unavailable", () => {
    const preload = vi.fn();
    scheduleDetailRouteGroupPreload("goat-bot", null, preload);
    expect(preload).not.toHaveBeenCalled();
  });

  it("never pulls react-native-webview, expo-video, or lazy native packages/files into idle detail preloads on iOS or Android", () => {
    const entries = [
      "apps/mobile/src/features/review/ReviewSheet.tsx",
      "apps/mobile/src/features/terminal/ThreadTerminalRouteScreen.tsx",
      "apps/mobile/src/features/notes/NotesRouteScreen.tsx",
    ];
    for (const platform of ["ios", "android"] as const) {
      const graph = collectTransitiveGraph(entries, platform);
      expect(FORBIDDEN_IDLE_PACKAGES.filter((pkg) => graph.packages.has(pkg)), platform).toEqual([]);
      expect(FORBIDDEN_IDLE_FILES.filter((file) => graph.files.has(file)), platform).toEqual([]);
    }
  });
});
