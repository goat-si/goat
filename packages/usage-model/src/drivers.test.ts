import { describe, expect, it } from "vitest";
import {
  DRIVER_TO_USAGE_KIND,
  driverDisplayLabel,
  driverToUsageProviderKind,
  inferDriverFromInstanceId,
  isLimitReportingDriver,
  LIMIT_REPORTING_DRIVERS,
  PROVIDER_DRIVER_KINDS,
  PROVIDER_LABELS,
  PROVIDER_ORDER,
  providerOrderRank,
} from "./drivers.ts";

describe("drivers", () => {
  it("defines canonical provider order, labels, and driver kinds", () => {
    expect(PROVIDER_ORDER).toEqual([
      "codex",
      "claude",
      "grok",
      "cursor",
      "opencode",
      "antigravity",
      "pi",
      "omo",
      "muse",
    ]);
    expect(PROVIDER_LABELS.codex).toBe("Codex");
    expect(PROVIDER_LABELS.claude).toBe("Claude Code");
    expect(PROVIDER_LABELS.grok).toBe("Grok Build");
    expect(PROVIDER_LABELS.cursor).toBe("Cursor");
    expect(PROVIDER_LABELS.opencode).toBe("OpenCode");
    expect(PROVIDER_LABELS.antigravity).toBe("Antigravity");
    expect(PROVIDER_LABELS.pi).toBe("Pi");
    expect(PROVIDER_LABELS.omo).toBe("OmO");
    expect(PROVIDER_LABELS.muse).toBe("Muse Code");

    expect(PROVIDER_DRIVER_KINDS.claude).toBe("claudeAgent");
    expect(PROVIDER_DRIVER_KINDS.codex).toBe("codex");
    expect(DRIVER_TO_USAGE_KIND.get("claudeAgent")).toBe("claude");
    expect(DRIVER_TO_USAGE_KIND.get("claude")).toBe("claude");
  });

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
      expect(LIMIT_REPORTING_DRIVERS.has(driver)).toBe(true);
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

  it("computes provider order rank and display labels", () => {
    expect(providerOrderRank("codex")).toBe(0);
    expect(providerOrderRank("claudeAgent")).toBe(1);
    expect(providerOrderRank("claude")).toBe(1);
    expect(providerOrderRank("muse")).toBe(PROVIDER_ORDER.length - 1);
    expect(providerOrderRank("acpRegistry")).toBe(PROVIDER_ORDER.length + 1);
    expect(providerOrderRank("toString")).toBe(PROVIDER_ORDER.length + 1);

    expect(driverDisplayLabel("claudeAgent")).toBe("Claude Code");
    expect(driverDisplayLabel("codex")).toBe("Codex");
    expect(driverDisplayLabel("acpRegistry")).toBe("ACP Registry");
    expect(driverDisplayLabel("aside")).toBe("Aside");
    expect(driverDisplayLabel("claudeCloud")).toBe("Claude Cloud");
    expect(driverDisplayLabel("devinCloud")).toBe("Devin Cloud");
    expect(driverDisplayLabel("devin")).toBe("Devin Cloud");
    expect(driverDisplayLabel("fx")).toBe("fx");
    expect(driverDisplayLabel("toString")).toBe("toString");
    expect(driverDisplayLabel("constructor")).toBe("constructor");
  });
});
