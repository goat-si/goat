import { describe, expect, it } from "vitest";
import { derivePenMachineSlug, isValidPenMachineName } from "./machineSlug.ts";

describe("machineSlug", () => {
  it("normalizes long names and surrogate characters without changing slug limits", () => {
    expect(derivePenMachineSlug("가😀\ud800나\udc00")).toBe("ga-na");
    expect(derivePenMachineSlug("가".repeat(100_000))).toBe("ga".repeat(16));
    expect(derivePenMachineSlug("")).toBeNull();
  });
  it("romanizes Korean Hangul names into valid Pen ASCII slugs", () => {
    const slug = derivePenMachineSlug("운동박스");
    expect(slug).toBe("undongbakseu");
    expect(isValidPenMachineName(slug!)).toBe(true);
    expect(derivePenMachineSlug("작업실 맥미니")).toBe("jakeopsil-maekmini");
  });

  it("normalizes spaces, uppercase, apostrophes, accents, and .local suffixes", () => {
    expect(derivePenMachineSlug("Alex's MacBook Pro")).toBe("alexs-macbook-pro");
    expect(derivePenMachineSlug("Café Studio.local")).toBe("cafe-studio");
    expect(derivePenMachineSlug("  ---Work_01---  ")).toBe("work_01");
  });

  it("caps length at 32 characters and returns null for unconvertible symbols", () => {
    const long = derivePenMachineSlug("a".repeat(45));
    expect(long).toHaveLength(32);
    expect(derivePenMachineSlug("   ###   ")).toBeNull();
    expect(derivePenMachineSlug("")).toBeNull();
  });
});
