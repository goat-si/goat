import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const { getConfig } = require("expo/config");
const { applyReleasePerfToAppBuildGradle, copyArtProfiles } = require("./withAndroidReleasePerf.cjs");

const MOBILE_ROOT = NodePath.resolve(import.meta.dirname, "..");

/** Java classes named by the JNIEXPORT Java_<package>_<Class>_<method> symbols in modules/ and shared native/android/libs/. */
function jniExportedClasses() {
  const roots = [
    NodePath.join(MOBILE_ROOT, "modules"),
    NodePath.resolve(MOBILE_ROOT, "../../native/android/libs"),
  ];
  const classes = new Set();
  for (const root of roots) {
    if (!NodeFS.existsSync(root)) continue;
    for (const file of NodeFS.readdirSync(root, { recursive: true })) {
      if (!/\.(c|cc|cpp)$/.test(file) || /(^|\/)(node_modules|build|\.cxx)\//.test(file)) continue;
      const source = NodeFS.readFileSync(NodePath.join(root, file), "utf8");
      for (const [, symbol] of source.matchAll(/\bJNIEXPORT\b[^;{(]*?\b(Java_\w+)\s*\(/g)) {
        // JNI mangling: "_" separates names, "_1" is a literal underscore, "__" starts an overload signature.
        const names = symbol.slice("Java_".length).split("__")[0].split(/_(?![0-9])/);
        classes.add(names.slice(0, -1).join(".").replaceAll("_1", "_"));
      }
    }
  }
  return [...classes].sort();
}

// The shape of Expo's prebuild template android/app/build.gradle (SDK 58), trimmed to the blocks the plugin edits.
const TEMPLATE_APP_BUILD_GRADLE = `apply plugin: "com.android.application"
apply plugin: "org.jetbrains.kotlin.android"
apply plugin: "com.facebook.react"

def enableMinifyInReleaseBuilds = (findProperty('android.enableMinifyInReleaseBuilds') ?: false).toBoolean()

android {
    ndkVersion rootProject.ext.ndkVersion
    compileSdk rootProject.ext.compileSdkVersion
    defaultConfig {
        minSdkVersion rootProject.ext.minSdkVersion
    }
    buildTypes {
        release {
            def enableShrinkResources = findProperty('android.enableShrinkResourcesInReleaseBuilds') ?: 'false'
            shrinkResources enableShrinkResources.toBoolean()
            minifyEnabled enableMinifyInReleaseBuilds
        }
    }
}

dependencies {
    implementation("com.facebook.react:react-android")
    if (hermesEnabled.toBoolean()) {
        implementation("com.facebook.react:hermes-android")
    }
}
`;

const TEMPLATE_GRADLE_PROPERTIES = `org.gradle.jvmargs=-Xmx2048m -XX:MaxMetaspaceSize=512m
android.useAndroidX=true
reactNativeArchitectures=armeabi-v7a,arm64-v8a,x86,x86_64
hermesEnabled=true
`;

const projectRoots = [];

afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

/** The body of the first block that starts at opener, by brace matching. */
function block(source, opener) {
  const start = source.indexOf(opener);
  expect(start, opener).toBeGreaterThanOrEqual(0);
  const open = source.indexOf("{", start);
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}" && --depth === 0) return source.slice(open + 1, index);
  }
  throw new Error("unbalanced " + opener);
}

function count(haystack, needle) {
  return haystack.split(needle).length - 1;
}

/** Runs the app's real Android build.gradle, gradle.properties and dangerous mods against a scratch project. */
async function runAndroidBuildMods({ profiles } = {}) {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "android-release-perf-"));
  projectRoots.push(projectRoot);
  const appRoot = NodePath.join(projectRoot, "android/app");
  NodeFS.mkdirSync(NodePath.join(appRoot, "src/main"), { recursive: true });
  NodeFS.writeFileSync(NodePath.join(appRoot, "build.gradle"), TEMPLATE_APP_BUILD_GRADLE);
  NodeFS.writeFileSync(NodePath.join(appRoot, "proguard-rules.pro"), "# Add project specific ProGuard rules here.\n");
  NodeFS.writeFileSync(NodePath.join(projectRoot, "android/gradle.properties"), TEMPLATE_GRADLE_PROPERTIES);
  if (profiles) {
    NodeFS.mkdirSync(NodePath.join(projectRoot, "android-profiles"));
    for (const [name, text] of Object.entries(profiles)) {
      NodeFS.writeFileSync(NodePath.join(projectRoot, "android-profiles", name), text);
    }
  }

  const { exp } = getConfig(MOBILE_ROOT, { isModdedConfig: true });
  const androidMods = exp.mods?.android ?? {};
  const selectedMods = {};
  for (const key of ["appBuildGradle", "gradleProperties", "dangerous"]) {
    if (androidMods[key]) selectedMods[key] = androidMods[key];
  }
  await compileModsAsync({ ...exp, mods: { android: selectedMods } }, { projectRoot, platforms: ["android"] });

  const read = (relative) => {
    const file = NodePath.join(projectRoot, relative);
    return NodeFS.existsSync(file) ? NodeFS.readFileSync(file, "utf8") : undefined;
  };
  return {
    appBuildGradle: read("android/app/build.gradle"),
    proguardRules: read("android/app/proguard-rules.pro"),
    gradleProperties: read("android/gradle.properties"),
    baselineProfile: read("android/app/src/main/baseline-prof.txt"),
    startupProfile: read("android/app/src/main/baselineProfiles/startup-prof.txt"),
  };
}

