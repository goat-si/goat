// @effect-diagnostics nodeBuiltinImport:off - reads real source files on disk.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

/**
 * Mobile Pen L3-B: the Go Pen phone client is deleted. Its Expo module (apps/mobile/modules/goat-pen, package
 * @goat/mobile-pen-native, GoatPen.xcframework and goatpen.aar) and the gomobile bindings (pen/mobile) are gone, and no
 * file under apps/mobile names the package as a module, looks up its native modules (GoatPen, GoatPenAppleSignIn), goes
 * through a lazy Go bridge or ships Go sources. The Go phone oracle the Rust transport is checked against lives in
 * pen/internal/phoneoracle. startupModuleGraph.test.ts proves the same for everything the app can load, deferred
 * imports included.
 */
const MOBILE_ROOT = NodePath.resolve(__dirname, "..");
const WORKSPACE_ROOT = NodePath.resolve(MOBILE_ROOT, "../..");
/** The two guards name the package and the Go lookup on purpose: this file and the module graph walk. */
const GUARD_FILES = new Set(["src/pen-go-free.test.ts", "src/startupModuleGraph.test.ts"].map((file) => NodePath.join(MOBILE_ROOT, file)));
const GO_PACKAGE_NAME = "@goat/mobile-pen-native";
const GO_PACKAGE = String.raw`["'\`]@goat\/mobile-pen-native(?:\/[^"'\`]*)?["'\`]`;
const GO_USE: ReadonlyArray<readonly [string, RegExp]> = [
  ["the Go package as a module specifier", new RegExp(GO_PACKAGE)],
  ["a GoatPen native module lookup", /require(?:Optional)?NativeModule\s*(?:<[^>]*>)?\s*\(\s*["'`]GoatPen(?:AppleSignIn)?["'`]/],
  ["a lazy Go bridge", /["'`][./]*(?:native\/)?lazy\/penNative["'`]/],
];
/** Text files that can hold an import, a lookup, a build step or Go code. */
const SCANNED = /\.(?:[cm]?[jt]sx?|json|swift|kts?|gradle|podspec|rb|sh|pro|go|mod)$/;
/** Generated or installed trees: the prebuild projects at the app root, packages, build output and vendored binaries. */
const SKIPPED_DIRS = new Set(["node_modules", "build", ".expo", ".testflight", ".gradle", ".cxx", "Pods", "jniLibs", "bindings"]);

function appSources(dir: string, top: boolean, out: Array<string> = []): Array<string> {
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const path = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (SKIPPED_DIRS.has(entry.name) || entry.name.endsWith(".xcframework")) continue;
      if (top && (entry.name === "ios" || entry.name === "android")) continue;
      appSources(path, false, out);
    } else if (SCANNED.test(entry.name) && !GUARD_FILES.has(path)) {
      out.push(path);
    }
  }
  return out;
}

function goUses(source: string): ReadonlyArray<string> {
  return GO_USE.filter(([, pattern]) => pattern.test(source)).map(([what]) => what);
}

describe("Go Pen deleted from the phone (mobile Pen L3-B)", () => {
  const files = appSources(MOBILE_ROOT, true);

  it("has no Go module, no gomobile bindings and no dependency on the package", () => {
    expect(NodeFS.existsSync(NodePath.join(MOBILE_ROOT, "modules/goat-pen"))).toBe(false);
    expect(NodeFS.existsSync(NodePath.join(WORKSPACE_ROOT, "pen/mobile"))).toBe(false);
    // The Go phone oracle that replaced the bindings for the Rust interop checks stays.
    expect(NodeFS.existsSync(NodePath.join(WORKSPACE_ROOT, "pen/internal/phoneoracle/doc.go"))).toBe(true);
    const manifest = JSON.parse(NodeFS.readFileSync(NodePath.join(MOBILE_ROOT, "package.json"), "utf8")) as Record<string, unknown>;
    for (const field of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
      expect(Object.keys((manifest[field] ?? {}) as Record<string, string>), field).not.toContain(GO_PACKAGE_NAME);
    }
    expect(NodeFS.readFileSync(NodePath.join(WORKSPACE_ROOT, "pnpm-lock.yaml"), "utf8")).not.toContain(GO_PACKAGE_NAME);
  });

  it("scans the real sources, tests and native modules", () => {
    expect(files.length).toBeGreaterThan(2000);
    for (const file of [
      "src/connection/penSocket.ts",
      "src/connection/roaming.integration.test.ts",
      "modules/goat-pen-rs/ios/GoatPenRsModule.swift",
      "modules/goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/GoatPenShellModule.kt",
      "plugins/withGoatPenRs.cjs",
      "app.config.ts",
    ]) {
      expect(files, file).toContain(NodePath.join(MOBILE_ROOT, file));
    }
  });

  it("names the Go package nowhere, looks up no Go native module and has no lazy Go bridge", () => {
    const found = files.flatMap((file) =>
      goUses(NodeFS.readFileSync(file, "utf8")).map((what) => NodePath.relative(MOBILE_ROOT, file) + ": " + what),
    );
    expect(found).toEqual([]);
  });

  it("ships no Go sources", () => {
    const go = files.filter((file) => file.endsWith(".go") || NodePath.basename(file) === "go.mod");
    expect(go.map((file) => NodePath.relative(MOBILE_ROOT, file))).toEqual([]);
  });

  it("recognizes every form of use, type imports and test mocks included, and lets the Rust modules through", () => {
    for (const source of [
      'import { openSocket } from "@goat/mobile-pen-native";',
      'import type { FetchToSinkOptions } from "@goat/mobile-pen-native";',
      'export { openSocket } from "@goat/mobile-pen-native/socket";',
      'import "@goat/mobile-pen-native";',
      'const pen = await import("@goat/mobile-pen-native");',
      'const pen = require("@goat/mobile-pen-native");',
      'vi.mock("@goat/mobile-pen-native", () => ({}));',
      '"@goat/mobile-pen-native": "file:./modules/goat-pen",',
      'const native = requireNativeModule<NativePen>("GoatPen");',
      'const apple = requireOptionalNativeModule("GoatPenAppleSignIn");',
      'const { loadPenNative } = await import("../native/lazy/penNative");',
    ]) {
      expect(goUses(source), source).not.toEqual([]);
    }
    for (const source of [
      "// as the Go-linked @goat/mobile-pen-native package declared them",
      'const rust = requireOptionalNativeModule("GoatPenRs");',
      'const shell = requireOptionalNativeModule("GoatPenShell");',
    ]) {
      expect(goUses(source), source).toEqual([]);
    }
  });
});
