import { describe, expect, it } from "vitest";
import { itemsMayNameSkills } from "./messageSkills.ts";

const items = (...texts: string[]) => texts.map((text) => ({ item: { type: "user_message", text } }));

describe("itemsMayNameSkills", () => {
  it("loads the catalog for a $skill, also inside emphasis", () => {
    expect(itemsMayNameSkills(items("Run $cxc-loop now"))).toBe(true);
    expect(itemsMayNameSkills(items("Run **$cxc-loop**"))).toBe(true);
    expect(itemsMayNameSkills(items("*$cxc-loop*"))).toBe(true);
  });

  it("skips prices and threads that name no skill", () => {
    expect(itemsMayNameSkills(items("It costs $5 or $12.50.", "plain text"))).toBe(false);
    expect(itemsMayNameSkills(items("a$b"))).toBe(false);
  });
});
