import { describe, expect, it } from "vitest";
import { formatProviderSkillDisplayName, matchInlineSkills } from "./inlineSkills.ts";

describe("formatProviderSkillDisplayName", () => {
  it.each([
    ["mca_lab_status", "mca_lab_status"],
    ["frontend-design:frontend-design", "frontend-design:frontend-design"],
    ["superpowers:brainstorming", "superpowers:brainstorming"],
    ["DesignSync", "DesignSync"],
  ])("shows %s as its skill name when the provider sets no display name", (name, label) => {
    expect(formatProviderSkillDisplayName({ name })).toBe(label);
  });

  it("prefers the trimmed provider display name", () => {
    expect(formatProviderSkillDisplayName({ name: "gh-fix-ci", displayName: " Fix CI " })).toBe("Fix CI");
  });

  it.each([null, undefined, "", "   "])("falls back to the name for display name %j", (displayName) => {
    expect(formatProviderSkillDisplayName({ name: "gh-fix-ci", displayName })).toBe("gh-fix-ci");
  });
});

describe("matchInlineSkills", () => {
  it("preserves offsets, skill identity, first-name precedence, and unknown tokens", () => {
    const first = { name: "design", displayName: "Design" };
    const duplicate = { name: "design", displayName: "Other design" };
    const namespaced = { name: "pdf:pdf" };
    const matches = [...matchInlineSkills("Use $design then $missing and $pdf:pdf, $pdf:pdf $design", [first, duplicate, namespaced])];
    expect(matches).toEqual([
      { start: 4, end: 11, skill: first, rawText: "$design" },
      { start: 40, end: 48, skill: namespaced, rawText: "$pdf:pdf" },
      { start: 49, end: 56, skill: first, rawText: "$design" },
    ]);
    expect(matches[0]?.skill).toBe(first);
    expect(matches[2]?.skill).toBe(first);
  });

  const skills = [{ name: "deploy" }, { name: "5k" }, { name: "1e6" }, { name: "v2" }, { name: "a_b-c:d" }];
  it.each([
    ["$deploy", [[0, 7]]],
    ["€deploy and ₩deploy", [[0, 7], [12, 19]]],
    ["\t$deploy\n", [[1, 8]]],
    ["pay $5k now", []],
    ["pay $1e6 now", []],
    ["ship $v2 then $a_b-c:d", [[5, 8], [14, 22]]],
    ["x$deploy", []],
    ["$deploy,", []],
    ["$$deploy", []],
    ["", []],
  ] as const)("finds %j at %j", (text, ranges) => {
    expect([...matchInlineSkills(text, skills)].map((m) => [m.start, m.end])).toEqual(ranges);
  });
});
