import { describe, expect, it } from "vitest";
import {
  DEFAULT_FAKE_COMPOSER_SKILLS,
  DEFAULT_FAKE_DESKTOP_APPS,
  composerSkillToWire,
  parseComposerSkillCatalog,
  parseComputerUseTargets,
} from "./composerCatalogRpc.ts";

describe("parseComposerSkillCatalog", () => {
  it("keeps only user-invocable enabled skills, prefers the slug and normalizes sources", () => {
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
        { pickBehavior: "skill-chip", name: "nowhere", source: "agents", path: "/x" },
      ],
    });
  });

  it("still drops an entry that names no source at all", () => {
    expect(parseComposerSkillCatalog({ skills: [{ name: "a", path: "/a" }, { name: "b", source: " ", path: "/b" }] })?.skills).toEqual([]);
  });

  it("reads harness metadata, without blanks, repeats or the skill's own harness", () => {
    const [skill] = parseComposerSkillCatalog({
      skills: [
        { name: "lint", source: "agents", path: "/g/lint", harnessId: " grok ", alsoInHarnesses: ["pi", "PI", "", 7, "grok", "opencode"] },
      ],
    })?.skills ?? [];
    expect(skill).toMatchObject({ source: "agents", harnessId: "grok", alsoInHarnesses: ["pi", "opencode"] });
  });

  it("bounds harness metadata from the wire", () => {
    const [skill] = parseComposerSkillCatalog({
      skills: [
        {
          name: "lint",
          source: "agents",
          path: "/g/lint",
          harnessId: "x".repeat(65),
          alsoInHarnesses: ["y".repeat(65), ...Array.from({ length: 100 }, (_, i) => `harness-${i}`)],
        },
      ],
    })?.skills ?? [];
    expect(skill).not.toHaveProperty("harnessId");
    expect(skill?.alsoInHarnesses).toHaveLength(32);
    expect(skill?.alsoInHarnesses?.[0]).toBe("harness-0");
  });

  it("keeps same-named skills of two harnesses that both travel as agents", () => {
    const catalog = parseComposerSkillCatalog({
      skills: [
        { name: "lint", source: "agents", path: "/g/lint", realpath: "/g/lint", harnessId: "grok" },
        { name: "lint", source: "agents", path: "/p/lint", realpath: "/p/lint", harnessId: "pi" },
      ],
    });
    expect(catalog?.skills.map((s) => s.harnessId)).toEqual(["grok", "pi"]);
  });

  it("keeps skills apart when a colon falls in the harness id of one and the name of the other", () => {
    const catalog = parseComposerSkillCatalog({
      skills: [
        { name: "b:lint", source: "agents", path: "/1", harnessId: "a" },
        { name: "lint", source: "agents", path: "/2", harnessId: "a:b" },
      ],
    });
    expect(catalog?.skills.map((s) => s.name)).toEqual(["b:lint", "lint"]);
  });

  it("records the other harness when one physical skill is listed twice", () => {
    const catalog = parseComposerSkillCatalog({
      skills: [
        { name: "lint", source: "agents", path: "/g/lint", realpath: "/real/lint", harnessId: "grok" },
        { name: "lint", source: "agents", path: "/p/lint", realpath: "/real/lint", harnessId: "pi", alsoInHarnesses: ["grok", "omp"] },
      ],
    });
    expect(catalog?.skills).toHaveLength(1);
    expect(catalog?.skills[0]).toMatchObject({ harnessId: "grok", alsoInHarnesses: ["omp", "pi"] });
  });

  it("writes harness metadata back to the wire", () => {
    const wire = { name: "lint", slug: "lint", scope: "agents", enabled: true, source: "agents", path: "/g/lint", harnessId: "grok", alsoInHarnesses: ["pi"] };
    const [skill] = parseComposerSkillCatalog({ skills: [wire] })?.skills ?? [];
    expect(skill && composerSkillToWire(skill)).toEqual(wire);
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
