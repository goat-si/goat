// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import type { ComposerSkillTriggerItem } from "./composerSkillSlashSources.ts";
import {
  COMPOSER_PINNED_SKILLS_MAX,
  PINNED_SKILLS_MAX,
  draftHasSkill,
  parsePinnedSkills,
  pinnedSkillsFor,
  pinnedSkillStore,
  promotePinnedSkills,
  removeSkillFromDraftText,
  setShowPinnedSkillChips,
  showPinnedSkillChipsStore,
  togglePinnedSkill,
} from "./pinnedSkills.ts";

const KEY = "goat2.composer.pinnedSkills.v1";
const SHOW_KEY = "goat2.composer.showPinnedSkillChips.v1";
const skill = (name: string): ComposerSkillTriggerItem => ({
  id: "skill:global:" + name, kind: "skill", category: "Global & Workspace", name, displayName: name.toUpperCase(), sourceKind: "goat", label: name, description: "",
});
const pin = (name: string) => ({ id: "skill:global:" + name, name, label: name.toUpperCase() });

beforeEach(() => {
  localStorage.removeItem(KEY);
  localStorage.removeItem(SHOW_KEY);
  window.dispatchEvent(new StorageEvent("storage", { key: KEY, newValue: null }));
  window.dispatchEvent(new StorageEvent("storage", { key: SHOW_KEY, newValue: null }));
});

describe("pinned skills", () => {
  it("pins up to PINNED_SKILLS_MAX, unpins, and refuses beyond the limit", () => {
    const names = Array.from({ length: PINNED_SKILLS_MAX }, (_, idx) => `s${idx}`);
    expect(names.map((n) => togglePinnedSkill(skill(n)))).toEqual(names.map(() => "pinned"));
    expect(togglePinnedSkill(skill("overflow"))).toBe("full");
    expect(pinnedSkillStore.get().map((p) => p.name)).toEqual(names);
    expect(togglePinnedSkill(skill("s1"))).toBe("unpinned");
    expect(togglePinnedSkill(skill("overflow"))).toBe("pinned");
    expect(pinnedSkillStore.get().map((p) => p.name)).toEqual([...names.filter((n) => n !== "s1"), "overflow"]);
  });

  it("reads only well-formed pins, each once, bounded to PINNED_SKILLS_MAX", () => {
    const many = Array.from({ length: PINNED_SKILLS_MAX + 3 }, (_, idx) => pin(`p${idx}`));
    expect(parsePinnedSkills([pin("a"), pin("a"), { id: 1 }, null, pin("b")])).toEqual([pin("a"), pin("b")]);
    expect(parsePinnedSkills(many)).toHaveLength(PINNED_SKILLS_MAX);
    expect(parsePinnedSkills({ a: 1 })).toEqual([]);
  });

  it("puts pinned skills in their own group first for bare `/` and `/skill:`, and leaves typed queries alone", () => {
    const command = { id: "slash:model", kind: "slash-command", category: "Commands", command: "model", label: "/model", description: "" } as const;
    const items = [command, skill("a"), skill("b"), skill("c")];
    const pins = [pin("c"), pin("a"), pin("gone")];
    const rows = promotePinnedSkills(items, pins, "");
    expect(rows.map((r) => [r.category, r.id])).toEqual([
      ["Pinned", "skill:global:c"], ["Pinned", "skill:global:a"], ["Commands", "slash:model"], ["Global & Workspace", "skill:global:b"],
    ]);
    expect(promotePinnedSkills(items, pins, "skill:").map((r) => [r.category, r.id])).toEqual(rows.map((r) => [r.category, r.id]));
    expect(promotePinnedSkills(items, pins, "mod")).toBe(items);
    expect(promotePinnedSkills(items, [], "")).toBe(items);
  });

  it("offers at most 3 composer chips for skills this thread has, falling through unavailable pins", () => {
    expect(COMPOSER_PINNED_SKILLS_MAX).toBe(3);
    expect(pinnedSkillsFor([pin("a"), pin("gone"), pin("b"), pin("c"), pin("d")], [skill("a"), skill("b"), skill("c"), skill("d")])).toEqual([pin("a"), pin("b"), pin("c")]);
    expect(pinnedSkillsFor([pin("a"), pin("b"), pin("c"), pin("d")], null)).toEqual([pin("a"), pin("b"), pin("c")]);
  });

  it("persists the showPinnedSkillChips preference and defaults to true", () => {
    expect(showPinnedSkillChipsStore.get()).toBe(true);
    setShowPinnedSkillChips(false);
    expect(showPinnedSkillChipsStore.get()).toBe(false);
    expect(localStorage.getItem(SHOW_KEY)).toBe("false");
    setShowPinnedSkillChips(true);
    expect(showPinnedSkillChipsStore.get()).toBe(true);
  });

  it("detects and removes exact skill tokens without touching longer or dotted names", () => {
    expect(draftHasSkill("$code-review check this", "$code-review")).toBe(true);
    expect(draftHasSkill("please $code-review-deep now", "$code-review")).toBe(false);
    expect(draftHasSkill("typed $goat:review.pr now", "$goat:review")).toBe(false);
    expect(draftHasSkill("run $goat:review, ok", "$goat:review")).toBe(true);
    expect(draftHasSkill("inline `$goat:review` code", "$goat:review")).toBe(false);
    expect(draftHasSkill("```\necho $goat:review\n```", "$goat:review")).toBe(false);
    expect(removeSkillFromDraftText("$code-review check this", "$code-review")).toBe("check this");
    expect(removeSkillFromDraftText("check $code-review please", "$code-review")).toBe("check please");
    expect(removeSkillFromDraftText("check $code-review", "$code-review")).toBe("check");
    expect(removeSkillFromDraftText("typed $goat:review.pr now", "$goat:review")).toBe("typed $goat:review.pr now");
    expect(removeSkillFromDraftText("run $goat:review, ok", "$goat:review")).toBe("run, ok");
    expect(removeSkillFromDraftText("inline `$goat:review` code", "$goat:review")).toBe("inline `$goat:review` code");
    expect(removeSkillFromDraftText("```\necho $goat:review\n```", "$goat:review")).toBe("```\necho $goat:review\n```");
  });
});
