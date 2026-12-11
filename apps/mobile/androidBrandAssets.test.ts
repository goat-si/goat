// The Android launcher, themed, notification and Android 12+ splash icons are the GOAT 2 head every other surface draws,
// rendered by scripts/export-android-icons.ts (owner 2026-12-12: Android still showed the retired horns mark).
import fs from "node:fs";
import path from "node:path";

import type { ExpoConfig } from "expo/config";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  ADAPTIVE,
  AGENT_ACTIVITY_MARK_PATH,
  GOAT2_EYES_PATH,
  NOTIFICATION,
  REPO_ROOT,
  SPLASH,
  agentActivityMarkXml,
  decodePng,
  flattenPath,
  rasterize,
  renderAndroidIcons,
  reversedEyesPath,
} from "../../scripts/export-android-icons.ts";
import { GOAT_BOT_HEAD_PATH } from "../../packages/goat2-client/src/shared/botFaceHead.ts";

vi.mock("../../scripts/lib/public-config.ts", () => ({
  loadRepoEnv: () => ({ APP_VARIANT: process.env.APP_VARIANT }),
}));
afterEach(() => vi.unstubAllEnvs());

async function loadConfig(variant: string): Promise<ExpoConfig> {
  vi.resetModules();
  vi.stubEnv("APP_VARIANT", variant);
  return (await import("./app.config.ts")).default;
}

const SIZES: Record<string, number> = {
  "android-icon-foreground.png": ADAPTIVE.canvasDp * 4,
  "android-icon-mark.png": ADAPTIVE.canvasDp * 4,
  "android-icon-background-dev.png": ADAPTIVE.canvasDp * 4,
  "android-icon-background-nightly.png": ADAPTIVE.canvasDp * 4,
  "android-notification-icon.png": NOTIFICATION.canvasDp * 4,
  "android-splash-icon-dev.png": SPLASH.canvasDp * 4,
  "android-splash-icon-nightly.png": SPLASH.canvasDp * 4,
  "android-splash-icon-prod.png": SPLASH.canvasDp * 4,
};

const read = (relative: string) => decodePng(fs.readFileSync(path.join(REPO_ROOT, relative)));
const alphaAt = (png: ReturnType<typeof read>, x: number, y: number) => png.data[(y * png.width + x) * 4 + 3]!;

/** Farthest painted pixel from the canvas centre, in px. */
function paintedReach(png: ReturnType<typeof read>): number {
  let reach = 0;
  for (let y = 0; y < png.height; y += 1) for (let x = 0; x < png.width; x += 1) {
    if (alphaAt(png, x, y) > 0) reach = Math.max(reach, Math.hypot(x + 0.5 - png.width / 2, y + 0.5 - png.height / 2));
  }
  return reach;
}

