import fs from "node:fs";
import path from "node:path";

import type { ExpoConfig } from "expo/config";
import { afterEach, expect, it, vi } from "vite-plus/test";

// Keep config parsing independent of local env files and build credentials.
vi.mock("../../scripts/lib/public-config.ts", () => ({
  loadRepoEnv: () => ({ APP_VARIANT: process.env.APP_VARIANT }),
}));

afterEach(() => {
  vi.unstubAllEnvs();
});

async function loadConfig(variant: string | undefined) {
  vi.resetModules();
  vi.stubEnv("APP_VARIANT", variant);
  return (await import("./app.config.ts")).default;
}

function getPluginOptions(
  config: ExpoConfig,
  pluginName: string,
): Record<string, unknown> | undefined {
  for (const entry of config.plugins ?? []) {
    if (Array.isArray(entry) && entry[0] === pluginName && typeof entry[1] === "object" && entry[1] !== null) {
      return entry[1] as Record<string, unknown>;
    }
  }
  return undefined;
}

it.each(["prod", ""])("rejects APP_VARIANT=%j before selecting production IDs", async (value) => {
  await expect(loadConfig(value)).rejects.toThrow(
    "APP_VARIANT must be development, preview, or production.",
  );
});

it.each([
  [undefined, "GOAT 2", "goat2", "si.goat.goat2.mobile"],
  ["development", "GOAT 2 Dev", "goat2-dev", "si.goat.goat2.mobile.dev"],
  ["preview", "GOAT 2 Preview", "goat2-preview", "si.goat.goat2.mobile.preview"],
  ["production", "GOAT 2", "goat2", "si.goat.goat2.mobile"],
])(
  "sets GOAT 2 identity, icons, and identifiers for APP_VARIANT=%j",
  async (value, expectedName, expectedScheme, identifier) => {
    const config = await loadConfig(value);
    expect(config.name).toBe(expectedName);
    expect(config.slug).toBe("goat2");
    expect(config.version).toBe("1.0.0");
    expect(config.scheme).toBe(expectedScheme);
    expect(["goat", "goat-dev", "goat-preview"]).not.toContain(config.scheme);
    expect(config.ios?.bundleIdentifier).toBe(identifier);
    expect(config.android?.package).toBe(identifier);
    expect(config.ios?.appleTeamId).toBe("U9ATA49N28");
    expect(config.ios?.entitlements?.["keychain-access-groups"]).toEqual([
      `$(AppIdentifierPrefix)${identifier}`,
    ]);
    expect(config.icon).toBe("../../assets/goat2/goat2-ios-1024.png");
    expect(config.ios?.icon).toBe("../../assets/goat2/goat2-ios-1024.png");
    expect(config.ios?.infoPlist?.GOATLegacyPreIos26PreviewAllowed).toBe(
      value === "development" ? true : undefined,
    );
    expect(config.ios?.infoPlist?.CADisableMinimumFrameDurationOnPhone).toBe(true);
  },
);

it("derives expo-widgets and expo-sharing identifiers from the GOAT 2 bundle ID", async () => {
  const config = await loadConfig("production");

  const widgetsOptions = getPluginOptions(config, "expo-widgets");
  expect(widgetsOptions).toBeDefined();
  expect(widgetsOptions?.bundleIdentifier).toBe("si.goat.goat2.mobile.widgets");
  expect(widgetsOptions?.groupIdentifier).toBe("group.si.goat.goat2.mobile");

  const widgets = widgetsOptions?.widgets;
  expect(Array.isArray(widgets)).toBe(true);
  if (Array.isArray(widgets)) {
    for (const widget of widgets) {
      expect(typeof widget.description).toBe("string");
      expect(widget.description).toContain("GOAT 2");
    }
  }

  const sharingOptions = getPluginOptions(config, "expo-sharing");
  expect(sharingOptions).toBeDefined();
  expect(sharingOptions?.ios).toMatchObject({
    extensionBundleIdentifier: "si.goat.goat2.mobile.sharing",
    appGroupId: "group.si.goat.goat2.mobile",
  });
});

