// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import type { ComposerSkillTriggerItem } from "./composerSkillSlashSources.ts";
import { draftHasSkill, parsePinnedSkills, pinnedSkillsFor, pinnedSkillStore, promotePinnedSkills, togglePinnedSkill } from "./pinnedSkills.ts";

const KEY = "goat2.composer.pinnedSkills.v1";
const skill = (name: string): ComposerSkillTriggerItem => ({
  id: "skill:global:" + name, kind: "skill", category: "Global & Workspace", name, displayName: name.toUpperCase(), sourceKind: "goat", label: name, description: "",
});
const pin = (name: string) => ({ id: "skill:global:" + name, name, label: name.toUpperCase() });

beforeEach(() => {
  localStorage.removeItem(KEY);
  window.dispatchEvent(new StorageEvent("storage", { key: KEY, newValue: null }));
});

describe("pinned skills", () => {
  it("pins, unpins and refuses a fourth", () => {
    expect(["a", "b", "c"].map((n) => togglePinnedSkill(skill(n)))).toEqual(["pinned", "pinned", "pinned"]);
    expect(togglePinnedSkill(skill("d"))).toBe("full");
    expect(pinnedSkillStore.get().map((p) => p.name)).toEqual(["a", "b", "c"]);
    expect(togglePinnedSkill(skill("b"))).toBe("unpinned");
    expect(togglePinnedSkill(skill("d"))).toBe("pinned");
    expect(pinnedSkillStore.get()).toEqual([pin("a"), pin("c"), pin("d")]);
  });

  it("reads only well-formed pins, each once, at most three", () => {
    expect(parsePinnedSkills([pin("a"), pin("a"), { id: 1 }, null, pin("b"), pin("c"), pin("d")])).toEqual([pin("a"), pin("b"), pin("c")]);
    expect(parsePinnedSkills({ a: 1 })).toEqual([]);
  });

  it("puts pinned skills in their own group first, in pin order, and leaves a typed query alone", () => {
    const command = { id: "slash:model", kind: "slash-command", category: "Commands", command: "model", label: "/model", description: "" } as const;
    const items = [command, skill("a"), skill("b"), skill("c")];
    const pins = [pin("c"), pin("a"), pin("gone")];
    const rows = promotePinnedSkills(items, pins, "");
    expect(rows.map((r) => [r.category, r.id])).toEqual([
      ["Pinned", "skill:global:c"], ["Pinned", "skill:global:a"], ["Commands", "slash:model"], ["Global & Workspace", "skill:global:b"],
    ]);
    expect(promotePinnedSkills(items, pins, "mod")).toBe(items);
    expect(promotePinnedSkills(items, [], "")).toBe(items);
  });

  it("offers a chip only for a skill this thread has, and every pin while the list is unread", () => {
    expect(pinnedSkillsFor([pin("a"), pin("gone")], [skill("a")])).toEqual([pin("a")]);
    expect(pinnedSkillsFor([pin("a"), pin("gone")], null)).toEqual([pin("a"), pin("gone")]);
  });

  it("knows a skill already in the draft from one whose name only starts the same", () => {
    expect(draftHasSkill("$code-review check this", "$code-review")).toBe(true);
    expect(draftHasSkill("please $code-review-deep now", "$code-review")).toBe(false);
    expect(draftHasSkill("no skill here", "$code-review")).toBe(false);
  });
});
