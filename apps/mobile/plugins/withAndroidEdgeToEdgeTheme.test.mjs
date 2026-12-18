import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const { getConfig } = require("expo/config");
const themeVariables = require("../generated-uniwind-default-theme-variables.json");

// The app config runs withGoatPenRs, which fails a prebuild whose goat-pen-rs artifacts are not built (mobile Pen L3-A).
// These theme and manifest checks run without them: the plugin is loaded through Node's module cache, which the config
// loader requires it from, and given its test-only decideLink with a linked decision. withGoatPenRs.test.mjs covers
// the real decision, including the failure.
const goatPenRsPath = require.resolve("./withGoatPenRs.cjs");
const withGoatPenRs = require(goatPenRsPath);
const linked = (platform) => ({ link: true, platform, message: "linked (test)" });
const withGoatPenRsLinked = Object.assign(
  (config, props = {}) => withGoatPenRs(config, { ...props, decideLink: linked }),
  withGoatPenRs,
);
require.cache[goatPenRsPath].exports = withGoatPenRsLinked;

const MINIMAL_MANIFEST = `<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" xmlns:tools="http://schemas.android.com/tools">
  <application android:name=".MainApplication" android:theme="@style/AppTheme">
    <activity android:name=".MainActivity" android:exported="true" />
  </application>
</manifest>
`;

const MINIMAL_STYLES = `<?xml version="1.0" encoding="utf-8"?>
<resources xmlns:tools="http://schemas.android.com/tools">
  <style name="AppTheme" parent="Theme.AppCompat.DayNight.NoActionBar">
    <item name="colorPrimary">@color/colorPrimary</item>
  </style>
</resources>
`;

const MINIMAL_COLORS = `<?xml version="1.0" encoding="utf-8"?>
<resources>
  <color name="colorPrimary">#023c69</color>
</resources>
`;

const projectRoots = [];

afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

async function runAndroidResourceAndManifestMods(seed) {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "android-e2e-theme-"));
  projectRoots.push(projectRoot);
  const resRoot = NodePath.join(projectRoot, "android/app/src/main/res");
  const mainRoot = NodePath.join(projectRoot, "android/app/src/main");
  NodeFS.mkdirSync(NodePath.join(resRoot, "values"), { recursive: true });
  NodeFS.mkdirSync(NodePath.join(resRoot, "values-night"), { recursive: true });
  NodeFS.writeFileSync(NodePath.join(mainRoot, "AndroidManifest.xml"), seed.manifest);
  NodeFS.writeFileSync(NodePath.join(resRoot, "values/styles.xml"), seed.styles);
  NodeFS.writeFileSync(NodePath.join(resRoot, "values/colors.xml"), seed.colors);
  if (seed.colorsNight !== undefined) {
    NodeFS.writeFileSync(NodePath.join(resRoot, "values-night/colors.xml"), seed.colorsNight);
  }

  const { exp } = getConfig(NodePath.resolve(import.meta.dirname, ".."), {
    isModdedConfig: true,
  });
  const androidMods = exp.mods?.android ?? {};
  const selectedMods = {};
  for (const key of ["manifest", "styles", "colors", "colorsNight"]) {
    if (androidMods[key]) selectedMods[key] = androidMods[key];
  }
  await compileModsAsync(
    { ...exp, mods: { android: selectedMods } },
    { projectRoot, platforms: ["android"] },
  );

  return {
    manifest: NodeFS.readFileSync(NodePath.join(mainRoot, "AndroidManifest.xml"), "utf8"),
    styles: NodeFS.readFileSync(NodePath.join(resRoot, "values/styles.xml"), "utf8"),
    colors: NodeFS.readFileSync(NodePath.join(resRoot, "values/colors.xml"), "utf8"),
    colorsNight: NodeFS.readFileSync(NodePath.join(resRoot, "values-night/colors.xml"), "utf8"),
  };
}

describe("Android edge-to-edge theme and manifest parity", () => {
  it("preserves RECORD_AUDIO permission in generated AndroidManifest without tools:node=remove", async () => {
    const out = await runAndroidResourceAndManifestMods({
      manifest: MINIMAL_MANIFEST,
      styles: MINIMAL_STYLES,
      colors: MINIMAL_COLORS,
    });

    expect(out.manifest).toContain('android:name="android.permission.RECORD_AUDIO"');
    expect(out.manifest).not.toMatch(
      /android:name="android\.permission\.RECORD_AUDIO"[^>]*tools:node="remove"/,
    );
    // The app's own withGoatPenRs ran, through the linked decision above.
    expect(out.manifest).toMatch(/android:name="si\.goat\.pen\.rs_linked" android:value="true"/);
  });

  it("configures AppTheme windowBackground and disables forced system bar contrast scrims", async () => {
    const out = await runAndroidResourceAndManifestMods({
      manifest: MINIMAL_MANIFEST,
      styles: MINIMAL_STYLES,
      colors: MINIMAL_COLORS,
    });

    expect(out.styles).toContain(
      '<item name="android:windowBackground">@color/app_window_background</item>',
    );
    expect(out.styles).toMatch(
      /<item name="android:enforceNavigationBarContrast"[^>]*>false<\/item>/,
    );
    expect(out.styles).toMatch(
      /<item name="android:enforceStatusBarContrast"[^>]*>false<\/item>/,
    );
    expect(out.styles).toMatch(
      /<item name="android:windowLayoutInDisplayCutoutMode"[^>]*>shortEdges<\/item>/,
    );
    expect(out.manifest).toContain('android:resizeableActivity="true"');
    const configChangesMatch = out.manifest.match(/android:configChanges="([^"]+)"/);
    expect(configChangesMatch).not.toBeNull();
    const configTokens = (configChangesMatch?.[1] ?? "").split("|");
    for (const token of ["density", "fontScale", "fontWeightAdjustment", "layoutDirection"]) {
      expect(configTokens).toContain(token);
      expect(configTokens.filter((entry) => entry === token)).toHaveLength(1);
    }
    expect(out.colors).toContain(
      `<color name="app_window_background">${themeVariables.light["--color-screen"]}</color>`,
    );
    expect(out.colorsNight).toContain(
      `<color name="app_window_background">${themeVariables.dark["--color-screen"]}</color>`,
    );

    const second = await runAndroidResourceAndManifestMods(out);
    expect(second.manifest.match(/android:configChanges="([^"]+)"/)?.[1]).toBe(
      configChangesMatch?.[1],
    );
    expect(second.manifest).toContain('android:resizeableActivity="true"');
    expect(second.styles).toBe(out.styles);
    expect(second.colors).toBe(out.colors);
    expect(second.colorsNight).toBe(out.colorsNight);
  });
});