describe("Android release performance plugin", () => {
  it("adds androidx.profileinstaller to the app dependencies once", () => {
    const once = applyReleasePerfToAppBuildGradle(TEMPLATE_APP_BUILD_GRADLE);
    const dependencies = block(once, "\ndependencies {");
    expect(dependencies).toContain('implementation("androidx.profileinstaller:profileinstaller:1.4.1")');
    expect(dependencies).toContain('implementation("com.facebook.react:react-android")');

    const twice = applyReleasePerfToAppBuildGradle(once);
    expect(twice).toBe(once);
    expect(count(twice, "androidx.profileinstaller:profileinstaller")).toBe(1);
  });

  it("splits direct release APKs per ABI and keeps bundles, debug, EAS and -PuniversalBundle builds universal", () => {
    const out = applyReleasePerfToAppBuildGradle(TEMPLATE_APP_BUILD_GRADLE);
    const android = block(out, "\nandroid {");
    const abi = block(block(android, "splits {"), "abi {");

    expect(abi).toContain('!project.hasProperty("universalBundle")');
    expect(abi).toContain('System.getenv("EAS_BUILD") != "true"');
    expect(abi).toMatch(/enable goatReleaseApkAbiSplits\b/);
    expect(abi).toContain("reset()");
    expect(abi).toContain("universalApk false");
    expect(abi).toContain('"armeabi-v7a,arm64-v8a,x86,x86_64"');
    expect(abi).toContain('findProperty("reactNativeArchitectures")');

    // The guard as Gradle evaluates it: every requested build task must be a release APK task.
    expect(abi).toContain("gradle.startParameter.taskNames.findAll { it ==~ goatOutputTaskPattern }");
    expect(abi).toContain("!goatOutputTasks.isEmpty() &&");
    expect(abi).toContain("goatOutputTasks.every { it ==~ goatReleaseApkTaskPattern }");
    const pattern = (name) => {
      const source = new RegExp(name + " = ~\\/(.+)\\/$", "m").exec(abi)?.[1];
      expect(source, name).toBeDefined();
      return new RegExp("^(?:" + source.replace("(?i)", "") + ")$", "i");
    };
    const outputTask = pattern("goatOutputTaskPattern");
    const releaseApkTask = pattern("goatReleaseApkTaskPattern");
    const splits = (tasks) => {
      const outputs = tasks.filter((task) => outputTask.test(task));
      return outputs.length > 0 && outputs.every((task) => releaseApkTask.test(task));
    };
    for (const tasks of [["assembleRelease"], [":app:assembleRelease"], ["clean", "app:assembleRelease"], ["installRelease"]]) {
      expect(splits(tasks), tasks.join(" ")).toBe(true);
    }
    for (const tasks of [
      ["bundleRelease"],
      [":app:bundleRelease"],
      ["assembleDebug"],
      ["installDebug"],
      ["assembleRelease", "assembleDebug"],
      ["assembleRelease", "bundleRelease"],
      ["assemble"],
      ["clean"],
      [],
    ]) {
      expect(splits(tasks), tasks.join(" ") || "(no tasks)").toBe(false);
    }

    expect(applyReleasePerfToAppBuildGradle(out)).toBe(out);
    expect(count(out, "splits {")).toBe(1);
  });

  it("refuses a build.gradle without the android or dependencies block", () => {
    expect(() => applyReleasePerfToAppBuildGradle("apply plugin: 'x'\n")).toThrow(/withAndroidReleasePerf/);
  });

  it("is wired into the app config with R8 minify and resource shrinking for release builds", async () => {
    const out = await runAndroidBuildMods();
    expect(out.appBuildGradle).toContain("androidx.profileinstaller:profileinstaller:1.4.1");
    expect(out.appBuildGradle).toContain("goatReleaseApkAbiSplits");
    expect(out.gradleProperties).toMatch(/^android\.enableMinifyInReleaseBuilds=true$/m);
    expect(out.gradleProperties).toMatch(/^android\.enableShrinkResourcesInReleaseBuilds=true$/m);
    expect(out.proguardRules).not.toContain("-keep class go.** { *; }");
    expect(out.proguardRules).toContain("-keep class * extends androidx.work.InputMerger { <init>(); }");
    expect(out.baselineProfile).toBeUndefined();
    expect(out.startupProfile).toBeUndefined();
  });

  it("desugars the NIO types Expo Modules v2 needs on Android API 24 and 25", async () => {
    const { appBuildGradle } = await runAndroidBuildMods();
    const android = block(appBuildGradle, "\nandroid {");
    const options = block(android, "compileOptions {");
    const dependencies = block(appBuildGradle, "\ndependencies {");
    expect(options).toMatch(/^\s*coreLibraryDesugaringEnabled true$/m);
    expect(dependencies).toContain(
      'coreLibraryDesugaring("com.android.tools:desugar_jdk_libs_nio:2.1.5")',
    );
  });

  it("keeps the existing R8 rules and the terminal JNI bridge, with no keeps for the deleted Go bindings", () => {
    const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
    const entry = exp.plugins.find((plugin) => Array.isArray(plugin) && plugin[0] === "expo-build-properties");
    const android = entry[1].android;
    expect(android.minSdkVersion).toBe(24);
    expect(android.enableMinifyInReleaseBuilds).toBe(true);
    expect(android.enableShrinkResourcesInReleaseBuilds).toBe(true);
    const rules = android.extraProguardRules.split("\n");
    expect(rules).toContain("-dontwarn kotlin.MustUseReturnValues");
    expect(rules).toContain("-keep class * extends androidx.work.InputMerger { <init>(); }");
    for (const goBinding of ["go", "mobile", "penbridge"]) {
      expect(rules).not.toContain(`-keep class ${goBinding}.** { *; }`);
    }
    expect(rules).toContain("-keep class expo.modules.goatterminal.GhosttyBridge { native <methods>; }");
    expect(exp.plugins).toContain("./plugins/withAndroidReleasePerf.cjs");
  });

  it("keeps the native methods of every class the modules' JNI sources export symbols for", () => {
    const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
    const entry = exp.plugins.find((plugin) => Array.isArray(plugin) && plugin[0] === "expo-build-properties");
    const rules = entry[1].android.extraProguardRules.split("\n");
    const classes = jniExportedClasses();
    expect(classes).toEqual(
      expect.arrayContaining(["expo.modules.goathighlights.HighlightsNative", "expo.modules.goatterminal.GhosttyBridge"]),
    );
    // R8 renames a class whose native methods are unkept, so its JNI symbols stop resolving (UnsatisfiedLinkError).
    for (const cls of classes) expect(rules).toContain(`-keep class ${cls} { native <methods>; }`);
  });

  it("copies checked-in ART baseline and startup profiles into the app module", async () => {
    const baseline = "HSPLexpo/modules/goatterminal/TerminalCanvasView;-><init>(Landroid/content/Context;)V\n";
    const startup = "HSPLcom/facebook/react/ReactActivity;->onCreate(Landroid/os/Bundle;)V\n";
    const out = await runAndroidBuildMods({
      profiles: { "baseline-prof.txt": baseline, "startup-prof.txt": startup },
    });
    expect(out.baselineProfile).toBe(baseline);
    expect(out.startupProfile).toBe(startup);
  });

  it("removes a copied profile again once its source is gone", () => {
    const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "android-release-perf-profiles-"));
    projectRoots.push(projectRoot);
    const platformRoot = NodePath.join(projectRoot, "android");
    NodeFS.mkdirSync(NodePath.join(projectRoot, "android-profiles"));
    NodeFS.writeFileSync(NodePath.join(projectRoot, "android-profiles/baseline-prof.txt"), "HSPLa/B;->c()V\n");
    NodeFS.writeFileSync(NodePath.join(projectRoot, "android-profiles/startup-prof.txt"), "HSPLd/E;->f()V\n");
    copyArtProfiles(projectRoot, platformRoot);
    const baseline = NodePath.join(platformRoot, "app/src/main/baseline-prof.txt");
    const startup = NodePath.join(platformRoot, "app/src/main/baselineProfiles/startup-prof.txt");
    expect(NodeFS.existsSync(baseline)).toBe(true);
    expect(NodeFS.existsSync(startup)).toBe(true);

    NodeFS.rmSync(NodePath.join(projectRoot, "android-profiles/startup-prof.txt"));
    copyArtProfiles(projectRoot, platformRoot);
    expect(NodeFS.readFileSync(baseline, "utf8")).toBe("HSPLa/B;->c()V\n");
    expect(NodeFS.existsSync(startup)).toBe(false);
  });
});

