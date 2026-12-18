// @effect-diagnostics nodeBuiltinImport:off - reads real source files on disk.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

/**
 * Mobile Pen L3-A: the app runs Pen on Rust (GoatPenRs) only. No production source, reachable from app start or not,
 * loads the Go-linked @goat/mobile-pen-native package, looks up its native modules (GoatPen, GoatPenAppleSignIn) or
 * goes through a lazy Go bridge. Type-only imports and comments are allowed; L3-B deletes the package itself.
 * startupModuleGraph.test.ts proves the same for everything the app can load, deferred imports included.
 */
const MOBILE_ROOT = NodePath.resolve(__dirname, "..");
const GO_PACKAGE = String.raw`["'\`]@goat\/mobile-pen-native(?:\/[^"'\`]*)?["'\`]`;
const RUNTIME_GO_USE: ReadonlyArray<readonly [string, RegExp]> = [
  ["a value import or re-export of the Go package", new RegExp(String.raw`^\s*(?:import|export)\s+(?!type\b)[^;]*?\bfrom\s*` + GO_PACKAGE, "m")],
  ["a side-effect import of the Go package", new RegExp(String.raw`^\s*import\s*` + GO_PACKAGE, "m")],
  ["a dynamic import or require of the Go package", new RegExp(String.raw`\b(?:import|require)\s*\(\s*` + GO_PACKAGE)],
  ["a GoatPen native module lookup", /require(?:Optional)?NativeModule\s*(?:<[^>]*>)?\s*\(\s*["'`]GoatPen(?:AppleSignIn)?["'`]/],
  ["a lazy Go bridge", /["'`][./]*(?:native\/)?lazy\/penNative["'`]/],
];

function productionSources(dir: string, out: Array<string> = []): Array<string> {
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const path = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (["node_modules", "__tests__", "android", "ios", "go", "build"].includes(entry.name)) continue;
      productionSources(path, out);
    } else if (/\.[cm]?[jt]sx?$/.test(entry.name) && !/\.(?:test|spec)\.[cm]?[jt]sx?$/.test(entry.name) && !entry.name.endsWith(".d.ts")) {
      out.push(path);
    }
  }
  return out;
}

function goUses(source: string): ReadonlyArray<string> {
  return RUNTIME_GO_USE.filter(([, pattern]) => pattern.test(source)).map(([what]) => what);
}

describe("production sources without Go Pen", () => {
  const roots = [
    NodePath.join(MOBILE_ROOT, "src"),
    ...NodeFS.readdirSync(NodePath.join(MOBILE_ROOT, "modules"))
      .filter((name) => name !== "goat-pen")
      .map((name) => NodePath.join(MOBILE_ROOT, "modules", name)),
  ];
  const files = roots.flatMap((root) => productionSources(root));

  it("scans the real sources", () => {
    expect(files.length).toBeGreaterThan(1000);
    expect(files).toContain(NodePath.join(MOBILE_ROOT, "src/connection/penSocket.ts"));
    expect(files).toContain(NodePath.join(MOBILE_ROOT, "src/connection/penNativeTypes.ts"));
  });

  it("has no runtime use of the Go-linked package or its native modules", () => {
    const found = files.flatMap((file) =>
      goUses(NodeFS.readFileSync(file, "utf8")).map((what) => NodePath.relative(MOBILE_ROOT, file) + ": " + what),
    );
    expect(found).toEqual([]);
  });

  it("recognizes every runtime use and lets types and comments through", () => {
    for (const source of [
      'import { openSocket } from "@goat/mobile-pen-native";',
      'import Pen, { type FetchToSinkOptions } from "@goat/mobile-pen-native";',
      'export { openSocket } from "@goat/mobile-pen-native/socket";',
      'import "@goat/mobile-pen-native";',
      'const pen = await import("@goat/mobile-pen-native");',
      'const pen = require("@goat/mobile-pen-native");',
      'const native = requireNativeModule<NativePen>("GoatPen");',
      'const apple = requireOptionalNativeModule("GoatPenAppleSignIn");',
      'const { loadPenNative } = await import("../native/lazy/penNative");',
    ]) {
      expect(goUses(source), source).not.toEqual([]);
    }
    for (const source of [
      'import type { FetchToSinkOptions } from "@goat/mobile-pen-native";',
      'export type { PenNodeOptions } from "@goat/mobile-pen-native";',
      "// as the Go-linked @goat/mobile-pen-native package declared them",
      'const rust = requireOptionalNativeModule("GoatPenRs");',
      'const shell = requireOptionalNativeModule("GoatPenShell");',
    ]) {
      expect(goUses(source), source).toEqual([]);
    }
  });
});
