import { execFileSync, spawnSync } from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

// goat-pen-rs is linked through files that only a native iOS or Android build reads together; these checks keep them
// consistent with each other, with the JS that looks the modules up, and with Expo module creation.
const MODULE_DIR = import.meta.dirname;
const MOBILE_ROOT = NodePath.resolve(MODULE_DIR, "../..");
const KOTLIN_DIR = NodePath.join(MODULE_DIR, "android/src/main/java/expo/modules/goatpenrs");

const read = (...parts: Array<string>) => NodeFS.readFileSync(NodePath.join(...parts), "utf8");
const config = JSON.parse(read(MODULE_DIR, "expo-module.config.json")) as {
  apple: { modules: Array<string>; podspecPath: string };
  android: { modules: Array<string> };
};
const swiftSources = NodeFS.readdirSync(NodePath.join(MODULE_DIR, "ios"))
  .filter((name) => name.endsWith(".swift"))
  .map((name) => read(MODULE_DIR, "ios", name));
const kotlinSource = (name: string) => read(KOTLIN_DIR, name + ".kt");

/** The body of every "OnCreate {" block (brace matched). */
function onCreateBodies(source: string): Array<string> {
  const bodies: Array<string> = [];
  for (const match of source.matchAll(/\bOnCreate\s*\{/g)) {
    let depth = 1;
    let index = match.index + match[0].length;
    const start = index;
    while (depth > 0 && index < source.length) {
      if (source[index] === "{") depth += 1;
      else if (source[index] === "}") depth -= 1;
      index += 1;
    }
    bodies.push(source.slice(start, index - 1));
  }
  return bodies;
}

const RUST_ENTRY =
  /\b(GoatClientCoreSockets|ClientCoreEngine|ConversationCache|GoatConversationCacheHost|CardIndexes|FeedReducerHandle|RowProjectorHandle|GoatFeedReducerBridge|penDirectHintCacheOpen|GoatPenRustHintProvider)\s*\(|\bdefault(Engine|ConversationCache)Config\s*\(/;

const scratch: Array<string> = [];
afterEach(() => {
  for (const dir of scratch.splice(0)) NodeFS.rmSync(dir, { recursive: true, force: true });
});

/** A copy of the module's podspec and artifact check in an empty folder: a checkout or build machine with no artifacts. */
function moduleWithoutArtifacts(): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-pen-rs-podspec-"));
  scratch.push(dir);
  NodeFS.copyFileSync(NodePath.join(MODULE_DIR, config.apple.podspecPath), NodePath.join(dir, config.apple.podspecPath));
  NodeFS.mkdirSync(NodePath.join(dir, "scripts"));
  NodeFS.copyFileSync(NodePath.join(MODULE_DIR, "scripts/check-ios-artifacts.sh"), NodePath.join(dir, "scripts/check-ios-artifacts.sh"));
  return dir;
}

// Evaluates a podspec the way CocoaPods does (the file's value is the Pod::Spec it builds), with a stub that records
// every attribute, and prints them as JSON.
const PODSPEC_EVAL = [
  "require 'json'",
  "module Pod",
  "  class Spec",
  "    attr_reader :attributes",
  "    def initialize",
  "      @attributes = {}",
  "      yield self",
  "    end",
  "    def method_missing(name, *args)",
  "      @attributes[name.to_s.chomp('=')] = args.length == 1 ? args[0] : args",
  "    end",
  "    def respond_to_missing?(*_args)",
  "      true",
  "    end",
  "  end",
  "end",
  "path = ARGV.fetch(0)",
  "Dir.chdir(File.dirname(path))",
  "puts JSON.generate(eval(File.read(path), binding, path).attributes)",
].join("\n");

function autolinkedAndroidProject(packageName: string): string | undefined {
  const output = execFileSync(NodePath.join(MOBILE_ROOT, "node_modules/.bin/expo-modules-autolinking"), ["resolve", "--platform", "android", "--json"], {
    cwd: MOBILE_ROOT,
    encoding: "utf8",
  });
  const resolved = JSON.parse(output) as { modules: Array<{ packageName: string; projects?: Array<{ name: string }> }> };
  return resolved.modules.find((module) => module.packageName === packageName)?.projects?.[0]?.name;
}

describe("goat-pen-rs linking", () => {
  it("registers module classes that exist, under the names JS looks up", () => {
    expect(config.apple.modules).toEqual(["GoatPenRsModule", "GoatConversationCacheModule"]);
    for (const name of config.apple.modules) {
      expect(swiftSources.some((source) => new RegExp("public final class " + name + ": Module\\b").test(source)), name).toBe(true);
    }
    expect(config.android.modules).toEqual(["expo.modules.goatpenrs.GoatPenRsModule", "expo.modules.goatpenrs.GoatConversationCacheModule"]);
    for (const qualified of config.android.modules) {
      const name = qualified.split(".").pop()!;
      expect(kotlinSource(name)).toMatch(new RegExp("^class " + name + " : Module\\(\\)", "m"));
    }
    // The JS lookups for the launch claim and conversation cache persistence.
    expect(read(MOBILE_ROOT, "src/App.tsx")).toContain('requireOptionalNativeModule<PenDirectHintNative>("GoatPenRs")');
    expect(read(MOBILE_ROOT, "src/connection/conversation-cache.ts")).toContain('const NATIVE_MODULE = "GoatConversationCache";');
    for (const name of ["GoatPenRs", "GoatConversationCache"]) {
      expect(swiftSources.join("\n")).toContain('Name("' + name + '")');
      expect(read(KOTLIN_DIR, name === "GoatPenRs" ? "GoatPenRsModule.kt" : "GoatConversationCacheModule.kt")).toContain('Name("' + name + '")');
    }
  });

  it("depends on the pods and the Gradle project that provide NativeFrameSink and NativeSuspension", () => {
    const podspec = read(MODULE_DIR, config.apple.podspecPath);
    const podName = (file: string) => /s\.name\s*=\s*'([^']+)'/.exec(read(file))?.[1];
    expect(podspec).not.toContain("GoatPenNative");
    expect(swiftSources.join("\n")).not.toContain("GoatPenNative");
    expect(podspec).toContain(
      "s.dependency '" + podName(NodePath.join(MODULE_DIR, "../goat-native-controls/ios/GoatNativeControls.podspec")) + "'",
    );
    expect(podspec).toContain(
      "s.dependency '" + podName(NodePath.join(MODULE_DIR, "../goat-thread-feed/GoatThreadFeedNative.podspec")) + "'",
    );
    // The pod may not ask for a newer iOS than the app's deployment target.
    const appTarget = /deploymentTarget:\s*"([\d.]+)"/.exec(read(MOBILE_ROOT, "app.config.ts"))?.[1];
    expect(podspec).toContain(":ios => '" + appTarget + "'");

    const controlsProject = autolinkedAndroidProject("goat-native-controls");
    expect(controlsProject).toBeDefined();
    const gradle = read(MODULE_DIR, "android/build.gradle");
    expect(gradle).toContain("implementation project(':" + controlsProject + "')");
    expect(gradle).not.toContain("goat-mobile-pen-native");
    for (const file of NodeFS.readdirSync(KOTLIN_DIR).filter((name) => name.endsWith(".kt"))) {
      expect(read(KOTLIN_DIR, file)).not.toContain("import expo.modules.goatpen.");
    }

    const threadFeedProject = autolinkedAndroidProject("@goat/mobile-thread-feed-native");
    expect(threadFeedProject).toBeDefined();
    expect(read(MODULE_DIR, "android/build.gradle")).toContain("implementation project(':" + threadFeedProject + "')");
  });

  // CocoaPods, and so every podspec evaluation, exists only on macOS.
  it.runIf(process.platform === "darwin")(
    "evaluates its podspec without the artifacts: autolinking reads it even for builds that leave the module out",
    () => {
      // expo-widgets' use_expo_modules_widgets! (the widget extension's Podfile target) resolves every module with no
      // exclude and builds a Package, which evaluates the podspec, before it narrows the target to expo-widgets' own pods.
      const dir = moduleWithoutArtifacts();
      const script = NodePath.join(dir, "eval.rb");
      NodeFS.writeFileSync(script, PODSPEC_EVAL);
      const result = spawnSync("ruby", [script, NodePath.join(dir, config.apple.podspecPath)], { encoding: "utf8" });
      expect(result.stderr).toBe("");
      expect(result.status).toBe(0);
      const spec = JSON.parse(result.stdout) as Record<string, unknown>;
      expect(spec.name).toBe("GoatPenRs");
      expect(spec.vendored_frameworks).toBe("ios/Vendor/GoatClientCoreFFI.xcframework");
      expect(spec.script_phase).toEqual({
        name: "Check goat-pen-rs artifacts",
        script: '"${PODS_TARGET_SRCROOT}/scripts/check-ios-artifacts.sh" "${PODS_TARGET_SRCROOT}"',
        execution_position: "before_compile",
      });
    },
  );

  it("fails an Xcode build that compiles the pod without its artifacts, and passes one that has them", () => {
    const dir = moduleWithoutArtifacts();
    // A fresh environment: nothing of the parent shell reaches the script.
    const check = () =>
      spawnSync("/bin/sh", [NodePath.join(dir, "scripts/check-ios-artifacts.sh"), dir], {
        encoding: "utf8",
        env: { NODE_ENV: "test", PATH: "/usr/bin:/bin" },
      });
    const missing = check();
    expect(missing.status).toBe(1);
    expect(missing.stderr).toContain(
      "error: goat-pen-rs: missing ios/Vendor/GoatClientCoreFFI.xcframework/Info.plist ios/Vendor/GoatClientCore.swift.",
    );
    NodeFS.mkdirSync(NodePath.join(dir, "ios/Vendor/GoatClientCoreFFI.xcframework"), { recursive: true });
    NodeFS.writeFileSync(NodePath.join(dir, "ios/Vendor/GoatClientCoreFFI.xcframework/Info.plist"), "<plist/>\n");
    NodeFS.writeFileSync(NodePath.join(dir, "ios/Vendor/GoatClientCore.swift"), "// bindings\n");
    expect(check().status).toBe(0);
  });

  it("uses the same serial queue and fences both kinds of cached state before durable cleanup", () => {
    for (const source of [read(MODULE_DIR, "ios/GoatPenRsModule.swift"), kotlinSource("GoatPenRsModule")]) {
      expect(source).toContain('Function("claimDirectHints")');
      expect(source).toMatch(/forgetDirectAddrs\([^]*?forgetNodeRelayWinner\(/);
      for (const name of ["Ready", "Forget", "ForgetStoredBefore", "Clear", "NetworkChanged"]) {
        const body = source.split('AsyncFunction("directHints' + name + '")')[1]?.split(/\b(?:Async)?Function\("/)[0] ?? "";
        expect(body).toContain(".runOnQueue(GoatPenRustHintProvider.queue)");
        expect(body).not.toContain("ensureTransport");
        if (name.startsWith("Forget")) {
          const batch = name === "Forget" ? "forgetNodes" : "forgetNodesStoredBefore";
          expect(body).toMatch(/nodeIds: (?:\[String\]|List<String>)/);
          expect(body).toMatch(/for nodeId in nodeIds \{ self\.fenceDirectHints\(nodeId\) \}|nodeIds\.forEach\(::fenceDirectHints\)/);
          expect(body.indexOf(`claimed().cache.${batch}(`)).toBeGreaterThan(body.indexOf("fenceDirectHints"));
          expect(body.match(/claimed\(\)\.cache\.forget/g)).toHaveLength(1);
        }
        if (name === "Clear") expect(body).toMatch(/clearDirectAddrs\(\)[^]*?forgetRelayWinners\(\)[^]*?claimed\(\)\.clear/);
      }
    }
  });

  it("runs no Rust code at module creation and builds no engine, cache or config there", () => {
    const sources = [
      ...swiftSources.filter((source) => /: Module\b/.test(source)),
      kotlinSource("GoatPenRsModule"),
      kotlinSource("GoatConversationCacheModule"),
    ];
    expect(sources).toHaveLength(4);
    for (const source of sources) {
      for (const body of onCreateBodies(source)) expect(body).not.toMatch(RUST_ENTRY);
      // A stored property initialized from Rust would run when Expo creates the module (members sit at two spaces).
      for (const line of source.split("\n")) {
        if (/^ {2}(private |public |internal |lazy )*(let|var|val)\s+\w+[^=]*=/.test(line)) expect(line).not.toMatch(RUST_ENTRY);
      }
    }
  });

  it("holds Expo module references weakly in upload progress callbacks and keeps GoatPenHttpMediaHost Expo-free", () => {
    const httpMediaKt = kotlinSource("GoatPenRsHttpMedia");
    expect(httpMediaKt).not.toContain("module.sendEvent(");
    expect(httpMediaKt.match(/GoatPenHttpUploadProgress\.weak\(/g)).toHaveLength(2);

    const hostKt = read(
      MOBILE_ROOT,
      "../../native/android/libs/goat-pen-core/src/main/ffi-java/expo/modules/goatpenrs/core/GoatPenHttpMediaHost.kt",
    );
    expect(hostKt).toContain("import java.lang.ref.WeakReference");
    expect(hostKt).toContain("WeakReference(target)");
    expect(hostKt).not.toContain("expo.modules.kotlin");

    const httpMediaSwift = read(MODULE_DIR, "ios/GoatPenRs+HttpMedia.swift");
    expect(httpMediaSwift.match(/\[weak self\]/g)).toHaveLength(2);
  });
});
