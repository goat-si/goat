import { describe, expect, it } from "vitest";
import {
  driverToUsageProviderKind,
  inferDriverFromInstanceId,
  isLimitReportingDriver,
} from "./drivers.ts";

describe("drivers", () => {
  it("maps known drivers and guards prototype keys", () => {
    expect(driverToUsageProviderKind("codex")).toBe("codex");
    expect(driverToUsageProviderKind("claudeAgent")).toBe("claude");
    expect(driverToUsageProviderKind("claude")).toBe("claude");
    expect(driverToUsageProviderKind("antigravity")).toBe("antigravity");
    expect(driverToUsageProviderKind("unknown-driver")).toBeNull();

    // Prototype keys must never match
    expect(driverToUsageProviderKind("toString")).toBeNull();
    expect(driverToUsageProviderKind("constructor")).toBeNull();
    expect(driverToUsageProviderKind("__proto__")).toBeNull();
    expect(driverToUsageProviderKind("hasOwnProperty")).toBeNull();
  });

  it("identifies limit-reporting drivers accurately", () => {
    for (const driver of [
      "codex",
      "claudeAgent",
      "claude",
      "antigravity",
      "grok",
      "cursor",
      "opencode",
    ]) {
      expect(isLimitReportingDriver(driver)).toBe(true);
    }

    for (const nonReporting of [
      "acpRegistry",
      "pi",
      "muse",
      "omo",
      "custom",
      "toString",
      "constructor",
    ]) {
      expect(isLimitReportingDriver(nonReporting)).toBe(false);
    }
  });

  it("infers drivers from instance ids", () => {
    expect(inferDriverFromInstanceId("codex")).toBe("codex");
    expect(inferDriverFromInstanceId("codex-work")).toBe("codex");
    expect(inferDriverFromInstanceId("codex:alt")).toBe("codex");
    expect(inferDriverFromInstanceId("claudeAgent")).toBe("claudeAgent");
    expect(inferDriverFromInstanceId("claude-personal")).toBe("claudeAgent");
    expect(inferDriverFromInstanceId("antigravity-main")).toBe("antigravity");
    expect(inferDriverFromInstanceId("cursor-pro")).toBe("cursor");
    expect(inferDriverFromInstanceId("grok-1")).toBe("grok");
    expect(inferDriverFromInstanceId("opencode")).toBe("opencode");
    expect(inferDriverFromInstanceId("pi")).toBe("pi");
    expect(inferDriverFromInstanceId("pi-dev")).toBe("pi");
    expect(inferDriverFromInstanceId("pi:1")).toBe("pi");
    expect(inferDriverFromInstanceId("pilot-agent")).toBe("pilot-agent");
    expect(inferDriverFromInstanceId("muse-main")).toBe("muse");
    expect(inferDriverFromInstanceId("omo-main")).toBe("omo");
    expect(inferDriverFromInstanceId("acp-custom")).toBe("acpRegistry");
    expect(inferDriverFromInstanceId("aside")).toBe("aside");
    expect(inferDriverFromInstanceId("aside-2")).toBe("aside");
    expect(inferDriverFromInstanceId("fx-2")).toBe("fx");
    expect(inferDriverFromInstanceId("claude-cloud-1")).toBe("claudeCloud");
    expect(inferDriverFromInstanceId("devinCloud-1")).toBe("devinCloud");
    expect(inferDriverFromInstanceId("custom-engine")).toBe("custom-engine");
  });
});
