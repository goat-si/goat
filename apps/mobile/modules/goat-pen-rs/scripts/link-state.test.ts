import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

interface State {
  readonly ready: boolean;
  readonly problems: ReadonlyArray<string>;
}
interface Decision {
  readonly link: boolean;
  readonly mode: string;
  readonly message: string;
}
interface LinkState {
  readonly FINGERPRINT_CRATES: ReadonlyArray<string>;
  readonly artifactState: (platform: string, options: Record<string, unknown>) => State;
  readonly decideLink: (platform: string, options: Record<string, unknown>) => Decision;
  readonly fingerprintInputs: (repoRoot?: string) => ReadonlyArray<string>;
  readonly linkMode: (env: Record<string, string>) => string;
  readonly sourceFingerprint: (repoRoot?: string) => string;
  readonly writeStamp: (platform: string, options: Record<string, unknown>) => string;
}

const require = NodeModule.createRequire(import.meta.url);
const linkState = require("./link-state.cjs") as LinkState;
const REPO_ROOT = NodePath.resolve(import.meta.dirname, "../../../../..");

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
    expect([...linkState.FINGERPRINT_CRATES].sort()).toEqual(workspacePathDependencies("crates/goat2-client-ffi"));
    const inputs = linkState.fingerprintInputs(REPO_ROOT);
    expect(inputs).toContain("crates/goat2-client-ffi/src/lib.rs");
    expect(inputs).toContain("crates/goat2-client-ffi/uniffi.toml");
    expect(inputs).toContain("Cargo.lock");
    expect(inputs).toContain("pen/internal/relays/dev.txt");
    expect(inputs).toContain("pen/internal/relays/release.txt");
    expect(inputs.some((file) => file.includes("/tests/"))).toBe(false);
  });

  it("changes the fingerprint with the library's sources and not with its tests", () => {
    const repo = tempDir("goat-pen-rs-repo-");
    write(repo, "Cargo.toml", "[workspace]\n");
    write(repo, "crates/goat2-client-ffi/Cargo.toml", "[package]\n");
    write(repo, "crates/goat2-client-ffi/src/lib.rs", "pub fn a() {}\n");
    write(repo, "crates/goat2-client-core/src/lib.rs", "pub fn b() {}\n");
    const before = linkState.sourceFingerprint(repo);
    write(repo, "crates/goat2-client-ffi/tests/contract.rs", "#[test] fn t() {}\n");
    expect(linkState.sourceFingerprint(repo)).toBe(before);
    write(repo, "crates/goat2-client-core/src/lib.rs", "pub fn b() { let _ = 1; }\n");
    expect(linkState.sourceFingerprint(repo)).not.toBe(before);
  });

  it("reads the link mode from GOAT_MOBILE_LINK_PEN_RS and GOAT_MOBILE_REQUIRE_PEN_RS", () => {
    expect(linkState.linkMode({})).toBe("auto");
    expect(linkState.linkMode({ GOAT_MOBILE_LINK_PEN_RS: "auto" })).toBe("auto");
    expect(linkState.linkMode({ GOAT_MOBILE_LINK_PEN_RS: "1" })).toBe("required");
    expect(linkState.linkMode({ GOAT_MOBILE_REQUIRE_PEN_RS: "1" })).toBe("required");
    expect(linkState.linkMode({ GOAT_MOBILE_LINK_PEN_RS: "0" })).toBe("off");
    expect(() => linkState.linkMode({ GOAT_MOBILE_LINK_PEN_RS: "0", GOAT_MOBILE_REQUIRE_PEN_RS: "1" })).toThrow(/contradict/);
    expect(() => linkState.linkMode({ GOAT_MOBILE_LINK_PEN_RS: "yes" })).toThrow(/auto, 1 or 0/);
    expect(() => linkState.linkMode({ GOAT_MOBILE_REQUIRE_PEN_RS: "true" })).toThrow(/1 or 0/);
  });

  it("counts iOS artifacts as ready only when every linked file is the one the build stamped", () => {
    const moduleDir = builtModule("ios");
    const state = (fingerprint = "sources-1") => linkState.artifactState("ios", { moduleDir, fingerprint });
    expect(state()).toEqual({ platform: "ios", ready: true, problems: [] });
    expect(state("sources-2").problems).toEqual(["stale: built from other Rust sources than this checkout"]);

    // generate-bindings.sh or check-host after the build rewrite generated/: the linked pair is not affected.
    write(moduleDir, "generated/GoatClientCore.swift", "// regenerated from newer sources\n");
    expect(state().ready).toBe(true);

    // A library or bindings replaced without the other is never ready (UniFFI would fail its checksum check).
    write(moduleDir, "ios/Vendor/GoatClientCore.swift", "// other bindings\n");
    expect(state().problems).toEqual(["changed since the build: ios/Vendor/GoatClientCore.swift"]);
    write(moduleDir, "ios/Vendor/GoatClientCore.swift", "// swift bindings\n");
    write(moduleDir, XCFRAMEWORK + "ios-arm64/GoatClientCoreFFI.framework/GoatClientCoreFFI", "!<arch>\nother");
    expect(state().problems).toEqual(["changed since the build: " + XCFRAMEWORK + "ios-arm64/GoatClientCoreFFI.framework/GoatClientCoreFFI"]);
    write(moduleDir, XCFRAMEWORK + "ios-arm64/GoatClientCoreFFI.framework/GoatClientCoreFFI", "!<arch>\nios-arm64");
    expect(state().ready).toBe(true);

    NodeFS.rmSync(NodePath.join(moduleDir, XCFRAMEWORK + "ios-arm64-simulator"), { recursive: true });
    expect(state().problems).toEqual([
      "missing 3 linked files (" + XCFRAMEWORK + "ios-arm64-simulator/GoatClientCoreFFI.framework/GoatClientCoreFFI, ...)",
    ]);
  });

  it("counts Android artifacts as ready only with a library for every ABI the build packages", () => {
    const moduleDir = builtModule("android", ["arm64-v8a", "x86_64"]);
    const state = (abis: ReadonlyArray<string>) => linkState.artifactState("android", { moduleDir, fingerprint: "sources-1", abis });
    expect(state(["arm64-v8a", "x86_64"]).ready).toBe(true);
    expect(state(["arm64-v8a"]).ready).toBe(true);
    expect(state(["armeabi-v7a", "arm64-v8a", "x86", "x86_64"]).problems).toEqual([
      "missing 2 linked files (android/src/main/jniLibs/armeabi-v7a/libgoat2_client_ffi.so, ...)",
    ]);
    write(moduleDir, "android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt", "// other bindings\n");
    expect(state(["arm64-v8a", "x86_64"]).problems).toEqual([
      "changed since the build: android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt",
    ]);
    write(moduleDir, "android/bindings/expo/modules/goatpenrs/core/goat_client_core.kt", "// kotlin bindings\n");
    NodeFS.rmSync(NodePath.join(moduleDir, "android/goat2_client_ffi.stamp.json"));
    expect(state(["arm64-v8a", "x86_64"]).problems).toEqual(["missing or unreadable android/goat2_client_ffi.stamp.json"]);
  });

  it("links when ready, leaves the module out in auto mode, fails in required mode and never links when off", () => {
    const ready = { ready: true, problems: [] };
    const missing = { ready: false, problems: ["missing ios/Vendor/GoatClientCoreFFI.xcframework"] };
    const decide = (env: Record<string, string>, state: State) => linkState.decideLink("ios", { env, state });

    expect(decide({}, ready)).toMatchObject({ link: true, mode: "auto" });
    expect(decide({ GOAT_MOBILE_REQUIRE_PEN_RS: "1" }, ready)).toMatchObject({ link: true, mode: "required" });
    expect(decide({ GOAT_MOBILE_LINK_PEN_RS: "0" }, ready)).toMatchObject({ link: false, mode: "off" });

    const skipped = decide({}, missing);
    expect(skipped).toMatchObject({ link: false, mode: "auto" });
    expect(skipped.message).toContain("apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh ios");
    expect(skipped.message).toContain("GOAT_MOBILE_REQUIRE_PEN_RS=1");

    expect(() => decide({ GOAT_MOBILE_REQUIRE_PEN_RS: "1" }, missing)).toThrow(
      /goat-pen-rs ios artifacts are not ready \(missing .*\)\. Build them with: apps\/mobile\/modules\/goat-pen-rs\/scripts\/build-goat-pen-rs\.sh ios/,
    );
    expect(() => decide({ GOAT_MOBILE_LINK_PEN_RS: "1" }, missing)).toThrow(/not ready/);
  });

  it("refuses to stamp a build whose linked files are missing", () => {
    const moduleDir = tempDir("goat-pen-rs-empty-");
    expect(() => linkState.writeStamp("ios", { moduleDir, fingerprint: "sources-1" })).toThrow(/cannot stamp: missing ios\/Vendor\/GoatClientCore\.swift/);
  });
});

