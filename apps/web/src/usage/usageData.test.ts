import { describe, expect, it } from "vitest";
import { asV1DriverKind, driverDisplayLabel, inferDriverFromInstanceId } from "./usageData.ts";

describe("usageData driver projection", () => {
  it("preserves aside as a first-class v1 driver kind instead of falling back to acpRegistry", () => {
    expect(asV1DriverKind("aside")).toBe("aside");
    expect(asV1DriverKind("grok")).toBe("grok");
    expect(asV1DriverKind("devinCloud")).toBe("devinCloud");
    expect(asV1DriverKind("claudeCloud")).toBe("claudeCloud");
    expect(asV1DriverKind("toString")).toBe("acpRegistry");
    expect(asV1DriverKind("constructor")).toBe("acpRegistry");
  });

  it("formats display labels and infers drivers for aside, fx, acpRegistry, claudeCloud, and devinCloud", () => {
    expect(driverDisplayLabel("aside")).toBe("Aside");
    expect(driverDisplayLabel("claudeCloud")).toBe("Claude Cloud");
    expect(driverDisplayLabel("devinCloud")).toBe("Devin Cloud");
    expect(driverDisplayLabel("devin")).toBe("Devin Cloud");
    expect(driverDisplayLabel("fx")).toBe("fx");
    expect(driverDisplayLabel("acpRegistry")).toBe("ACP Registry");
    expect(inferDriverFromInstanceId("aside-2")).toBe("aside");
    expect(inferDriverFromInstanceId("fx-2")).toBe("fx");
    expect(inferDriverFromInstanceId("claude-cloud-1")).toBe("claudeCloud");
    expect(inferDriverFromInstanceId("devinCloud-1")).toBe("devinCloud");
  });
});