it("uses GOAT 2 in iOS permission strings and plugin permission descriptions", async () => {
  const config = await loadConfig("production");

  expect(config.ios?.infoPlist?.NSLocalNetworkUsageDescription).toContain("GOAT 2");
  expect(config.ios?.infoPlist?.NSBonjourServices).toEqual(["_pen._tcp"]);
  expect(config.ios?.infoPlist?.NSPhotoLibraryAddUsageDescription).toContain("GOAT 2");
  expect(config.ios?.infoPlist?.NSFaceIDUsageDescription).toContain("GOAT 2");
  expect(config.ios?.infoPlist?.NSFaceIDUsageDescription).toContain("Face ID");
  expect(config.scheme).not.toBe("goat2-approve");
  expect(config.ios?.infoPlist?.CFBundleURLTypes).toBeUndefined();

  const audioOptions = getPluginOptions(config, "expo-audio");
  expect(audioOptions?.microphonePermission).toContain("GOAT 2");

  const cameraOptions = getPluginOptions(config, "expo-camera");
  expect(cameraOptions?.cameraPermission).toContain("GOAT 2");
  // Take Photo needs NSCameraUsageDescription (iOS GoatCameraCapture refuses without it); both
  // plugins write it, so they must give iOS the same reason, and neither may block CAMERA.
  expect(cameraOptions?.cameraPermission).toContain("take photos");
  expect(getPluginOptions(config, "expo-image-picker")?.cameraPermission).toBe(
    cameraOptions?.cameraPermission,
  );
  expect(config.android?.blockedPermissions ?? []).not.toContain("android.permission.CAMERA");
});

it("enables iOS remote-notification background mode, safe local ATS, Android RECORD_AUDIO, and omits Clerk config", async () => {
  const config = await loadConfig("production");

  expect(config.ios?.infoPlist?.UIBackgroundModes).toEqual(
    expect.arrayContaining(["audio", "remote-notification"]),
  );

  const ats = config.ios?.infoPlist?.NSAppTransportSecurity as Record<string, unknown> | undefined;
  expect(ats).toBeDefined();
  expect(ats?.NSAllowsArbitraryLoads).toBeUndefined();
  expect(ats?.NSAllowsLocalNetworking).toBe(true);
  expect(ats?.NSAllowsArbitraryLoadsInWebContent).toBe(true);
  expect(ats?.NSExceptionDomains).toEqual({
    "ts.net": {
      NSIncludesSubdomains: true,
      NSExceptionAllowsInsecureHTTPLoads: true,
    },
  });

  const audioOptions = getPluginOptions(config, "expo-audio");
  expect(audioOptions?.recordAudioAndroid).toBe(true);
  expect(config.android?.permissions).toContain("android.permission.RECORD_AUDIO");

  const pluginNames = (config.plugins ?? []).map((entry) =>
    Array.isArray(entry) ? entry[0] : entry,
  );
  expect(pluginNames).not.toContain("@clerk/expo");
  expect(config.ios?.associatedDomains).toBeUndefined();
  const extra = config.extra as Record<string, unknown> | undefined;
  expect(extra?.clerk).toBeUndefined();
  for (const key of Object.keys(extra ?? {})) {
    expect(key).not.toMatch(/CLERK/i);
  }
});

it("ships an App Store Connect compliant opaque 1024x1024 RGB iOS icon PNG", () => {
  const iconPath = path.resolve(import.meta.dirname, "../../assets/goat2/goat2-ios-1024.png");
  const buffer = fs.readFileSync(iconPath);

  const pngSignature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  expect(buffer.subarray(0, 8).equals(pngSignature)).toBe(true);

  let offset = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = -1;
  const chunkTypes: string[] = [];

  while (offset + 12 <= buffer.length) {
    const length = buffer.readUInt32BE(offset);
    const type = buffer.subarray(offset + 4, offset + 8).toString("ascii");
    chunkTypes.push(type);

    if (type === "IHDR") {
      const ihdr = buffer.subarray(offset + 8, offset + 8 + length);
      width = ihdr.readUInt32BE(0);
      height = ihdr.readUInt32BE(4);
      bitDepth = ihdr[8] ?? 0;
      colorType = ihdr[9] ?? -1;
    }

    offset += 12 + length;
  }

  expect(width).toBe(1024);
  expect(height).toBe(1024);
  expect(bitDepth).toBe(8);
  expect(colorType).toBe(2); // 8-bit RGB, no alpha channel
  expect(chunkTypes).not.toContain("tRNS");
});

