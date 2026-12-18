import { execFileSync } from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const { getConfig } = require("expo/config");
const withAndroidSelfUpdate = require("./withAndroidSelfUpdate.cjs");
const withGoatPenRs = require("./withGoatPenRs.cjs");

const {
  FILE_PROVIDER_AUTHORITY,
  FILE_PROVIDER_CLASS,
  REQUEST_INSTALL_PERMISSION,
  applyPlayAabGuardToAppBuildGradle,
  excludeFromSettingsGradle,
  includeInSettingsGradle,
} = withAndroidSelfUpdate;

const MOBILE_ROOT = NodePath.resolve(import.meta.dirname, "..");

function templateFile(relative) {
  const template = require.resolve("expo/template.tgz", { paths: [MOBILE_ROOT] });
  return execFileSync("tar", ["-xzOf", template, `package/${relative}`], { encoding: "utf8" });
}

const MINIMAL_MANIFEST = `<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <application android:name=".MainApplication">
    <activity android:name=".MainActivity" />
  </application>
</manifest>
`;

const MINIMAL_APP_BUILD_GRADLE = `apply plugin: "com.android.application"
android {
    compileSdk 36
}
dependencies {
    implementation("com.facebook.react:react-android")
}
`;

const projectRoots = [];
afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

/** The goat-pen-rs exclude prebuilds before mobile Pen L3-A wrote for an unlinked build; withGoatPenRs now removes it. */
const LEGACY_PEN_RS_EXCLUDE = "expoAutolinking.exclude = ['goat-pen-rs'] // @generated goat-pen-rs exclude";
const legacySettings = () =>
  templateFile("android/settings.gradle").replace(/^expoAutolinking\.useExpoModules\(\)$/m, LEGACY_PEN_RS_EXCLUDE + "\nexpoAutolinking.useExpoModules()");

async function prebuildAndroid({
  enabled,
  withPenRs = false,
  penRsFirst = false,
  files = {},
} = {}) {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-android-self-update-"));
  projectRoots.push(projectRoot);
  NodeFS.mkdirSync(NodePath.join(projectRoot, "android/app/src/main"), { recursive: true });
  NodeFS.writeFileSync(
    NodePath.join(projectRoot, "android/settings.gradle"),
    files.settings ?? templateFile("android/settings.gradle"),
  );
  NodeFS.writeFileSync(
    NodePath.join(projectRoot, "android/app/build.gradle"),
    files.appBuildGradle ?? MINIMAL_APP_BUILD_GRADLE,
  );
  NodeFS.writeFileSync(
    NodePath.join(projectRoot, "android/app/src/main/AndroidManifest.xml"),
    files.manifest ?? MINIMAL_MANIFEST,
  );
  if (files.filePathsXml !== undefined) {
    NodeFS.mkdirSync(NodePath.join(projectRoot, "android/app/src/main/res/xml"), { recursive: true });
    NodeFS.writeFileSync(
      NodePath.join(projectRoot, "android/app/src/main/res/xml/goat_updater_file_paths.xml"),
      files.filePathsXml,
    );
  }

  const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
  let config = { ...exp, mods: null };

  const applySelfUpdate = (cfg) => withAndroidSelfUpdate(cfg, { enabled });
  const applyPenRs = (cfg) =>
    withGoatPenRs(cfg, {
      decideLink: () => ({ platform: "android", mode: "required", link: true, problems: [], message: "test" }),
    });

  if (withPenRs) {
    // Match app.config.ts registration order: selfUpdate before penRs (so LIFO runs penRs first, selfUpdate second).
    config = penRsFirst ? applySelfUpdate(applyPenRs(config)) : applyPenRs(applySelfUpdate(config));
  } else {
    config = applySelfUpdate(config);
  }

  await compileModsAsync(
    {
      ...config,
      mods: {
        android: {
          settingsGradle: config.mods.android.settingsGradle,
          manifest: config.mods.android.manifest,
          appBuildGradle: config.mods.android.appBuildGradle,
          dangerous: config.mods.android.dangerous,
        },
      },
    },
    { projectRoot, platforms: ["android"] },
  );

  const filePathsPath = NodePath.join(
    projectRoot,
    "android/app/src/main/res/xml/goat_updater_file_paths.xml",
  );
  return {
    settings: NodeFS.readFileSync(NodePath.join(projectRoot, "android/settings.gradle"), "utf8"),
    appBuildGradle: NodeFS.readFileSync(NodePath.join(projectRoot, "android/app/build.gradle"), "utf8"),
    manifest: NodeFS.readFileSync(NodePath.join(projectRoot, "android/app/src/main/AndroidManifest.xml"), "utf8"),
    filePathsXml: NodeFS.existsSync(filePathsPath) ? NodeFS.readFileSync(filePathsPath, "utf8") : undefined,
  };
}