describe("required mobile client core", () => {
  const strict = { GOAT_MOBILE_REQUIRE_CLIENT_CORE: "1" };
  it("rejects conflicting or invalid flags and preserves optional dev builds", () => {
    expect(linkState.linkMode(strict)).toBe("required");
    expect(linkState.linkMode({ GOAT_MOBILE_REQUIRE_CLIENT_CORE: "0" })).toBe("auto");
    expect(() => linkState.linkMode({ ...strict, GOAT_MOBILE_LINK_PEN_RS: "0" })).toThrow(/contradict/);
    expect(() => linkState.linkMode({ GOAT_MOBILE_REQUIRE_CLIENT_CORE: "true" })).toThrow(/CLIENT_CORE/);
    expect(linkState.fingerprintInputs()).toContain("packages/contracts-rs/dict/goat2-hostframe-v1.dict");
  });
  it.each(["ios", "android"] as const)("checks %s libraries and source fingerprint", (platform) => {
    const moduleDir = builtModule(platform);
    const options = { moduleDir, env: strict, abis: ["arm64-v8a", "x86_64"], fingerprint: "sources-1" };
    expect(linkState.decideLink(platform, options).link).toBe(true);
    expect(() => linkState.decideLink(platform, { ...options, fingerprint: "sources-2" })).toThrow(/fingerprint/);
    const file = platform === "ios" ? XCFRAMEWORK + "Info.plist" : "android/src/main/jniLibs/arm64-v8a/libgoat2_client_ffi.so";
    NodeFS.unlinkSync(NodePath.join(moduleDir, file));
    expect(() => linkState.decideLink(platform, options)).toThrow(file);
    expect(linkState.decideLink(platform, { ...options, env: {} }).link).toBe(false);
  });
});
