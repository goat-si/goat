import { describe, expect, it } from "vitest";
import type { ProviderWireUsage, ProviderUsageWindow } from "@goat2/contracts-rs";
import { selectUsage } from "./usageSelection.ts";

const window = (extra: Partial<ProviderUsageWindow> = {}): ProviderUsageWindow => ({ id: "primary", kind: "session", label: "Session", usedPercent: 0, ...extra });
const usage = (...windows: ProviderUsageWindow[]): ProviderWireUsage => ({ providerInstanceId: "codex", checkedAt: "2026-11-30T00:00:00Z", windows });

describe("selectUsage", () => {
  it("never reads Antigravity's Claude and GPT windows", () => {
    const claude = window({ id: "3p-weekly", kind: "weekly", label: "Claude and GPT models · Weekly", usedPercent: 96 });
    const gemini = window({ id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 14 });
    expect(selectUsage(usage(claude), "gemini-4-neon", undefined, "antigravity").state).toBe("unknown");
    expect(selectUsage(usage(gemini, claude), "gemini-4-neon", undefined, "antigravity")).toMatchObject({ state: "value", remainingPercent: 86 });
    expect(selectUsage(usage(claude), "gemini-4-neon", undefined, "codex")).toMatchObject({ state: "value", remainingPercent: 4 });
  });
  it.each([[0, 100, false], [79, 21, false], [80, 20, false], [81, 19, true], [100, 0, true], [99.5, 0.5, true]])("preserves remaining for %s used", (usedPercent, remainingPercent, low) => {
    expect(selectUsage(usage(window({ usedPercent })), "m")).toMatchObject({ state: "value", remainingPercent, low });
  });
  it("filters shared, exact and empty model lists and rejects multiple pools", () => {
    expect(selectUsage(usage(window({ modelIds: [] })), "m").state).toBe("unknown");
    expect(selectUsage(usage(window({ modelIds: ["m"] })), "m").state).toBe("value");
    expect(selectUsage(usage(window(), window({ id: "other", modelIds: ["m"] })), "m").state).toBe("unknown");
    expect(selectUsage(usage(window(), window({ id: "other", modelIds: ["x"] })), "m").state).toBe("value");
  });
  it("keeps explicit verdicts and individual absence distinct", () => {
    expect(selectUsage(usage(window({ usedPercent: 100 })), "m")).toMatchObject({ exhausted: null });
    expect(selectUsage(usage(window({ usedPercent: 100, exhausted: false })), "m")).toMatchObject({ exhausted: false });
    expect(selectUsage(usage(window({ id: "individual", usedPercent: 100 })), "m")).toMatchObject({ exhausted: null });
  });
  it("rejects invalid values and conservatively handles statuses", () => {
    expect(selectUsage(null, "m").state).toBe("unknown");
    for (const n of [NaN, Infinity, -1, 101]) expect(selectUsage(usage(window({ usedPercent: n })), "m").state).toBe("unknown");
    expect(selectUsage({ ...usage(window()), status: "unavailable" }, "m").state).toBe("unavailable");
    expect(selectUsage({ ...usage(window()), status: "future" }, "m").state).toBe("unknown");
    expect(selectUsage({ ...usage(window()), status: "stale" }, "m")).toMatchObject({ state: "value", stale: true });
  });
  it("retains past resets as stale and rejects invalid timestamps", () => {
    expect(selectUsage(usage(window({ resetsAt: "2020-01-01T00:00:00Z" })), "m", Date.parse("2026-01-01"))).toMatchObject({ state: "value", stale: true });
    expect(selectUsage({ ...usage(window({ resetsAt: "bad" })), checkedAt: "bad" }, "m")).toMatchObject({ checkedAt: null, resetsAt: null });
  });
});


describe("selection edge cases", () => {
  it.each(["session", "weekly", "monthly", "other", "future-kind"])("preserves kind %s", (kind) => {
    expect(selectUsage(usage(window({ kind })), "m")).toMatchObject({ state: "value", kind });
  });
  it.each([true, false, undefined])("preserves producer verdict %s", (exhausted) => {
    const verdict = exhausted === undefined ? {} : { exhausted };
    expect(selectUsage(usage(window({ usedPercent: 100, ...verdict })), "m").exhausted).toBe(exhausted ?? null);
    expect(selectUsage(usage(window({ id: "individual", usedPercent: 100, ...verdict })), "m").exhausted).toBe(exhausted ?? null);
  });
  it("never ranks pools, including ties and a spent non-exhausted individual", () => {
    const plan = window({ usedPercent: 20 });
    const individual = window({ id: "individual", usedPercent: 100, exhausted: false });
    for (const pair of [[plan, individual], [individual, plan], [plan, window({ id: "secondary", usedPercent: 20 })]]) {
      expect(selectUsage(usage(...pair), "m").state).toBe("unknown");
    }
  });
  it("rejects conflicting duplicate ids even when only one matches the model", () => {
    expect(selectUsage(usage(window(), window({ modelIds: ["other"], usedPercent: 30 })), "m").state).toBe("unknown");
  });
  it("rejects malformed windows without throwing or inventing verdicts", () => {
    for (const bad of [null, {}, { ...window(), modelIds: null }, { ...window(), exhausted: "false" }]) {
      expect(selectUsage(usage(bad as unknown as ProviderUsageWindow), "m").state).toBe("unknown");
    }
    expect(selectUsage({ ...usage(), windows: null } as unknown as ProviderWireUsage, "m").state).toBe("unknown");
  });
  it("keeps reset values at and after the deadline and handles missing times", () => {
    const reset = "2026-11-30T00:00:00Z";
    const input = usage(window({ usedPercent: 60, exhausted: true, resetsAt: reset }));
    expect(selectUsage(input, "m", Date.parse(reset) - 1)).toMatchObject({ stale: false, remainingPercent: 40, exhausted: true });
    expect(selectUsage(input, "m", Date.parse(reset))).toMatchObject({ stale: true, remainingPercent: 40, exhausted: true });
    expect(selectUsage(usage(window()), "m")).toMatchObject({ resetsAt: null, stale: false });
    expect(selectUsage(undefined, "m")).toMatchObject({ state: "unknown", checkedAt: null });
  });
});
