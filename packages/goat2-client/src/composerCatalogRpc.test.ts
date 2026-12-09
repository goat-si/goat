import { describe, expect, it } from "vitest";
import {
  DEFAULT_FAKE_COMPOSER_SKILLS,
  DEFAULT_FAKE_DESKTOP_APPS,
  composerSkillToWire,
  parseComposerSkillCatalog,
  parseComputerUseTargets,
} from "./composerCatalogRpc.ts";

describe("parseComposerSkillCatalog", () => {
  it("keeps only user-invocable enabled skills, prefers the slug and normalizes built-in sources", () => {
    const catalog = parseComposerSkillCatalog(
      {
        globalSkills: {
          skills: [
            { name: "Review PR", slug: "goat:review-pr", source: "goat", path: "/g/SKILL.md" },
            { name: "off", source: "codex", path: "/c", enabled: false },
            { name: "model-only", source: "codex", path: "/m", userInvocable: false },
            { name: "docs", scope: "built_in", path: "goat:builtin/docs" },
            { name: "nowhere", source: "mars", path: "/x" },
          ],
        },
      },
      "/repo",
    );
    expect(catalog).toEqual({
      cwd: "/repo",
      skills: [
        { pickBehavior: "skill-chip", name: "goat:review-pr", source: "goat", path: "/g/SKILL.md" },
        { pickBehavior: "skill-chip", name: "docs", source: "builtIn", path: "goat:builtin/docs" },
      ],
    });
  });

  it("keeps same-named skills from different harnesses and merges one physical skill seen twice", () => {
    const catalog = parseComposerSkillCatalog({
      skills: [
        { name: "lint", source: "codex", path: "/c/lint", realpath: "/real/lint", aliases: ["l"] },
        { name: "lint", source: "claude", path: "/cl/lint", realpath: "/real/lint", aliases: ["L", "lnt"] },
        { name: "lint", source: "antigravity", path: "/a/lint" },
      ],
    });
    expect(catalog?.skills.map((s) => s.source)).toEqual(["codex", "antigravity"]);
    expect(catalog?.skills[0]).toMatchObject({ aliases: ["l", "lnt"], alsoIn: ["claude"], shadowed: ["claude"] });
  });

  it("returns null for a reply without a skills list", () => {
    expect(parseComposerSkillCatalog({ globalSkills: {} })).toBeNull();
    expect(parseComposerSkillCatalog("nope")).toBeNull();
  });

  it("reads back every default fake skill it writes to the wire (the wire has no shadowed list, only alsoIn)", () => {
    const parsed = parseComposerSkillCatalog({ globalSkills: { skills: DEFAULT_FAKE_COMPOSER_SKILLS.map(composerSkillToWire) } });
    expect(parsed?.skills.map((s) => [s.name, s.source, s.alsoIn ?? [], s.description])).toEqual(
      DEFAULT_FAKE_COMPOSER_SKILLS.map((s) => [s.name, s.source, s.alsoIn ?? [], s.description]),
    );
  });
});

describe("parseComputerUseTargets", () => {
  it("maps the fake desktop listing to available targets with string window ids and parsed times", () => {
    const targets = parseComputerUseTargets({ desktopApps: DEFAULT_FAKE_DESKTOP_APPS });
    expect(targets?.status).toBe("available");
    expect(targets?.apps).toHaveLength(DEFAULT_FAKE_DESKTOP_APPS.apps.length);
    const chrome = targets?.apps.find((a) => a.bundleId === "com.google.Chrome");
    expect(chrome?.windows?.map((w) => w.windowId)).toEqual(["201", "202"]);
    expect(chrome?.lastUsedAt).toBe(Date.parse("2026-12-01T09:30:00Z"));
    expect(targets?.apps.find((a) => a.bundleId === "com.microsoft.VSCode")?.frontmostBeforeGoat).toBe(true);
  });

  it("turns a typed reason or Computer use off into the inline notice and keeps the listed apps", () => {
    const app = { id: "com.a", name: "A", running: false };
    expect(parseComputerUseTargets({ apps: [app], computerUseEnabled: false })).toEqual({
      status: "unavailable",
      reason: "Computer use is off. Turn it on in Settings to mention apps.",
      settingsAction: "computer_use_disabled",
      apps: [{ bundleId: "com.a", name: "A", running: false }],
    });
    expect(parseComputerUseTargets({ apps: [], computerUseEnabled: true, unavailableReason: "newer_reason" })).toMatchObject({
      reason: "Computer use is unavailable on this host.",
      settingsAction: "newer_reason",
    });
  });

  it("drops nameless apps and rejects a listing without the enabled flag", () => {
    expect(parseComputerUseTargets({ apps: [{ id: "x" }, { name: "only name" }], computerUseEnabled: true })?.apps).toEqual([]);
    expect(parseComputerUseTargets({ apps: [] })).toBeNull();
  });
});
