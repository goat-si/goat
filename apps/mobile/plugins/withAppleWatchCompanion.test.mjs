import * as NodeModule from "node:module";
import { describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const withAppleWatchCompanion = require("./withAppleWatchCompanion.cjs");

function baseConfig(overrides = {}) {
  return {
    name: "GOAT 2",
    slug: "goat2",
    ios: {
      bundleIdentifier: "si.goat.mobile",
      infoPlist: {},
      entitlements: {},
    },
    extra: {
      iosPersonalTeamBuild: false,
    },
    ...overrides,
  };
}

describe("withAppleWatchCompanion config plugin", () => {
  it("is a complete no-op when disabled or omitted so existing builds never break", () => {
    const input = baseConfig();
    const outDefault = withAppleWatchCompanion(structuredClone(input));
    const outExplicitOff = withAppleWatchCompanion(structuredClone(input), { enabled: false });

    expect(outDefault).toEqual(input);
    expect(outExplicitOff).toEqual(input);
  });

  it("stays disabled on iOS Personal Team builds even when enabled is passed", () => {
    const input = baseConfig({ extra: { iosPersonalTeamBuild: true } });
    const out = withAppleWatchCompanion(structuredClone(input), { enabled: true });

    expect(out).toEqual(input);
  });

  it("configures companion bundle metadata and App Group idempotently when opted in", () => {
    const once = withAppleWatchCompanion(baseConfig(), { enabled: true });
    expect(once.ios.infoPlist.GoatWatchCompanionEnabled).toBe(true);
    expect(once.ios.infoPlist.GoatWatchCompanionBundleIdentifier).toBe(
      "si.goat.mobile.watchkitapp",
    );
    expect(once.ios.entitlements["com.apple.security.application-groups"]).toEqual([
      "group.si.goat.mobile",
    ]);

    const twice = withAppleWatchCompanion(structuredClone(once), { enabled: true });
    expect(twice.ios.entitlements["com.apple.security.application-groups"]).toEqual([
      "group.si.goat.mobile",
    ]);
  });
});
