// @vitest-environment jsdom
// @effect-diagnostics nodeBuiltinImport:off - reads real mobile source files to guard SF Symbol coverage.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const mobileRoot = NodePath.resolve(__dirname, "../../..");
const requireFromMobile = NodeModule.createRequire(NodePath.join(mobileRoot, "package.json"));

// @tabler/icons-react-native CJS modules call Node require("react-native-svg") directly,
// which would otherwise pull Flow-typed react-native into Node. Stub the CJS cache entry
// before dynamically importing AppSymbol so real Tabler components render in jsdom.
const svgEntryPath = requireFromMobile.resolve("react-native-svg");
const mkSvgEl =
  (tag: string) =>
  (props: Record<string, unknown> & { children?: unknown }) =>
    createElement(
      tag,
      {
        "data-stroke-width": props.strokeWidth,
        "data-size": props.width ?? props.size,
        "data-color": props.stroke ?? props.color,
        "aria-label": props.accessibilityLabel,
        "data-testid": props.testID,
      },
      props.children as never,
    );
requireFromMobile.cache[svgEntryPath] = {
  id: svgEntryPath,
  filename: svgEntryPath,
  loaded: true,
  exports: {
    __esModule: true,
    default: mkSvgEl("svg"),
    Svg: mkSvgEl("svg"),
    Path: mkSvgEl("path"),
    Circle: mkSvgEl("circle"),
    Rect: mkSvgEl("rect"),
    Line: mkSvgEl("line"),
    Polyline: mkSvgEl("polyline"),
    Polygon: mkSvgEl("polygon"),
    G: mkSvgEl("g"),
    Defs: mkSvgEl("defs"),
    ClipPath: mkSvgEl("clipPath"),
    Ellipse: mkSvgEl("ellipse"),
  },
} as NodeJS.Module;

vi.mock("react-native", () => ({
  StyleSheet: {
    flatten: (style: unknown) =>
      Array.isArray(style)
        ? Object.assign({}, ...style.filter(Boolean))
        : (style as Record<string, unknown> | undefined),
  },
  View: (props: { children?: unknown; style?: unknown }) =>
    createElement("div", { "data-testid": "symbol-transform-wrapper" }, props.children as never),
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(component: T) => component,
}));

import type { AppSymbolName } from "./AppSymbol";
const { isAppSymbolName, SymbolView } = await import("./AppSymbol");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const babel: {
  parseSync: (code: string, options: Record<string, unknown>) => unknown;
  traverse: (ast: unknown, visitors: Record<string, (path: BabelPath) => void>) => void;
} = requireFromMobile("@babel/core");

interface BabelNode {
  readonly type?: string;
  readonly value?: unknown;
  readonly name?: { readonly name?: unknown } | string;
  readonly key?: { readonly name?: string; readonly value?: string };
  readonly expression?: BabelNode;
  readonly consequent?: BabelNode;
  readonly alternate?: BabelNode;
  readonly left?: BabelNode;
  readonly right?: BabelNode;
  readonly source?: { readonly value?: string };
  readonly loc?: { readonly start?: { readonly line?: number } };
}

interface BabelPath {
  readonly node: BabelNode;
  readonly parent: { readonly type?: string; readonly name?: { readonly name?: unknown } };
}