describe("withAndroidSelfUpdate", () => {
  it("is registered before withGoatPenRs in app.config.ts so LIFO keeps the updater exclude", () => {
    const { exp } = getConfig(MOBILE_ROOT, { skipSDKVersionRequirement: true });
    const pluginNames = (exp.plugins ?? []).map((entry) => (Array.isArray(entry) ? entry[0] : entry));
    const selfUpdateIdx = pluginNames.indexOf("./plugins/withAndroidSelfUpdate.cjs");
    const penRsIdx = pluginNames.indexOf("./plugins/withGoatPenRs.cjs");
    expect(selfUpdateIdx).toBeGreaterThanOrEqual(0);
    expect(penRsIdx).toBeGreaterThan(selfUpdateIdx);
  });

  it("excludes goat-android-updater, blocks REQUEST_INSTALL_PACKAGES, and omits FileProvider when disabled (Play AAB default)", async () => {
    const out = await prebuildAndroid({ enabled: false });
    expect(out.settings).toContain(
      "expoAutolinking.exclude = ((expoAutolinking.exclude ?: []) + ['goat-android-updater']).unique() // @generated goat-android-updater exclude",
    );
    expect(out.manifest).toContain(REQUEST_INSTALL_PERMISSION);
    expect(out.manifest).toMatch(
      /uses-permission[^>]*android:name="android\.permission\.REQUEST_INSTALL_PACKAGES"[^>]*tools:node="remove"/,
    );
    expect(out.manifest).not.toContain(FILE_PROVIDER_CLASS);
    expect(out.filePathsXml).toBeUndefined();
    expect(out.appBuildGradle).not.toContain("goat-android-self-update-guard");
  });

  it("keeps the updater exclude while withGoatPenRs removes an older goat-pen-rs exclude, in app.config.ts order", async () => {
    const out = await prebuildAndroid({ enabled: false, withPenRs: true, files: { settings: legacySettings() } });
    const lines = out.settings.split("\n");
    const updaterIdx = lines.findIndex((line) => line.includes("@generated goat-android-updater exclude"));
    const useIdx = lines.findIndex((line) => line.trim() === "expoAutolinking.useExpoModules()");
    expect(out.settings).not.toContain("@generated goat-pen-rs exclude");
    expect(updaterIdx).toBeGreaterThanOrEqual(0);
    expect(useIdx).toBeGreaterThan(updaterIdx);
  });

  it("keeps one updater exclude across non-clean prebuilds that also run withGoatPenRs", async () => {
    const first = await prebuildAndroid({ enabled: false, withPenRs: true, files: { settings: legacySettings() } });
    const second = await prebuildAndroid({ enabled: false, withPenRs: true, penRsFirst: true, files: first });
    const lines = second.settings.split("\n");
    expect(lines.filter((line) => line.includes("@generated goat-android-updater exclude"))).toHaveLength(1);
    expect(second.settings).not.toContain("@generated goat-pen-rs exclude");
    const updaterIdx = lines.findIndex((line) => line.includes("@generated goat-android-updater exclude"));
    expect(lines.findIndex((line) => line.trim() === "expoAutolinking.useExpoModules()")).toBeGreaterThan(updaterIdx);
  });

  it("enables native module, REQUEST_INSTALL_PACKAGES, scoped FileProvider, and Play AAB bundle guard when enabled", async () => {
    const out = await prebuildAndroid({ enabled: true });
    expect(out.settings).not.toContain("@generated goat-android-updater exclude");
    expect(out.manifest).toContain(REQUEST_INSTALL_PERMISSION);
    expect(out.manifest).not.toMatch(/REQUEST_INSTALL_PACKAGES[^>]*tools:node="remove"/);
    expect(out.manifest).toContain(`android:name="${FILE_PROVIDER_CLASS}"`);
    expect(out.manifest).toContain(`android:authorities="${FILE_PROVIDER_AUTHORITY}"`);
    expect(out.manifest).toContain('android:exported="false"');
    expect(out.manifest).toContain('android:grantUriPermissions="true"');
    expect(out.manifest).toContain("@xml/goat_updater_file_paths");
    expect(out.filePathsXml).toContain('<cache-path name="goat_apk_updates" path="goat-apk-updates/" />');
    expect(out.appBuildGradle).toContain("@generated begin goat-android-self-update-guard");
    expect(out.appBuildGradle).toContain("gradle.taskGraph.whenReady");
    expect(out.appBuildGradle).toContain("bundle");
  });

  it("cleanly transitions enabled true -> false on non-clean prebuild without stripping tools:node=remove", async () => {
    const enabledOut = await prebuildAndroid({ enabled: true });
    const disabledOut = await prebuildAndroid({ enabled: false, files: enabledOut });
    expect(disabledOut.settings).toContain("@generated goat-android-updater exclude");
    expect(disabledOut.manifest).toMatch(
      /uses-permission[^>]*android:name="android\.permission\.REQUEST_INSTALL_PACKAGES"[^>]*tools:node="remove"/,
    );
    expect(disabledOut.manifest).not.toContain(FILE_PROVIDER_CLASS);
    expect(disabledOut.filePathsXml).toBeUndefined();
    expect(disabledOut.appBuildGradle).not.toContain("goat-android-self-update-guard");
  });

  it("cleanly transitions enabled false -> true on non-clean prebuild and drops an older goat-pen-rs exclude", async () => {
    const disabledOut = await prebuildAndroid({ enabled: false, withPenRs: true, files: { settings: legacySettings() } });
    const enabledOut = await prebuildAndroid({
      enabled: true,
      withPenRs: true,
      files: disabledOut,
    });
    expect(enabledOut.settings).not.toContain("@generated goat-pen-rs exclude");
    expect(enabledOut.settings).not.toContain("@generated goat-android-updater exclude");
    expect(enabledOut.manifest).toContain(REQUEST_INSTALL_PERMISSION);
    expect(enabledOut.manifest).not.toMatch(/REQUEST_INSTALL_PACKAGES[^>]*tools:node="remove"/);
    expect(enabledOut.manifest).toContain(FILE_PROVIDER_CLASS);
    expect(enabledOut.filePathsXml).toContain("goat-apk-updates/");
    expect(enabledOut.appBuildGradle).toContain("goat-android-self-update-guard");
  });

  it("is idempotent for settings.gradle and app/build.gradle edits and fails cleanly on missing anchor", () => {
    const settings = excludeFromSettingsGradle(templateFile("android/settings.gradle"));
    expect(excludeFromSettingsGradle(settings)).toBe(settings);
    expect(includeInSettingsGradle(settings)).toBe(templateFile("android/settings.gradle"));
    expect(() => excludeFromSettingsGradle("include ':app'\n")).toThrow(/useExpoModules/);

    const guarded = applyPlayAabGuardToAppBuildGradle(MINIMAL_APP_BUILD_GRADLE, true);
    expect(applyPlayAabGuardToAppBuildGradle(guarded, true)).toBe(guarded);
    expect(applyPlayAabGuardToAppBuildGradle(guarded, false).trim()).toBe(
      MINIMAL_APP_BUILD_GRADLE.trim(),
    );
  });
});