async function generateStartup(files) {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "feed-startup-"));
  projectRoots.push(projectRoot);
  const source = "android/app/src/main/java/com/helloworld/";
  const dir = NodePath.join(projectRoot, source);
  NodeFS.mkdirSync(dir, { recursive: true });
  const archive = NodePath.join(MOBILE_ROOT, "node_modules/expo/template.tgz");
  for (const name of ["MainActivity.kt", "MainApplication.kt"]) {
    const code = files?.[name] ?? NodeChildProcess.execFileSync("tar", ["-xOf", archive, "package/" + source + name]);
    NodeFS.writeFileSync(NodePath.join(dir, name), code);
  }
  const { exp } = getConfig(MOBILE_ROOT, { isModdedConfig: true });
  const { mainActivity, mainApplication } = exp.mods.android;
  await compileModsAsync(
    { ...exp, mods: { android: { mainActivity, ...(mainApplication ? { mainApplication } : {}) } } },
    { projectRoot, platforms: ["android"] },
  );
  return Object.fromEntries(NodeFS.readdirSync(dir).map((file) => [file, NodeFS.readFileSync(NodePath.join(dir, file), "utf8")]));
}

it("disables Fabric preallocation after RN installs its release flags and before Expo starts", async () => {
  const files = await generateStartup();
  const app = files["MainApplication.kt"];
  expect(app).toMatch(/loadReactNative\(this\)[^]*dangerouslyForceOverride[^]*ApplicationLifecycleDispatcher.onApplicationCreate/);
  expect(app).toContain("override fun disableViewPreallocationAndroid(): Boolean = true");
  expect(app).not.toContain("ReactNativeFeatureFlags.override(");
  for (const level of ["Stable", "Canary", "Experimental"]) {
    expect(app).toContain("ReactNativeFeatureFlagsOverrides_RNOSS_" + level + "_Android()");
  }
  expect(await generateStartup(files)).toEqual(files);
});

it("clears unused activity state after framework save before the stop transaction", async () => {
  const files = await generateStartup();
  const activity = files["MainActivity.kt"];
  expect(activity).toContain("super.onCreate(null)");
  expect(block(activity, "override fun onSaveInstanceState")).toMatch(/super\.onSaveInstanceState\(outState\)\s+outState.clear\(\)/);
  expect(await generateStartup(files)).toEqual(files);
});