it.each([undefined, "0", "true", "yes", ""])(
  "keeps Android sideload self-update OFF and blocks REQUEST_INSTALL_PACKAGES when GOAT_ANDROID_SELF_UPDATE=%j",
  async (flag) => {
    vi.stubEnv("GOAT_ANDROID_SELF_UPDATE", flag);
    const config = await loadConfig("production");
    const extra = config.extra as Record<string, unknown> | undefined;
    expect(extra?.androidSelfUpdateEnabled).toBe(false);
    expect(config.android?.permissions ?? []).not.toContain("android.permission.REQUEST_INSTALL_PACKAGES");
    expect(config.android?.blockedPermissions ?? []).toContain("android.permission.REQUEST_INSTALL_PACKAGES");
    expect(getPluginOptions(config, "./plugins/withAndroidSelfUpdate.cjs")).toEqual({ enabled: false });
  },
);

it("enables Android sideload self-update only when GOAT_ANDROID_SELF_UPDATE=1 on non-EAS-production builds", async () => {
  vi.stubEnv("GOAT_ANDROID_SELF_UPDATE", "1");
  vi.stubEnv("EAS_BUILD", "");
  vi.stubEnv("EAS_BUILD_PROFILE", "");
  const config = await loadConfig("production");
  const extra = config.extra as Record<string, unknown> | undefined;
  expect(extra?.androidSelfUpdateEnabled).toBe(true);
  expect(config.android?.blockedPermissions ?? []).not.toContain("android.permission.REQUEST_INSTALL_PACKAGES");
  expect(getPluginOptions(config, "./plugins/withAndroidSelfUpdate.cjs")).toEqual({ enabled: true });
});

it("refuses Android sideload self-update on EAS production builds even if GOAT_ANDROID_SELF_UPDATE=1", async () => {
  vi.stubEnv("GOAT_ANDROID_SELF_UPDATE", "1");
  vi.stubEnv("EAS_BUILD", "true");
  vi.stubEnv("EAS_BUILD_PROFILE", "production");
  const config = await loadConfig("production");
  const extra = config.extra as Record<string, unknown> | undefined;
  expect(extra?.androidSelfUpdateEnabled).toBe(false);
  expect(config.android?.blockedPermissions ?? []).toContain("android.permission.REQUEST_INSTALL_PACKAGES");
  expect(getPluginOptions(config, "./plugins/withAndroidSelfUpdate.cjs")).toEqual({ enabled: false });
});

it("ignores GOAT_ANDROID_SELF_UPDATE=1 when loaded by @expo/env from local .env files", async () => {
  vi.stubEnv("GOAT_ANDROID_SELF_UPDATE", "1");
  vi.stubEnv("__EXPO_ENV_LOADED", JSON.stringify(["GOAT_ANDROID_SELF_UPDATE"]));
  const config = await loadConfig("production");
  const extra = config.extra as Record<string, unknown> | undefined;
  expect(extra?.androidSelfUpdateEnabled).toBe(false);
  expect(config.android?.blockedPermissions ?? []).toContain("android.permission.REQUEST_INSTALL_PACKAGES");
  expect(getPluginOptions(config, "./plugins/withAndroidSelfUpdate.cjs")).toEqual({ enabled: false });
});

it.each([undefined, "1"])(
  "supports all four iPad orientations whether or not this is a capture build (GOAT_SHOWCASE_CAPTURE_BUILD=%j)",
  async (capture) => {
    vi.stubEnv("GOAT_SHOWCASE_CAPTURE_BUILD", capture);
    const config = await loadConfig("development");
    expect(config.ios?.supportsTablet).toBe(true);
    expect(config.ios?.infoPlist?.["UISupportedInterfaceOrientations~ipad"]).toEqual([
      "UIInterfaceOrientationPortrait",
      "UIInterfaceOrientationPortraitUpsideDown",
      "UIInterfaceOrientationLandscapeLeft",
      "UIInterfaceOrientationLandscapeRight",
    ]);
    // iPhone keeps its own list; only capture builds give up iPad multitasking.
    expect(config.ios?.infoPlist?.UISupportedInterfaceOrientations).toEqual([
      "UIInterfaceOrientationPortrait",
      "UIInterfaceOrientationLandscapeLeft",
      "UIInterfaceOrientationLandscapeRight",
    ]);
    expect(config.ios?.requireFullScreen).toBe(capture === "1");
  },
);
