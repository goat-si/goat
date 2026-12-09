import { describe, expect, it } from "vitest";
import { derivePenMachineSlug, isValidPenMachineName } from "./machineSlug.ts";

describe("machineSlug", () => {
  it("romanizes Korean Hangul names into valid Pen ASCII slugs", () => {
    const slug = derivePenMachineSlug("운동박스");
    expect(slug).toBe("undongbakseu");
    expect(isValidPenMachineName(slug!)).toBe(true);
    expect(derivePenMachineSlug("주니의 맥미니")).toBe("juniui-maekmini");
  });

  it("normalizes spaces, uppercase, apostrophes, accents, and .local suffixes", () => {
    expect(derivePenMachineSlug("Jun's MacBook Pro")).toBe("juns-macbook-pro");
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
