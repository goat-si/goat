// @effect-diagnostics nodeBuiltinImport:off - reads real Android drawable XML resources on disk.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { GOAT_BOT_UNIFIED_CONTOUR, goatBotHeadArt } from "@goat2/client-runtime/goatBot";
import { describe, expect, it } from "vite-plus/test";

const mobileRoot = NodePath.resolve(__dirname, "../../..");
const nativeControlsDrawableDir = NodePath.join(
  mobileRoot,
  "modules/goat-native-controls/android/src/main/res/drawable",
);

const LEGACY_SPARKLES_PATH_PREFIX = "M12,2L14.3,8.7L21,11";

describe("Android native navigation drawables (ICON-SYSTEM-01)", () => {
  it("renders goat_bots.xml with the canonical GOAT_BOT_UNIFIED_CONTOUR + idle eye cutouts using evenOdd fillType", () => {
    const xml = NodeFS.readFileSync(NodePath.join(nativeControlsDrawableDir, "goat_bots.xml"), "utf8");
    const expectedPathData = `${GOAT_BOT_UNIFIED_CONTOUR} ${goatBotHeadArt("idle").eyes}`;

    expect(xml).toContain('android:fillType="evenOdd"');
    const pathMatch = /android:pathData="([^"]+)"/.exec(xml);
    expect(pathMatch?.[1]).toBe(expectedPathData);
    expect(xml).not.toContain(LEGACY_SPARKLES_PATH_PREFIX);
  });

  it("blocks sparkles star vector paths across all Android module drawables", () => {
    const modulesDir = NodePath.join(mobileRoot, "modules");
    const xmlFiles = NodeFS.readdirSync(modulesDir, { recursive: true })
      .map(String)
      .filter((file) => /android\/src\/main\/res\/drawable[^/]*\/.*\.xml$/.test(file.split(NodePath.sep).join("/")));

    expect(xmlFiles.length).toBeGreaterThan(0);
    const offenders: Array<string> = [];
    for (const rel of xmlFiles) {
      const content = NodeFS.readFileSync(NodePath.join(modulesDir, rel), "utf8");
      if (content.includes(LEGACY_SPARKLES_PATH_PREFIX) || /\bsparkles\b/i.test(content)) {
        offenders.push(rel);
      }
    }
    expect(offenders).toEqual([]);
  });
});
