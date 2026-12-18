import { execFileSync } from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const { getConfig } = require("expo/config");
const withGoatPenRs = require("./withGoatPenRs.cjs");
const { includeInPodfile, includeInSettingsGradle } = withGoatPenRs;

const MOBILE_ROOT = NodePath.resolve(import.meta.dirname, "..");
// expo-widgets' own prebuild step that adds the widget extension's target to the Podfile (withIosWidgets uses it).
const WIDGETS_DIR = NodePath.dirname(require.resolve("expo-widgets/package.json", { paths: [MOBILE_ROOT] }));
const withPodsLinking = require(NodePath.join(WIDGETS_DIR, "plugin/build/ios/withPodsLinking.js")).default;
const WIDGETS_TARGET = "ExpoWidgetsTarget";

/** The Podfile and settings.gradle Expo's own prebuild template generates (the files the plugin edits). */
function templateFile(relative) {
  const template = require.resolve("expo/template.tgz", { paths: [MOBILE_ROOT] });
  return execFileSync("tar", ["-xzOf", template, "package/" + relative], { encoding: "utf8" });
}

const projectRoots = [];
afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

/** Runs the plugin's Podfile and settings.gradle mods on a scratch project made of the given (default: template) files. */
async function prebuildWith(decideLink, files = {}, options = {}) {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-pen-rs-plugin-"));
  projectRoots.push(projectRoot);
  NodeFS.mkdirSync(NodePath.join(projectRoot, "ios"));
  NodeFS.mkdirSync(NodePath.join(projectRoot, "android"));
  NodeFS.writeFileSync(NodePath.join(projectRoot, "ios/Podfile"), files.podfile ?? templateFile("ios/Podfile"));
  NodeFS.writeFileSync(
    NodePath.join(projectRoot, "android/settings.gradle"),
    files.settings ?? templateFile("android/settings.gradle"),
  );
  const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
  let config = { ...exp, mods: null };
  if (options.widgets) config = withPodsLinking(config, { targetName: WIDGETS_TARGET });
  config = withGoatPenRs(config, { decideLink });
  const ios = { podfile: config.mods.ios.podfile, ...(options.widgets ? { dangerous: config.mods.ios.dangerous } : {}) };
  await compileModsAsync(
    { ...config, mods: { ios, android: { settingsGradle: config.mods.android.settingsGradle } } },
    { projectRoot, platforms: ["ios", "android"] },
  );
  return {
    podfile: NodeFS.readFileSync(NodePath.join(projectRoot, "ios/Podfile"), "utf8"),
    settings: NodeFS.readFileSync(NodePath.join(projectRoot, "android/settings.gradle"), "utf8"),
  };
}

/** The exclude lines prebuilds before mobile Pen L3-A wrote for an unlinked build. */
const LEGACY_POD_LINE = "  use_expo_modules!(exclude: ['goat-pen-rs']) # @generated goat-pen-rs exclude";
const LEGACY_SETTINGS_LINE = "expoAutolinking.exclude = ['goat-pen-rs'] // @generated goat-pen-rs exclude";
const legacyPodfile = () => templateFile("ios/Podfile").replace(/^  use_expo_modules!$/m, LEGACY_POD_LINE);
const legacySettings = () =>
  templateFile("android/settings.gradle").replace(/^expoAutolinking\.useExpoModules\(\)$/m, LEGACY_SETTINGS_LINE + "\nexpoAutolinking.useExpoModules()");

const decision = (link) => (platform) => ({ platform, mode: "auto", link, problems: [], message: "test decision" });

describe("withGoatPenRs", () => {
  it("is registered in the app config", () => {
    const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
    expect(exp.plugins).toContain("./plugins/withGoatPenRs.cjs");
  });

  it("leaves the template untouched when the artifacts are ready", async () => {
    const out = await prebuildWith(decision(true));
    expect(out.podfile).toBe(templateFile("ios/Podfile"));
    expect(out.settings).toBe(templateFile("android/settings.gradle"));
  });

  it("fails the prebuild when a decision would leave goat-pen-rs out (mobile Pen L3-A: no Go fallback)", async () => {
    await expect(prebuildWith(decision(false))).rejects.toThrow(/goat-pen-rs is required, but this (ios|android) build would leave it out/);
  });

  it("decides in required mode whatever the environment asks for", async () => {
    const seen = [];
    await prebuildWith((platform, options) => {
      seen.push([platform, options.env.GOAT_MOBILE_REQUIRE_PEN_RS]);
      return decision(true)(platform);
    });
    expect(seen.sort()).toEqual([["android", "1"], ["ios", "1"]]);
  });

  it("refuses GOAT_MOBILE_LINK_PEN_RS=0", async () => {
    const previous = process.env.GOAT_MOBILE_LINK_PEN_RS;
    process.env.GOAT_MOBILE_LINK_PEN_RS = "0";
    try {
      await expect(prebuildWith(decision(true))).rejects.toThrow(/GOAT_MOBILE_LINK_PEN_RS=0 is not supported/);
    } finally {
      if (previous === undefined) delete process.env.GOAT_MOBILE_LINK_PEN_RS;
      else process.env.GOAT_MOBILE_LINK_PEN_RS = previous;
    }
  });

  it("leaves expo-widgets' widget target to its own linking", async () => {
    // use_expo_modules_widgets! resolves every module and links only expo, expo-widgets and @expo/ui into the extension.
    const { podfile } = await prebuildWith(decision(true), {}, { widgets: true });
    const widgetBlock = podfile.slice(podfile.indexOf('target "' + WIDGETS_TARGET + '" do'));
    expect(widgetBlock).toMatch(/^ {4}use_expo_modules_widgets!$/m);
    expect(podfile).not.toContain("goat-pen-rs");
  });

  it("removes the exclude an older prebuild wrote, once, on a prebuild without --clean", async () => {
    const excluded = { podfile: legacyPodfile(), settings: legacySettings() };
    expect(excluded.podfile).toContain(LEGACY_POD_LINE);
    expect(excluded.settings).toContain(LEGACY_SETTINGS_LINE);
    const out = await prebuildWith(decision(true), excluded);
    expect(out.podfile).toBe(templateFile("ios/Podfile"));
    expect(out.settings).toBe(templateFile("android/settings.gradle"));
    expect(includeInPodfile(templateFile("ios/Podfile"))).toBe(templateFile("ios/Podfile"));
    expect(includeInSettingsGradle(templateFile("android/settings.gradle"))).toBe(templateFile("android/settings.gradle"));
  });

  it("fails the prebuild when the artifacts are not ready", async () => {
    const strict = () => {
      throw new Error("goat-pen-rs ios artifacts are not ready (test)");
    };
    await expect(prebuildWith(strict)).rejects.toThrow(/artifacts are not ready/);
  });
});