describe("Android brand assets", () => {
  it("are committed exactly as the generator renders them (8-bit RGBA PNGs at their Android sizes)", () => {
    const rendered = renderAndroidIcons();
    expect([...rendered.keys()].map((key) => path.basename(key)).toSorted()).toEqual(Object.keys(SIZES).toSorted());
    for (const [relative, bitmap] of rendered) {
      const committed = read(relative);
      const size = SIZES[path.basename(relative)]!;
      expect([committed.width, committed.height, committed.colorType, committed.bitDepth], relative).toEqual([size, size, 6, 8]);
      expect(committed.data.some((_, i) => i % 4 === 3 && committed.data[i]! > 0), relative + " is not empty").toBe(true);
      expect(Buffer.from(committed.data).equals(Buffer.from(bitmap.data)), relative + " is stale: run node scripts/export-android-icons.ts").toBe(true);
    }
    expect(fs.readFileSync(path.join(REPO_ROOT, AGENT_ACTIVITY_MARK_PATH), "utf8")).toBe(agentActivityMarkXml());
  });

  it("keeps the launcher mark inside the 66 dp safe circle and the splash mark inside the 192 dp circle", () => {
    const foreground = read("apps/mobile/assets/android-icon-foreground.png");
    expect(paintedReach(foreground)).toBeLessThanOrEqual((ADAPTIVE.safeDp / 2) * 4);
    expect(paintedReach(read("apps/mobile/assets/android-icon-mark.png"))).toBeLessThanOrEqual((ADAPTIVE.safeDp / 2) * 4);
    for (const channel of ["dev", "nightly", "prod"]) {
      expect(paintedReach(read(`apps/mobile/assets/android-splash-icon-${channel}.png`))).toBeLessThanOrEqual((SPLASH.circleDp / 2) * 4);
    }
  });

  it("draws the iOS tile's head colour with its eyes cut through to the channel background", () => {
    const ios = read("assets/goat2/goat2-ios-1024.png");
    const head = ios.data.subarray((600 * 1024 + 512) * 4, (600 * 1024 + 512) * 4 + 3);
    const foreground = read("apps/mobile/assets/android-icon-foreground.png");
    const centre = (230 * foreground.width + 216) * 4;
    expect([...foreground.data.subarray(centre, centre + 4)]).toEqual([...head, 255]);
    // Eye centres (8.9, 12.4) and (15.1, 12.4) in the 20-unit box drawn at 201.6 px around the canvas centre.
    const eye = (u: number) => Math.round(216 + (u - 12) * (201.6 / 20));
    expect(alphaAt(foreground, eye(8.9), eye(12.4))).toBe(0);
    expect(alphaAt(foreground, eye(15.1), eye(12.4))).toBe(0);
    const splash = read("apps/mobile/assets/android-splash-icon-prod.png");
    expect(alphaAt(splash, 0, 0)).toBe(0);
  });

  it("cuts the eyes out of the vector status-bar mark under its nonzero fill", () => {
    const size = 240;
    const scale = size / 24;
    const polygons = flattenPath(GOAT_BOT_HEAD_PATH + " " + reversedEyesPath(GOAT2_EYES_PATH)).map((polygon) => polygon.map(([x, y]) => [x * scale, y * scale] as const));
    const coverage = rasterize(polygons, size, size);
    const at = (u: number, v: number) => coverage[Math.round(v * scale) * size + Math.round(u * scale)]!;
    expect(at(8.9, 12.4)).toBe(0);
    expect(at(15.1, 12.4)).toBe(0);
    expect(at(12, 16)).toBe(1);
    expect(at(4, 11)).toBe(1); // the left ear stays filled where it meets the face
  });

  it.each(["development", "preview", "production"])("points app.config.ts (%s) at the generated Android files", async (variant) => {
    const config = await loadConfig(variant);
    const generated = new Set([...renderAndroidIcons().keys()].map((key) => "./assets/" + path.basename(key)));
    const android = config.android!;
    const adaptive = android.adaptiveIcon!;
    for (const file of [adaptive.foregroundImage, adaptive.monochromeImage, adaptive.backgroundImage].filter((f): f is string => f !== undefined)) {
      expect(generated, file).toContain(file);
    }
    const splash = (config.plugins ?? []).find((entry) => Array.isArray(entry) && entry[0] === "expo-splash-screen") as [string, { android: { image: string; dark: { image: string } }; backgroundColor: string; dark: { backgroundColor: string } }];
    expect(generated).toContain(splash[1].android.image);
    expect(splash[1].android.dark.image).toBe(splash[1].android.image);
    // Launcher background, light and dark splash backgrounds are one colour, so launch -> splash -> app never jumps.
    expect(splash[1].backgroundColor).toBe(adaptive.backgroundColor);
    expect(splash[1].dark.backgroundColor).toBe(adaptive.backgroundColor);
    const notifications = (config.plugins ?? []).find((entry) => Array.isArray(entry) && entry[0] === "expo-notifications") as [string, { icon?: string }] | undefined;
    if (notifications?.[1].icon) expect(generated).toContain(notifications[1].icon);
  });
});

