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
const { excludeFromPodfile, excludeFromSettingsGradle, includeInPodfile, includeInSettingsGradle } = withGoatPenRs;

const MOBILE_ROOT = NodePath.resolve(import.meta.dirname, "..");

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
async function prebuildWith(decideLink, files = {}) {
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
  const config = withGoatPenRs({ ...exp, mods: null }, { decideLink });
  await compileModsAsync(
    { ...config, mods: { ios: { podfile: config.mods.ios.podfile }, android: { settingsGradle: config.mods.android.settingsGradle } } },
    { projectRoot, platforms: ["ios", "android"] },
  );
  return {
    podfile: NodeFS.readFileSync(NodePath.join(projectRoot, "ios/Podfile"), "utf8"),
    settings: NodeFS.readFileSync(NodePath.join(projectRoot, "android/settings.gradle"), "utf8"),
  };
}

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

  it("excludes goat-pen-rs from both platforms' autolinking when the artifacts are not ready", async () => {
    const out = await prebuildWith(decision(false));
    expect(out.podfile).toMatch(/^  use_expo_modules!\(exclude: \['goat-pen-rs'\]\) # @generated goat-pen-rs exclude$/m);
    expect(out.podfile).not.toMatch(/^\s*use_expo_modules!\s*$/m);
    const lines = out.settings.split("\n");
    const exclude = lines.indexOf("expoAutolinking.exclude = ['goat-pen-rs'] // @generated goat-pen-rs exclude");
    expect(exclude).toBeGreaterThanOrEqual(0);
    expect(lines[exclude + 1]).toBe("expoAutolinking.useExpoModules()");
  });

  it("removes an earlier exclude when a prebuild without --clean now links", async () => {
    const excluded = await prebuildWith(decision(false));
    const out = await prebuildWith(decision(true), excluded);
    expect(out.podfile).toBe(templateFile("ios/Podfile"));
    expect(out.settings).toBe(templateFile("android/settings.gradle"));
    expect(includeInPodfile(templateFile("ios/Podfile"))).toBe(templateFile("ios/Podfile"));
    expect(includeInSettingsGradle(templateFile("android/settings.gradle"))).toBe(templateFile("android/settings.gradle"));
  });

  it("fails the prebuild in strict mode instead of excluding", async () => {
    const strict = () => {
      throw new Error("goat-pen-rs ios artifacts are not ready (test)");
    };
    await expect(prebuildWith(strict)).rejects.toThrow(/artifacts are not ready/);
  });

  it("edits each file once and refuses a template without its anchor line", () => {
    const podfile = excludeFromPodfile(templateFile("ios/Podfile"));
    expect(excludeFromPodfile(podfile)).toBe(podfile);
    const settings = excludeFromSettingsGradle(templateFile("android/settings.gradle"));
    expect(excludeFromSettingsGradle(settings)).toBe(settings);
    expect(() => excludeFromPodfile("target 'App' do\nend\n")).toThrow(/use_expo_modules!/);
    expect(() => excludeFromSettingsGradle("include ':app'\n")).toThrow(/useExpoModules/);
  });
});