describe("client core distribution gates", () => {
  it("installs exactly one app-level check for direct Gradle Release and Beta builds", () => {
    const script = withGoatPenRs.addGradleGate("android {}\n");
    expect(withGoatPenRs.addGradleGate(script)).toBe(script);
    expect(script).toContain('findProject(":goat-pen-rs")');
    expect(script).toContain('"release", "android"');
    expect(script).toContain("pre.*(release|beta).*Build");
  });

  it("runs the Xcode check ahead of compile even when the pod was excluded", () => {
    const firstTarget = { buildPhases: [{ value: "compile" }] };
    const phases = {};
    const project = {
      getTarget: (type) => type === "com.apple.product-type.application" ? { uuid: "app", target: firstTarget } : null,
      hash: { project: { objects: { PBXShellScriptBuildPhase: phases } } },
      addBuildPhase: (_, type, comment, uuid, options) => {
        expect([type, uuid]).toEqual(["PBXShellScriptBuildPhase", "app"]);
        firstTarget.buildPhases.push({ value: "check", comment });
        phases.check = options;
        return { uuid: "check" };
      },
    };
    withGoatPenRs.addReleasePhase(project);
    withGoatPenRs.addReleasePhase(project);
    expect(firstTarget.buildPhases.map((p) => p.value)).toEqual(["check", "compile"]);
    const fixture = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-release-check-"));
    projectRoots.push(fixture);
    const root = NodePath.join(fixture, "ios");
    NodeFS.mkdirSync(root);
    const run = (configuration) => execFileSync("/bin/sh", ["-c", phases.check.shellScript], {
      env: { CONFIGURATION: configuration, SRCROOT: root, NODE_BINARY: process.execPath },
      stdio: "pipe",
    });
    expect(() => run("Debug")).not.toThrow();
    expect(() => run("Release")).toThrow(/link-state.cjs/);
    const script = NodePath.join(root, "../modules/goat-pen-rs/scripts/link-state.cjs");
    NodeFS.mkdirSync(NodePath.dirname(script), { recursive: true });
    NodeFS.copyFileSync(NodePath.join(MOBILE_ROOT, "modules/goat-pen-rs/scripts/link-state.cjs"), script);
    expect(() => run("Release")).toThrow(/GoatClientCoreFFI.xcframework/);
    NodeFS.writeFileSync(script, 'if (process.argv.slice(2).join(" ") !== "release ios") process.exit(2);');
    expect(() => run("TestFlight")).toThrow(/excluded/);
    NodeFS.mkdirSync(NodePath.join(root, "Pods"));
    NodeFS.writeFileSync(NodePath.join(root, "Pods/Manifest.lock"), "  - GoatPenRs (0.0.0):\n");
    expect(() => run("Release")).not.toThrow();

    expect(phases.check.alwaysOutOfDate).toBe(1);
  });
});

describe("link flag for native startup (L1-E)", () => {
  const { setInfoPlistLinked, setManifestLinked, INFO_PLIST_LINKED_KEY, MANIFEST_LINKED_KEY } = withGoatPenRs;
  const manifest = () => ({
    manifest: { $: { "xmlns:android": "http://schemas.android.com/apk/res/android" }, application: [{ $: { "android:name": ".MainApplication" } }] },
  });
  const metaData = (m) => m.manifest.application[0]["meta-data"].map((item) => item.$);

  it.each([true, false])("writes the same decision into Info.plist and the Android manifest (linked=%s)", (linked) => {
    expect(setInfoPlistLinked({ CFBundleName: "GOAT" }, linked)).toEqual({ CFBundleName: "GOAT", [INFO_PLIST_LINKED_KEY]: linked });
    expect(metaData(setManifestLinked(manifest(), linked))).toEqual([
      { "android:name": MANIFEST_LINKED_KEY, "android:value": String(linked) },
    ]);
  });

  it("replaces an earlier prebuild's value instead of adding a second entry", () => {
    const m = setManifestLinked(setManifestLinked(manifest(), true), false);
    expect(metaData(m)).toEqual([{ "android:name": MANIFEST_LINKED_KEY, "android:value": "false" }]);
  });

  it("registers the Info.plist and manifest mods and decides only when a mod runs", () => {
    const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
    const asked = [];
    const config = withGoatPenRs({ ...exp, mods: null }, { decideLink: (platform) => { asked.push(platform); return decision(true)(platform); } });
    expect(typeof config.mods.ios.infoPlist).toBe("function");
    expect(typeof config.mods.android.manifest).toBe("function");
    expect(asked).toEqual([]);
  });
});
