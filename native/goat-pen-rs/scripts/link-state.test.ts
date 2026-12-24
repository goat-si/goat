import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, it } from "node:test";

interface State {
  readonly ready: boolean;
  readonly problems: ReadonlyArray<string>;
}
interface LinkState {
  readonly FINGERPRINT_CRATES: ReadonlyArray<string>;
  readonly artifactState: (platform: string, options: Record<string, unknown>) => State;
  readonly fingerprintInputs: (repoRoot?: string) => ReadonlyArray<string>;
  readonly sourceFingerprint: (repoRoot?: string) => string;
  readonly writeStamp: (platform: string, options: Record<string, unknown>) => string;
}

const require = NodeModule.createRequire(import.meta.url);
const linkState = require("./link-state.cjs") as LinkState;
const REPO_ROOT = NodePath.resolve(import.meta.dirname, "../../..");

const scratch: Array<string> = [];
afterEach(() => {
  for (const dir of scratch.splice(0)) NodeFS.rmSync(dir, { recursive: true, force: true });
});

function tempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  scratch.push(dir);
  return dir;
}

function write(root: string, relative: string, content: string): void {
  const file = NodePath.join(root, relative);
  NodeFS.mkdirSync(NodePath.dirname(file), { recursive: true });
  NodeFS.writeFileSync(file, content);
}

const XCFRAMEWORK = "ios/Vendor/GoatClientCoreFFI.xcframework/";

/** A module folder as build-goat-pen-rs.sh leaves it: the iOS slices or Android libraries next to their bindings. */
function builtModule(platform: "ios" | "android", abis: ReadonlyArray<string> = ["arm64-v8a", "x86_64"]): string {
  const moduleDir = tempDir("goat-pen-rs-module-");
  write(moduleDir, "generated/GoatClientCore.swift", "// swift bindings\n");
  if (platform === "ios") {
    write(moduleDir, "ios/Vendor/GoatClientCore.swift", "// swift bindings\n");
    write(moduleDir, XCFRAMEWORK + "Info.plist", "<plist/>\n");
    for (const slice of ["ios-arm64", "ios-arm64-simulator"]) {
      const framework = XCFRAMEWORK + slice + "/GoatClientCoreFFI.framework/";
      write(moduleDir, framework + "GoatClientCoreFFI", "!<arch>\n" + slice);
      write(moduleDir, framework + "Headers/GoatClientCoreFFI.h", "// header\n");
      write(moduleDir, framework + "Modules/module.modulemap", "framework module GoatClientCoreFFI {}\n");
    }
  } else {
    write(moduleDir, "android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt", "// kotlin bindings\n");
    for (const abi of abis) write(moduleDir, "android/src/main/jniLibs/" + abi + "/libgoat2_client_ffi.so", "\x7fELF" + abi);
  }
  linkState.writeStamp(platform, { moduleDir, fingerprint: "sources-1", abis });
  return moduleDir;
}

/** Workspace path dependencies of a crate, from its manifest and the root [workspace.dependencies]. */
function workspacePathDependencies(crateDir: string): Array<string> {
  const root = NodeFS.readFileSync(NodePath.join(REPO_ROOT, "Cargo.toml"), "utf8");
  const workspacePaths = new Map<string, string>();
  for (const match of root.matchAll(/^([\w-]+)\s*=\s*\{[^}\n]*\bpath\s*=\s*"([^"]+)"/gm)) {
    workspacePaths.set(match[1]!, match[2]!);
  }
  const found = new Set<string>([crateDir]);
  const queue = [crateDir];
  while (queue.length > 0) {
    const crate = queue.shift()!;
    const manifest = NodeFS.readFileSync(NodePath.join(REPO_ROOT, crate, "Cargo.toml"), "utf8");
    // Normal and build dependencies reach the library; dev-dependencies do not.
    for (const section of manifest.split(/^\[/m)) {
      if (!/^(dependencies|build-dependencies|target\..*\.(dependencies|build-dependencies))\]/.test(section)) continue;
      for (const line of section.split("\n").slice(1)) {
        const name = /^([\w-]+)(?:\.workspace\s*=\s*true|\s*=\s*\{[^}]*\bworkspace\s*=\s*true)/.exec(line)?.[1];
        const local = /^[\w-]+\s*=\s*\{[^}]*\bpath\s*=\s*"([^"]+)"/.exec(line)?.[1];
        const dependency = local !== undefined
          ? NodePath.posix.normalize(NodePath.posix.join(crate, local))
          : name !== undefined ? workspacePaths.get(name) : undefined;
        if (dependency !== undefined && !found.has(dependency)) {
          found.add(dependency);
          queue.push(dependency);
        }
      }
    }
  }
  return [...found].sort();
}

