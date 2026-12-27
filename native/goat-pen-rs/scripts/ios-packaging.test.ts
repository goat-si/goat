import assert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, it } from "node:test";

// How the Rust core reaches the iOS app, so that App Store Connect finds a dSYM for every binary of the archive.

const REPO_ROOT = NodePath.resolve(import.meta.dirname, "../../..");
const BUILD = NodeFS.readFileSync(NodePath.join(import.meta.dirname, "build-goat-pen-rs.sh"), "utf8");
const SYNC = NodePath.join(REPO_ROOT, "apps/mobile-ios/scripts/sync-goat-client-core.sh");
const CHECK_ARCHIVE = NodePath.join(REPO_ROOT, "apps/mobile-ios/scripts/check-archive-symbols.sh");
const SCRATCH = NodePath.join(NodeOS.homedir(), ".cache/goat2/scratch");
const onMac = process.platform === "darwin"
  && NodeChildProcess.spawnSync("xcrun", ["--sdk", "macosx", "-f", "dsymutil"]).status === 0;

const scratch: Array<string> = [];
afterEach(() => {
  for (const dir of scratch.splice(0)) NodeFS.rmSync(dir, { recursive: true, force: true });
});

function tempDir(prefix: string): string {
  NodeFS.mkdirSync(SCRATCH, { recursive: true });
  const dir = NodeFS.mkdtempSync(NodePath.join(SCRATCH, prefix));
  scratch.push(dir);
  return dir;
}

function write(root: string, relative: string, content: string): void {
  const file = NodePath.join(root, relative);
  NodeFS.mkdirSync(NodePath.dirname(file), { recursive: true });
  NodeFS.writeFileSync(file, content);
}

function run(command: string, args: ReadonlyArray<string>, cwd = REPO_ROOT): { readonly status: number | null; readonly output: string } {
  const result = NodeChildProcess.spawnSync(command, args, { cwd, encoding: "utf8" });
  return { status: result.status, output: result.stdout + result.stderr };
}

function must(command: string, args: ReadonlyArray<string>, cwd: string): void {
  const result = run(command, args, cwd);
  assert.equal(result.status, 0, command + " " + args.join(" ") + "\n" + result.output);
}

/** The body of a shell function in build-goat-pen-rs.sh. */
function shellFunction(name: string): string {
  const body = new RegExp("^" + name + "\\(\\) \\{\\n([\\s\\S]*?)^\\}", "m").exec(BUILD)?.[1];
  assert.ok(body !== undefined, "no function " + name);
  return body;
}