function loadValidSfSymbols(): Set<string> {
  const expoSymbolsPkg = NodePath.dirname(requireFromMobile.resolve("expo-symbols/package.json"));
  const requireFromExpoSymbols = NodeModule.createRequire(
    NodePath.join(expoSymbolsPkg, "package.json"),
  );
  const sfPkg = NodePath.dirname(requireFromExpoSymbols.resolve("sf-symbols-typescript/package.json"));
  const valid = new Set<string>();
  const walk = (dir: string) => {
    for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
      const fullPath = NodePath.join(dir, entry.name);
      if (entry.isDirectory()) walk(fullPath);
      else if (entry.name.endsWith(".d.ts")) {
        const content = NodeFS.readFileSync(fullPath, "utf8");
        for (const match of content.matchAll(/["']([a-z0-9][a-z0-9.]*)["']/g)) {
          if (match[1]) valid.add(match[1]);
        }
      }
    }
  };
  walk(sfPkg);
  return valid;
}

function collectStringLiterals(node: BabelNode | undefined, out: string[] = []): string[] {
  if (!node) return out;
  if (node.type === "StringLiteral" && typeof node.value === "string") {
    out.push(node.value);
  } else if (node.type === "ConditionalExpression") {
    collectStringLiterals(node.consequent, out);
    collectStringLiterals(node.alternate, out);
  } else if (node.type === "LogicalExpression") {
    collectStringLiterals(node.left, out);
    collectStringLiterals(node.right, out);
  } else if (
    node.type === "TSAsExpression" ||
    node.type === "TSSatisfiesExpression" ||
    node.type === "ParenthesizedExpression" ||
    node.type === "JSXExpressionContainer"
  ) {
    collectStringLiterals(node.expression, out);
  }
  return out;
}

const ICON_PROP_NAMES = new Set([
  "icon",
  "trailingIcon",
  "leadingIcon",
  "leftIcon",
  "rightIcon",
  "selectedIcon",
  "unselectedIcon",
  "image",
  "sfSymbol",
  "systemImage",
  "symbol",
  "symbolName",
  "sfSymbolName",
  "ios",
]);

describe("AppSymbol Android icon mapping", () => {
  it("maps every SF Symbol referenced across mobile source files on Android", () => {
    const validSfSymbols = loadValidSfSymbols();
    expect(validSfSymbols.size).toBeGreaterThan(5000);

    const srcRoot = NodePath.join(mobileRoot, "src");
    const files = NodeFS.readdirSync(srcRoot, { recursive: true })
      .map(String)
      .filter(
        (file) =>
          /\.tsx?$/.test(file) &&
          !/\.(test\.tsx?|d\.ts|generated\.ts)$/.test(file) &&
          !file.endsWith("AppSymbol.tsx") &&
          !file.endsWith("AppSymbol.ios.tsx"),
      )
      .map((file) => `src/${file.split(NodePath.sep).join("/")}`)
      .sort();

    const unmapped = new Map<string, string[]>();
    const recordUnmapped = (symbol: string, location: string) => {
      const existing = unmapped.get(symbol);
      if (existing) existing.push(location);
      else unmapped.set(symbol, [location]);
    };

    for (const file of files) {
      const absolute = NodePath.join(mobileRoot, file);
      const source = NodeFS.readFileSync(absolute, "utf8");
      const ast = babel.parseSync(source, {
        filename: absolute,
        cwd: mobileRoot,
        root: mobileRoot,
        caller: { name: "metro", bundler: "metro", platform: "android" },
      });

      babel.traverse(ast, {
        JSXAttribute: (path) => {
          const attrName =
            typeof path.node.name === "object" && path.node.name !== null
              ? String(path.node.name.name ?? "")
              : "";
          const elementName =
            typeof path.parent.name === "object" && path.parent.name !== null
              ? String(path.parent.name.name ?? "")
              : "";
          const isSymbolProp =
            ICON_PROP_NAMES.has(attrName) ||
            (attrName === "name" && (elementName === "SymbolView" || elementName === "AppSymbol"));
          if (!isSymbolProp) return;
          for (const candidate of collectStringLiterals(path.node.value as BabelNode | undefined)) {
            if (validSfSymbols.has(candidate) && !isAppSymbolName(candidate)) {
              recordUnmapped(
                candidate,
                `${file}:${path.node.loc?.start?.line ?? 0} <${elementName} ${attrName}="${candidate}">`,
              );
            }
          }
        },
        ObjectProperty: (path) => {
          const key = path.node.key?.name ?? path.node.key?.value ?? "";
          if (!ICON_PROP_NAMES.has(key)) return;
          for (const candidate of collectStringLiterals(path.node.value as BabelNode | undefined)) {
            if (validSfSymbols.has(candidate) && !isAppSymbolName(candidate)) {
              recordUnmapped(
                candidate,
                `${file}:${path.node.loc?.start?.line ?? 0} { ${key}: "${candidate}" }`,
              );
            }
          }
        },
      });
    }

    const report = Array.from(unmapped.entries())
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([symbol, locations]) => `${symbol} (${locations[0]})`);
    expect(report).toEqual([]);
  });

  it("uses subpath Tabler icon imports that all resolve cleanly", () => {
    const appSymbolPath = NodePath.join(mobileRoot, "src/components/ui/AppSymbol.tsx");
    const source = NodeFS.readFileSync(appSymbolPath, "utf8");
    const ast = babel.parseSync(source, {
      filename: appSymbolPath,
      cwd: mobileRoot,
      root: mobileRoot,
      caller: { name: "metro", bundler: "metro", platform: "android" },
    });
    const tablerImports: string[] = [];
    const rootTablerImports: string[] = [];
    babel.traverse(ast, {
      ImportDeclaration: (path) => {
        const spec = path.node.source?.value;
        if (spec === "@tabler/icons-react-native") {
          rootTablerImports.push(spec);
        } else if (spec?.startsWith("@tabler/icons-react-native/Icon")) {
          tablerImports.push(spec);
        }
      },
    });
    expect(rootTablerImports).toEqual([]);
    expect(tablerImports.length).toBeGreaterThan(100);
    for (const spec of tablerImports) {
      expect(() => requireFromMobile.resolve(spec)).not.toThrow();
    }
  });

  it("renders crisp 1.75px monochrome Tabler SVGs for Android SF symbols and material pairs", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    const sampleSymbols: ReadonlyArray<string> = [
      "power",
      "tablecells",
      "envelope.open",
      "envelope.badge",
      "arrow.up.arrow.down",
      "1.magnifyingglass",
      "plus.magnifyingglass",
      "minus.magnifyingglass",
      "doc.on.clipboard",
      "wrench.and.screwdriver",
      "character.cursor.ibeam",
      "document.on.document",
      "book",
      "bubble.left.and.text.bubble.right",
    ];

    for (const symbol of sampleSymbols) {
      expect(isAppSymbolName(symbol)).toBe(true);
    }

    await act(async () => {
      root.render(
        createElement(
          "div",
          null,
          createElement(SymbolView, {
            name: "power" as AppSymbolName,
            size: 18,
            tintColor: "#0d0d0d",
            testID: "sym-power",
          }),
          createElement(SymbolView, {
            name: { ios: "wrench", android: "build" },
            size: 16,
            tintColor: "#ececec",
            testID: "sym-pair",
          }),
          createElement(SymbolView, {
            name: "chevron.right",
            size: 16,
            style: { transform: [{ rotate: "90deg" }] },
            testID: "sym-rotated",
          }),
        ),
      );
    });

    const powerSvg = host.querySelector('[data-testid="sym-power"]');
    expect(powerSvg).not.toBeNull();
    expect(powerSvg?.getAttribute("data-stroke-width")).toBe("1.75");

    const pairSvg = host.querySelector('[data-testid="sym-pair"]');
    expect(pairSvg).not.toBeNull();
    expect(pairSvg?.getAttribute("data-stroke-width")).toBe("1.75");

    expect(host.querySelector('[data-testid="symbol-transform-wrapper"]')).not.toBeNull();

    act(() => root.unmount());
  });
});