describe("goat-pen-rs link state", () => {
  it("fingerprints every workspace crate the FFI library is built from", () => {
    assert.deepEqual([...linkState.FINGERPRINT_CRATES].sort(), workspacePathDependencies("crates/goat2-client-ffi"));
    const inputs = linkState.fingerprintInputs(REPO_ROOT);
    assert.ok(inputs.includes("crates/goat2-client-ffi/src/lib.rs"));
    assert.ok(inputs.includes("crates/goat2-client-ffi/uniffi.toml"));
    assert.ok(inputs.includes("Cargo.lock"));
    assert.ok(inputs.includes("pen/internal/relays/dev.txt"));
    assert.ok(inputs.includes("pen/internal/relays/release.txt"));
    assert.ok(inputs.includes("packages/contracts-rs/dict/goat2-hostframe-v1.dict"));
    assert.ok(inputs.includes("native/goat-pen-rs/scripts/build-goat-pen-rs.sh"));
    assert.equal(inputs.some((file) => file.includes("/tests/")), false);
  });

  it("changes the fingerprint with the library's sources and not with its tests", () => {
    const repo = tempDir("goat-pen-rs-repo-");
    write(repo, "Cargo.toml", "[workspace]\n");
    write(repo, "crates/goat2-client-ffi/Cargo.toml", "[package]\n");
    write(repo, "crates/goat2-client-ffi/src/lib.rs", "pub fn a() {}\n");
    write(repo, "crates/goat2-client-core/src/lib.rs", "pub fn b() {}\n");
    const before = linkState.sourceFingerprint(repo);
    write(repo, "crates/goat2-client-ffi/tests/contract.rs", "#[test] fn t() {}\n");
    assert.equal(linkState.sourceFingerprint(repo), before);
    write(repo, "crates/goat2-client-core/src/lib.rs", "pub fn b() { let _ = 1; }\n");
    assert.notEqual(linkState.sourceFingerprint(repo), before);
  });

  it("counts iOS artifacts as ready only when every linked file is the one the build stamped", () => {
    const moduleDir = builtModule("ios");
    const state = (fingerprint = "sources-1") => linkState.artifactState("ios", { moduleDir, fingerprint });
    assert.deepEqual(state(), { platform: "ios", ready: true, problems: [] });
    assert.deepEqual(state("sources-2").problems, ["stale: built from other Rust sources than this checkout"]);

    // generate-bindings.sh or check-host after the build rewrite generated/: the linked pair is not affected.
    write(moduleDir, "generated/GoatClientCore.swift", "// regenerated from newer sources\n");
    assert.equal(state().ready, true);

    // A library or bindings replaced without the other is never ready (UniFFI would fail its checksum check).
    write(moduleDir, "ios/Vendor/GoatClientCore.swift", "// other bindings\n");
    assert.deepEqual(state().problems, ["changed since the build: ios/Vendor/GoatClientCore.swift"]);
    write(moduleDir, "ios/Vendor/GoatClientCore.swift", "// swift bindings\n");
    write(moduleDir, XCFRAMEWORK + "ios-arm64/GoatClientCoreFFI.framework/GoatClientCoreFFI", "!<arch>\nother");
    assert.deepEqual(state().problems, ["changed since the build: " + XCFRAMEWORK + "ios-arm64/GoatClientCoreFFI.framework/GoatClientCoreFFI"]);
    write(moduleDir, XCFRAMEWORK + "ios-arm64/GoatClientCoreFFI.framework/GoatClientCoreFFI", "!<arch>\nios-arm64");
    assert.equal(state().ready, true);

    NodeFS.rmSync(NodePath.join(moduleDir, XCFRAMEWORK + "ios-arm64-simulator"), { recursive: true });
    assert.deepEqual(state().problems, [
      "missing 3 linked files (" + XCFRAMEWORK + "ios-arm64-simulator/GoatClientCoreFFI.framework/GoatClientCoreFFI, ...)",
    ]);
  });

  it("counts Android artifacts as ready only with a library for every ABI the build packages", () => {
    const moduleDir = builtModule("android", ["arm64-v8a", "x86_64"]);
    const state = (abis: ReadonlyArray<string>) => linkState.artifactState("android", { moduleDir, fingerprint: "sources-1", abis });
    assert.equal(state(["arm64-v8a", "x86_64"]).ready, true);
    assert.equal(state(["arm64-v8a"]).ready, true);
    assert.deepEqual(state(["armeabi-v7a", "arm64-v8a", "x86", "x86_64"]).problems, [
      "missing 2 linked files (android/src/main/jniLibs/armeabi-v7a/libgoat2_client_ffi.so, ...)",
    ]);
    write(moduleDir, "android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt", "// other bindings\n");
    assert.deepEqual(state(["arm64-v8a", "x86_64"]).problems, [
      "changed since the build: android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt",
    ]);
    write(moduleDir, "android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt", "// kotlin bindings\n");
    NodeFS.rmSync(NodePath.join(moduleDir, "android/goat2_client_ffi.stamp.json"));
    assert.deepEqual(state(["arm64-v8a", "x86_64"]).problems, ["missing or unreadable android/goat2_client_ffi.stamp.json"]);
  });

  it("refuses to stamp a build whose linked files are missing", () => {
    const moduleDir = tempDir("goat-pen-rs-empty-");
    assert.throws(() => linkState.writeStamp("ios", { moduleDir, fingerprint: "sources-1" }), /cannot stamp: missing ios\/Vendor\/GoatClientCore\.swift/);
  });
});
