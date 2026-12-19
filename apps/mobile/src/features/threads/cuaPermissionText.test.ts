import { describe, expect, it } from "vite-plus/test";
import { seededTextCases } from "../../lib/linearRegexTestSupport";
import { hasCuaPermissionText } from "./cuaPermissionText";

const ORIGINAL =
  /accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation/i;

describe("linear CUA permission text matching", () => {
  it("matches the original regex on every alternative and near miss", () => {
    const fixed = [
      "", "Accessibility", "toolkit-accessibility", "screen recording", "SCREENRECORDING",
      "screen & recording", "screen and system audio recording", "screen andsystem audio recording",
      "screen\u00a0and\u2029recording", "screen and and recording", "screen system  audio recording",
      "computer use permission", "computer-use\tpermission", "computer  use permission",
      "helper did not respond", "helper didn't answer", "helper did  not\nrespond",
      "wayland portal", "WAYLAND___---portal", "desktop\r\nportal", "at-spi", "at spi",
      "uac secure desktop", "uac_-_secure\tdesktop", "secure\u3000desktop", "session 0",
      "session___0", "uia helper", "uia-_ helper", "ui\tautomation", "ui  automation",
      "unrelated permission request", "screen system audio", "computeruse permission",
    ];
    const seeded = seededTextCases(0x51ac09, "accessibilityscrenoputdm&'-_ 09\t\n\r\u00a0", 500);
    for (const text of [...fixed, ...seeded]) {
      expect(hasCuaPermissionText(text), JSON.stringify(text)).toBe(ORIGINAL.test(text));
    }
  });

  it("bounds separator scans without wall-clock assertions", () => {
    for (const text of ["screen" + " ".repeat(65_000) + "x", "screen ".repeat(10_000), "uac_".repeat(16_250)]) {
      const meter = { steps: 0 };
      hasCuaPermissionText(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(80 * text.length + 16);
    }
  });
});