describe("the Rust core in the iOS app", () => {
  it("makes one xcframework of the iOS and macOS slices, as ios --with-macos does", { skip: !onMac }, () => {
    const root = tempDir("goat-pen-rs-slices-");
    write(root, "one.c", "int one(void) { return 1; }\n");
    write(root, "Headers/GoatClientCoreFFI/GoatClientCoreFFI.h", "int one(void);\n");
    write(root, "Headers/GoatClientCoreFFI/module.modulemap", 'module GoatClientCoreFFI { header "GoatClientCoreFFI.h" }\n');
    const slices = [["macosx", "arm64-apple-macos15.0"], ["iphoneos", "arm64-apple-ios18.0"]] as const;
    const args = slices.flatMap(([sdk, target]) => {
      const dir = NodePath.join(root, sdk);
      NodeFS.mkdirSync(dir);
      must("xcrun", ["--sdk", sdk, "clang", "-target", target, "-c", "one.c", "-o", sdk + "/one.o"], root);
      must("xcrun", ["libtool", "-static", "-o", sdk + "/libGoatClientCoreFFI.a", sdk + "/one.o"], root);
      return ["-library", sdk + "/libGoatClientCoreFFI.a", "-headers", "Headers"];
    });
    must("xcodebuild", ["-create-xcframework", ...args, "-output", "out/GoatClientCoreFFI.xcframework"], root);
    write(root, "out/GoatClientCore.swift", "// bindings\n");
    const synced = run("bash", [SYNC, "--source", NodePath.join(root, "out"), "--dest", NodePath.join(root, "Vendor")]);
    assert.match(synced.output, /synced 2 slice\(s\)/);
  });

  it("packages the iOS slices as static libraries, which leave no binary of their own in the app", () => {
    const ios = shellFunction("build_ios");
    assert.equal(ios.match(/-library "\$work\/ios\/(device|simulator)\/lib\/libGoatClientCoreFFI\.a" -headers /g)?.length, 2);
    // xcodebuild refuses an xcframework with libraries and frameworks, so the macOS slice is a library as well.
    assert.equal(BUILD.match(/-library "\$work\/macos\/slice\/lib\/libGoatClientCoreFFI\.a" -headers /g)?.length, 2);
    assert.doesNotMatch(BUILD, /-framework "\$work/);
    // A module map at the top of Headers would collide with GhosttyKit's in Xcode's shared include folder.
    assert.match(shellFunction("library"), /"\$lib\/Headers\/GoatClientCoreFFI\/module\.modulemap"/);
  });

  it("builds every Apple slice with line tables, checks that they reach a dSYM, and leaves Android as it was", () => {
    assert.match(BUILD, /^apple_line_tables="CARGO_PROFILE_RELEASE_MOBILE_DEBUG=line-tables-only"$/m);
    for (const name of ["build_ios", "build_macos_slice", "check_host"]) {
      assert.match(shellFunction(name), /mobile_cargo staticlib "\$apple_line_tables"/, name);
    }
    assert.equal(shellFunction("build_ios").match(/^ {2}verify_line_tables /gm)?.length, 2);
    assert.match(shellFunction("check_host"), /verify_line_tables /);
    assert.doesNotMatch(shellFunction("build_android"), /line_tables|_DEBUG=/);
  });

  it("syncs library slices into the app and refuses the framework slices of an older build", () => {
    // The folder's own name must not count as a slice.
    const root = NodePath.join(tempDir("goat-pen-rs-sync-"), "ios-lane");
    const source = NodePath.join(root, "Vendor");
    const dest = NodePath.join(root, "app/Vendor");
    NodeFS.mkdirSync(NodePath.dirname(dest), { recursive: true });
    write(source, "GoatClientCore.swift", "// bindings\n");
    const xcframework = "GoatClientCoreFFI.xcframework/";
    write(source, xcframework + "Info.plist", "<plist/>\n");
    const sync = (...args: ReadonlyArray<string>) => run("bash", [SYNC, "--source", source, "--dest", dest, ...args]);
    assert.match(sync().output, /has no GoatClientCoreFFI slices/);

    write(source, xcframework + "ios-arm64/libGoatClientCoreFFI.a", "!<arch>\n");
    write(source, xcframework + "macos-arm64/libGoatClientCoreFFI.a", "!<arch>\n");
    const synced = sync();
    assert.equal(synced.status, 0, synced.output);
    assert.match(synced.output, /synced 2 slice\(s\)/);
    assert.equal(sync("--check").status, 0);

    write(source, xcframework + "ios-arm64-simulator/GoatClientCoreFFI.framework/GoatClientCoreFFI", "!<arch>\n");
    const refused = sync();
    assert.equal(refused.status, 1);
    assert.match(refused.output, /framework slices of an older build/);
    assert.equal(NodeFS.existsSync(NodePath.join(dest, xcframework, "ios-arm64-simulator")), false);
  });

  it("checks an archive for a dSYM of every binary, for the Rust core and for its lines", { skip: !onMac }, () => {
    const root = tempDir("goat-pen-rs-archive-");
    const archive = NodePath.join(root, "App.xcarchive");
    const app = "App.xcarchive/Products/Applications/App.app";
    const symbols = "App.xcarchive/dSYMs/App.app.dSYM";
    const check = () => run("bash", [CHECK_ARCHIVE, archive]);
    write(root, app + "/Info.plist", '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleExecutable</key><string>App</string></dict></plist>\n');
    write(root, "crates/goat2-client-ffi/src/lib.c", "__attribute__((noinline)) int uniffi_goat2_client_ffi_call(int x) { volatile int y = x; return y; }\n");
    write(root, "main.c", "int uniffi_goat2_client_ffi_call(int);\nint main(void) { return uniffi_goat2_client_ffi_call(0); }\n");
    write(root, "bare.c", "int main(void) { return 0; }\n");
    const link = (lines: boolean, ...objects: ReadonlyArray<string>) => {
      NodeFS.rmSync(NodePath.join(root, symbols), { recursive: true, force: true });
      must("xcrun", ["clang", "-c", lines ? "-gline-tables-only" : "-g0", "crates/goat2-client-ffi/src/lib.c", "-o", "lib.o"], root);
      must("xcrun", ["clang", ...objects, "-o", app + "/App"], root);
      must("xcrun", ["dsymutil", app + "/App", "-o", symbols], root);
    };

    link(true, "main.c", "lib.o");
    assert.deepEqual(check(), { status: 0, output: "check-archive-symbols: ok (1 binaries, each with its dSYM)\n" });

    link(false, "main.c", "lib.o");
    const namesOnly = check();
    assert.equal(namesOnly.status, 0, namesOnly.output);
    assert.match(namesOnly.output, /warning: App's dSYM names Rust functions but no lines/);

    // What Build 31 uploaded: the placeholder of a static framework.
    must("xcrun", ["clang", "-dynamiclib", "-x", "c", "/dev/null", "-o", "stub"], root);
    const other = app + "/Frameworks/Other.framework/Other";
    NodeFS.mkdirSync(NodePath.dirname(NodePath.join(root, other)), { recursive: true });
    NodeFS.copyFileSync(NodePath.join(root, "stub"), NodePath.join(root, other));
    // A binary without the executable bit is checked too.
    NodeFS.chmodSync(NodePath.join(root, other), 0o644);
    const withoutSymbols = check();
    assert.equal(withoutSymbols.status, 1);
    assert.match(withoutSymbols.output, /no dSYM: Frameworks\/Other\.framework\/Other \(/);
    NodeFS.renameSync(NodePath.join(root, app, "Frameworks/Other.framework"), NodePath.join(root, app, "Frameworks/GoatClientCoreFFI.framework"));
    assert.match(check().output, /GoatClientCoreFFI\.framework is embedded/);
    NodeFS.rmSync(NodePath.join(root, app, "Frameworks"), { recursive: true });

    link(true, "bare.c");
    const withoutCore = check();
    assert.equal(withoutCore.status, 1);
    assert.match(withoutCore.output, /linked without the Rust core/);
  });
});
