// inlineSkills.ts: GOAT 1's cases (packages/v1/shared/src/inlineSkills.test.ts), token edges, and a parity sweep
// comparing the local copy with the GOAT 1 module.
import * as v1 from "@goat/shared/inlineSkills";
import { describe, expect, it } from "vitest";
import { formatProviderSkillDisplayName, matchInlineSkills } from "./inlineSkills";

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
  it("preserves offsets, skill identity, first-name precedence, and unknown tokens (GOAT 1 case)", () => {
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

  it("matches GOAT 1 over generated text", () => {
    const pieces = ["$deploy", "$Deploy", "$5k", "$5_000", "$1e6", "$1E6x", "$v2", "€a_b-c:d", "$-x", "$:a", "$x", "₿deploy", "$deploy.", "word", " ", "  ", "\n", "\t", "$", "é"];
    const named = [{ name: "deploy", displayName: "Deploy" }, { name: "Deploy" }, { name: "5_000" }, { name: "1E6x" }, { name: "x" }, { name: "deploy" }];
    let seed = 7;
    const next = () => ((seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648) / 2_147_483_648);
    for (let i = 0; i < 3_000; i += 1) {
      let text = "";
      const length = Math.floor(next() * 9);
      for (let j = 0; j < length; j += 1) text += pieces[Math.floor(next() * pieces.length)];
      expect([...matchInlineSkills(text, named)], text).toEqual([...v1.matchInlineSkills(text, named)]);
    }
  });
});
