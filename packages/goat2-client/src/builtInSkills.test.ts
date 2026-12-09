import { describe, expect, it } from "vitest";
import type { BuiltInSkillName } from "@goat2/contracts-rs";
import {
  BUILT_IN_SKILLS,
  isBuiltInSkillName,
  isMessageInvocableBuiltInSkill,
} from "./builtInSkills.ts";

describe("built-in skill registry", () => {
  it("lists every generated BuiltInSkillName once, in Rust enum order", () => {
    const names: BuiltInSkillName[] = BUILT_IN_SKILLS.map((spec) => spec.name);
    expect(names).toEqual([
      "computer-use",
      "browser",
      "screen-code",
      "goat-discipline",
      "goat-docs",
      "code-mode",
      "phone-use",
      "artifacts",
    ]);
  });

  it("marks capability skills and $-named skills like the host", () => {
    const kinds = Object.fromEntries(BUILT_IN_SKILLS.map((s) => [s.name, [s.capability, s.named]]));
    expect(kinds).toEqual({
      "computer-use": [true, false],
      browser: [true, false],
      "screen-code": [true, false],
      "goat-discipline": [false, true],
      "goat-docs": [false, true],
      "code-mode": [true, false],
      "phone-use": [true, true],
      artifacts: [true, false],
    });
  });

  it("recognizes known names and rejects others", () => {
    expect(isBuiltInSkillName("goat-docs")).toBe(true);
    expect(isBuiltInSkillName("code-mode")).toBe(true);
    expect(isBuiltInSkillName("future-skill")).toBe(false);
    expect(isBuiltInSkillName("toString")).toBe(false);
    expect(isBuiltInSkillName("")).toBe(false);
  });

  it("lets only named skills be invoked from a message", () => {
    const invocable = BUILT_IN_SKILLS.filter((s) => isMessageInvocableBuiltInSkill(s.name)).map((s) => s.name);
    expect(invocable).toEqual(["goat-discipline", "goat-docs", "phone-use"]);
    expect(isMessageInvocableBuiltInSkill("future-skill")).toBe(false);
  });
});
