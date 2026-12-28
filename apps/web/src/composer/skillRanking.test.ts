import { describe, expect, it } from "vitest";
import { type ComposerSkillEntry, parseComposerSkillCatalog } from "@goat2/client";
import { resolveActiveHarness, skillAlternates, skillItemIdForCatalogEntry, skillPlace } from "./skillHarness.ts";
import { mergeCatalogAndProviderSkills, prepareSkillsForActiveHarness, rankSkillsTwoZone } from "./skillRanking.ts";

const FIXED_NOW = Date.parse("2026-12-01T12:00:00Z");

/** Realistic multi-harness skill inventory matching real user setups (Antigravity + Codex + Claude + Agents + Workspace + Built-in). */
const REALISTIC_CATALOG: ReadonlyArray<ComposerSkillEntry> = [
  // Global & Workspace (Zone 1 tier 0)
  {
    name: "workspace-lint",
    displayName: "Workspace Lint",
    description: "Run repository typecheck and static ratchets",
    source: "workspace",
    path: "/repo/.agents/skills/workspace-lint/SKILL.md",
  },
  {
    name: "goat:review-pr",
    displayName: "Review PR",
    description: "Review pull request diffs with GOAT checklist",
    source: "goat",
    path: "/home/user/.goat2/skills/review-pr/SKILL.md",
  },
  {
    name: "aside-browser",
    displayName: "aside-browser",
    description: "Control Aside browser automation workflows",
    source: "agents",
    path: "/home/user/.agents/skills/aside-browser/SKILL.md",
  },
  // Antigravity skills
  {
    name: "cxc-loop",
    displayName: "cxc-loop",
    description: "Antigravity port of codexclaw cxc-loop PABCD discipline",
    source: "antigravity",
    path: "/home/user/.antigravity/skills/cxc-loop/SKILL.md",
    contentHash: "hash-cxc-loop-antigravity",
    aliases: ["loop"],
  },
  {
    name: "aside-jun",
    displayName: "aside-jun",
    description: "Use Aside signed-in browser from Antigravity",
    source: "antigravity",
    path: "/home/user/.antigravity/skills/aside-jun/SKILL.md",
    contentHash: "hash-aside-jun-antigravity",
  },
  // Codex skills (including plugin-provided codexclaw:cxc-loop and distinct aside-jun)
  {
    name: "cxc-loop",
    displayName: "cxc-loop",
    description: "Codex codexclaw cxc-loop HOTL completion workflow",
    source: "codex",
    path: "/home/user/.codex/plugins/codexclaw/skills/cxc-loop/SKILL.md",
    contentHash: "hash-cxc-loop-codex",
    pluginName: "codexclaw",
    aliases: ["loop", "codexclaw:cxc-loop"],
  },
  {
    name: "aside-jun",
    displayName: "aside-jun",
    description: "Use Aside signed-in browser from Codex",
    source: "codex",
    path: "/home/user/.codex/skills/aside-jun/SKILL.md",
    contentHash: "hash-aside-jun-codex",
  },
  {
    name: "wrangler",
    displayName: "wrangler",
    description: "Deploy Cloudflare Workers with wrangler CLI and develop local loops",
    source: "codex",
    path: "/home/user/.codex/skills/wrangler/SKILL.md",
  },
  {
    name: "cloudflare",
    displayName: "cloudflare",
    description: "Manage Cloudflare DNS, Pages, and Workers deployments",
    source: "codex",
    path: "/home/user/.codex/skills/cloudflare/SKILL.md",
  },
  // Noisy skills that previously matched `$lop` or `$aside` via path/description/scattered bugs
  {
    name: "ima2-front",
    displayName: "ima2-front",
    description: "Frontend development patterns for IMA2",
    source: "antigravity",
    path: "/home/user/.antigravity/skills/ima2-front/SKILL.md",
  },
  {
    name: "dev-workflow",
    displayName: "dev-workflow",
    description: "Standard development workflow and deployment checklist for side tasks",
    source: "antigravity",
    path: "/home/user/develop/skills/aside-notes/dev-workflow/SKILL.md",
  },
  {
    name: "ocx",
    displayName: "ocx",
    description: "Run OCX tasks and set aside logs automatically",
    source: "antigravity",
    path: "/home/user/workspace/aside/ocx/SKILL.md",
  },
  {
    name: "goatv2",
    displayName: "goatv2",
    description: "GOAT v2 architecture and engineering notes",
    source: "antigravity",
    path: "/home/user/aside-dev/goatv2/SKILL.md",
  },
  {
    name: "ima2-uiux",
    displayName: "ima2-uiux",
    description: "UI and UX design guidelines for IMA2 apps",
    source: "antigravity",
    path: "/home/user/aside/ima2-uiux/SKILL.md",
  },
  {
    name: "runway-generate-video",
    displayName: "runway-generate-video",
    description: "Generate AI videos using Runway Gen-4 API",
    source: "antigravity",
    path: "/home/user/aside-media/runway-generate-video/SKILL.md",
  },
  {
    name: "paxel-remote-setup",
    displayName: "paxel-remote-setup",
    description: "Configure remote Paxel machines and SSH tunnels",
    source: "antigravity",
    path: "/home/user/aside-ops/paxel-remote-setup/SKILL.md",
  },
  // Claude skills
  {
    name: "claude-review",
    displayName: "Claude Review",
    description: "Deep architecture and security review",
    source: "claude",
    path: "/home/user/.claude/skills/claude-review/SKILL.md",
  },
  // Built-in skills (Zone 1 tier 2)
  {
    name: "goat-discipline",
    displayName: "Development discipline",
    description: "GOAT development verification and safety discipline",
    source: "builtIn",
    path: "goat:builtin/goat-discipline",
  },
  {
    name: "goat-docs",
    displayName: "GOAT docs",
    description: "Search and cite GOAT documentation",
    source: "builtIn",
    path: "goat:builtin/goat-docs",
  },
];

describe("skillRanking — multi-harness two-zone ranking, noise pruning, and codec", () => {
  it("resolves provider drivers onto canonical harness skill sources", () => {
    expect(resolveActiveHarness("antigravity")).toBe("antigravity");
    expect(resolveActiveHarness("gemini")).toBe("antigravity");
    expect(resolveActiveHarness("codex")).toBe("codex");
    expect(resolveActiveHarness("claude")).toBe("claude");
    expect(resolveActiveHarness("claudeAgent")).toBe("claude");
    expect(resolveActiveHarness("claude-code")).toBe("claude");
    expect(resolveActiveHarness("claude_code")).toBe("claude");
    expect(resolveActiveHarness("muse")).toBe("muse");
    expect(resolveActiveHarness(null)).toBeNull();
  });

  it("Golden #1: $lop on Antigravity ranks cxc-loop (Antigravity) #1 above Development discipline, keeps Codex cxc-loop in Other harnesses, and eliminates noise", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "lop",
      providerDriver: "antigravity",
      now: FIXED_NOW,
    });

    const z1Names = result.available.map((e) => `${e.skill.source}:${e.skill.name}`);
    const z2Names = result.other.map((e) => `${e.skill.source}:${e.skill.name}`);

    expect(z1Names[0]).toBe("antigravity:cxc-loop");
    expect(z1Names).toEqual(["antigravity:cxc-loop", "builtIn:goat-discipline"]);
    expect(result.available[0]?.ranked?.matchTier).toBe("segment-fuzzy");
    expect(result.available[1]?.ranked?.matchTier).toBe("midword-substring");

    // Codex's cxc-loop (from codexclaw plugin) stays strictly in Zone 2 ("Other harnesses")
    expect(z2Names).toEqual(["codex:cxc-loop"]);

    // Noise skills NEVER appear in Zone 1 or Zone 2
    const allMatchedNames = new Set([
      ...result.available.map((e) => e.skill.name),
      ...result.other.map((e) => e.skill.name),
    ]);
    for (const noise of ["wrangler", "cloudflare", "ima2-front", "dev-workflow", "ocx"]) {
      expect(allMatchedNames.has(noise)).toBe(false);
    }
  });

  it("Golden #2: $lop on Codex ranks Codex cxc-loop (codexclaw plugin) #1 in Zone 1 and moves Antigravity cxc-loop to Other harnesses", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "lop",
      providerDriver: "codex",
      now: FIXED_NOW,
    });

    expect(result.available.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "codex:cxc-loop",
      "builtIn:goat-discipline",
    ]);
    expect(result.available[0]?.skill.pluginName).toBe("codexclaw");
    expect(result.other.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "antigravity:cxc-loop",
    ]);
  });

  it("Golden #3: $aside on Antigravity ranks aside-jun (Antigravity) then the shared aside-browser, keeps Codex aside-jun in Other harnesses, and excludes all noise", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "aside",
      providerDriver: "antigravity",
      now: FIXED_NOW,
    });

    // The thread's harness ranks above the shared folder when both match equally well.
    expect(result.available.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "antigravity:aside-jun",
      "agents:aside-browser",
    ]);
    expect(result.other.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "codex:aside-jun",
    ]);

    const allNames = new Set([
      ...result.available.map((e) => e.skill.name),
      ...result.other.map((e) => e.skill.name),
    ]);
    for (const noise of [
      "ocx",
      "goatv2",
      "ima2-uiux",
      "runway-generate-video",
      "dev-workflow",
      "paxel-remote-setup",
    ]) {
      expect(allNames.has(noise)).toBe(false);
    }
  });

  it("Golden #4: $aside on Codex ranks Codex aside-jun in Zone 1 and moves Antigravity aside-jun to Other harnesses", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "aside",
      providerDriver: "codex",
      now: FIXED_NOW,
    });

    expect(result.available.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "codex:aside-jun",
      "agents:aside-browser",
    ]);
    expect(result.other.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "antigravity:aside-jun",
    ]);
  });

  it("Golden #5: Empty $ on Antigravity orders Global & Workspace -> Antigravity -> Agents -> Built-in, with Claude & Codex grouped separately in otherHarnessGroups", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "",
      providerDriver: "antigravity",
      now: FIXED_NOW,
    });

    expect(result.isEmptyQuery).toBe(true);
    const sections: string[] = [];
    for (const entry of result.available) {
      if (sections.at(-1) !== entry.sectionTitle) sections.push(entry.sectionTitle);
    }
    expect(sections).toEqual(["Global & Workspace", "Antigravity", "Agents", "Built-in"]);

    // Global & Workspace respects workspace > goat order when frecency ties
    expect(
      result.available
        .filter((e) => e.sectionTitle === "Global & Workspace")
        .map((e) => e.skill.name),
    ).toEqual(["workspace-lint", "goat:review-pr"]);

    // Other harnesses are grouped cleanly by harness (by name) for collapsed headers
    expect(result.other).toEqual([]);
    expect(
      result.otherHarnessGroups.map((g) => [g.harness, g.label, g.skills.length]),
    ).toEqual([
      ["claude", "Claude", 1],
      ["codex", "Codex", 4],
    ]);
  });

  it("Golden #6: Zero Zone-1 matches ($wrangler on Antigravity) returns empty available and Codex wrangler first in other", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "wrangler",
      providerDriver: "antigravity",
      now: FIXED_NOW,
    });

    expect(result.available).toEqual([]);
    expect(result.other.length).toBe(1);
    expect(result.other[0]?.skill.name).toBe("wrangler");
    expect(result.other[0]?.skill.source).toBe("codex");
    expect(result.other[0]?.zone).toBe("other");
  });

  it("Golden #7: mergeCatalogAndProviderSkills NEVER drops runtime/plugin providerSkills when catalogSkills is non-empty", () => {
    const merged = mergeCatalogAndProviderSkills({
      catalogSkills: [
        {
          name: "workspace-lint",
          displayName: "Workspace Lint",
          source: "workspace",
          path: "/repo/.agents/skills/workspace-lint/SKILL.md",
        },
      ],
      providerSkills: [
        {
          name: "codexclaw:runtime-sync",
          displayName: "Runtime Sync",
          description: "Live plugin skill only advertised by provider",
          path: "/home/user/.codex/plugins/codexclaw/skills/runtime-sync/SKILL.md",
          scope: "user",
          enabled: true,
        },
        // Spoofed goat: skill from non-goat scope must still be rejected
        {
          name: "goat:spoofed",
          path: "/home/user/.codex/skills/spoofed/SKILL.md",
          scope: "user",
          enabled: true,
        },
        // Model-only skill must still be rejected
        {
          name: "hidden-internal",
          path: "/home/user/.codex/skills/hidden-internal/SKILL.md",
          scope: "user",
          enabled: true,
          userInvocable: false,
        },
      ],
      providerDriver: "codex",
    });

    expect(merged.map((s) => `${s.source}:${s.name}`)).toEqual([
      "workspace:workspace-lint",
      "codex:codexclaw:runtime-sync",
    ]);

    const ranked = rankSkillsTwoZone({
      skills: merged,
      query: "runtime",
      providerDriver: "codex",
      now: FIXED_NOW,
    });
    expect(ranked.available.map((e) => e.skill.name)).toEqual(["codexclaw:runtime-sync"]);
    expect(ranked.other).toEqual([]);
  });

  it("prefers the selected provider's skill when the catalog shares its source and name", () => {
    expect(parseComposerSkillCatalog({ skills: [{ name: "global", path: "/skills/global", source: "goat", enabled: true }] })?.skills[0]?.pickBehavior).toBe("skill-chip");
    const merged = mergeCatalogAndProviderSkills({
      catalogSkills: [{ name: "shared", source: "codex", path: "/catalog/shared" }],
      providerSkills: [
        { name: "shared", path: "/provider/shared", enabled: true },
        { name: "remote", path: "acp://skill/remote", enabled: true },
      ],
      providerDriver: "codex",
    });
    expect(merged.find((skill) => skill.name === "shared")).toMatchObject({ pickBehavior: "skill-chip", path: "/provider/shared" });
    expect(merged.find((skill) => skill.name === "remote")?.pickBehavior).toBe("skill-chip");
  });

  it("Golden #8: Identical contentHash across harnesses is NOT duplicated in Zone 2 and promotes into Zone 1 with active harness badge when switching threads", () => {
    const sharedSkills: ComposerSkillEntry[] = [
      {
        name: "shared-deploy",
        displayName: "shared-deploy",
        description: "Deploy services identically across harnesses",
        source: "codex",
        path: "/home/user/.codex/skills/shared-deploy/SKILL.md",
        contentHash: "sha256:identical-content-123",
      },
      {
        name: "shared-deploy",
        displayName: "shared-deploy",
        description: "Deploy services identically across harnesses",
        source: "antigravity",
        path: "/home/user/.antigravity/skills/shared-deploy/SKILL.md",
        contentHash: "sha256:identical-content-123",
      },
    ];

    // On Antigravity thread: promoted to Antigravity in Zone 1, NOT duplicated in Zone 2
    const onAntigravity = rankSkillsTwoZone({
      skills: sharedSkills,
      query: "shared-deploy",
      providerDriver: "antigravity",
      now: FIXED_NOW,
    });
    expect(onAntigravity.available.length).toBe(1);
    expect(onAntigravity.available[0]?.skill.source).toBe("antigravity");
    expect(onAntigravity.available[0]?.skill.shadowed).toEqual(["codex"]);
    expect(onAntigravity.other).toEqual([]);

    // On Codex thread: stays Codex in Zone 1, NOT duplicated in Zone 2
    const onCodex = rankSkillsTwoZone({
      skills: sharedSkills,
      query: "shared-deploy",
      providerDriver: "codex",
      now: FIXED_NOW,
    });
    expect(onCodex.available.length).toBe(1);
    expect(onCodex.available[0]?.skill.source).toBe("codex");
    expect(onCodex.available[0]?.skill.shadowed).toEqual(["antigravity"]);
    expect(onCodex.other).toEqual([]);
  });

  it("parseComposerSkillCatalog parses additive wire fields and preserves same-named skills across different harnesses", () => {
    const parsed = parseComposerSkillCatalog(
      {
        globalSkills: {
          skills: [
            {
              name: "aside-jun",
              slug: "aside-jun",
              source: "antigravity",
              path: "/home/user/.antigravity/skills/aside-jun/SKILL.md",
              realpath: "/real/antigravity/aside-jun/SKILL.md",
              contentHash: "hash-ag",
              enabled: true,
            },
            {
              name: "aside-jun",
              slug: "aside-jun",
              source: "codex",
              path: "/home/user/.codex/skills/aside-jun/SKILL.md",
              realpath: "/real/codex/aside-jun/SKILL.md",
              contentHash: "hash-codex",
              aliases: ["codexclaw:aside-jun"],
              pluginName: "codexclaw",
              alsoIn: ["builtin"],
              enabled: true,
            },
            // Physical symlink duplicate of Antigravity aside-jun (same realpath) -> collapses!
            {
              name: "aside-jun",
              slug: "aside-jun",
              source: "claude",
              path: "/home/user/.claude/skills/aside-jun/SKILL.md",
              realpath: "/real/antigravity/aside-jun/SKILL.md",
              enabled: true,
            },
          ],
        },
      },
      "/repo",
    );

    expect(parsed).not.toBeNull();
    expect(parsed?.skills.length).toBe(2);
    expect(parsed?.skills[0]).toMatchObject({
      name: "aside-jun",
      source: "antigravity",
      realpath: "/real/antigravity/aside-jun/SKILL.md",
      contentHash: "hash-ag",
      alsoIn: ["claude"],
      shadowed: ["claude"],
    });
    expect(parsed?.skills[1]).toMatchObject({
      name: "aside-jun",
      source: "codex",
      realpath: "/real/codex/aside-jun/SKILL.md",
      contentHash: "hash-codex",
      aliases: ["codexclaw:aside-jun"],
      pluginName: "codexclaw",
      alsoIn: ["builtIn"],
    });
  });
});

/** A skill of a harness without its own source kind travels as "agents" plus its harness id. */
const harnessSkill = (harnessId: string, name: string, extra: Partial<ComposerSkillEntry> = {}): ComposerSkillEntry => ({
  name,
  source: "agents",
  harnessId,
  path: `/home/user/.${harnessId}/skills/${name}/SKILL.md`,
  ...extra,
});
const available = (skills: ReadonlyArray<ComposerSkillEntry>, providerDriver: string, query = "") =>
  rankSkillsTwoZone({ skills, query, providerDriver, now: FIXED_NOW }).available.map((e) => e.skill.name);

describe("skillRanking — every harness, by harnessId", () => {
  const HARNESSES = ["antigravity", "codex", "claude", "aside", "grok", "opencode", "opencode2", "pi", "omo", "mhc", "muse", "fx", "devin", "copilot", "omp", "kimi"];
  const catalog = HARNESSES.map((id) => harnessSkill(id, `${id}-only`));

  it.each(HARNESSES)("offers a %s thread its own skills first and groups every other harness", (id) => {
    const result = rankSkillsTwoZone({ skills: catalog, query: "", providerDriver: id, now: FIXED_NOW });
    expect(result.activeHarness).toBe(id);
    expect(result.available.map((e) => [e.skill.name, e.tierRank])).toEqual([[`${id}-only`, 1]]);
    expect(result.otherHarnessGroups.map((g) => g.harness).sort()).toEqual(HARNESSES.filter((h) => h !== id).sort());
  });

  it("orders Zone 1 as workspace, GOAT, the thread's harness with its plugins, shared, built-in", () => {
    const skills: ComposerSkillEntry[] = [
      { name: "b-builtin", source: "builtIn", path: "goat:builtin/b" },
      { name: "a-shared", source: "agents", path: "/home/user/.agents/skills/a-shared/SKILL.md" },
      harnessSkill("grok", "z-plugin", { pluginName: "release-kit" }),
      harnessSkill("grok", "y-own"),
      { name: "goat:g", source: "goat", path: "/home/user/.goat2/skills/g/SKILL.md" },
      { name: "w", source: "workspace", path: "/repo/.agents/skills/w/SKILL.md" },
    ];
    const result = rankSkillsTwoZone({ skills, query: "", providerDriver: "grok", now: FIXED_NOW });
    expect(result.available.map((e) => [e.sectionTitle, e.skill.name])).toEqual([
      ["Global & Workspace", "w"],
      ["Global & Workspace", "goat:g"],
      ["Grok", "y-own"],
      ["Grok", "z-plugin"],
      ["Agents", "a-shared"],
      ["Built-in", "b-builtin"],
    ]);
  });

  it("keeps same-named skills of two harnesses apart, with their own item ids", () => {
    const skills = [harnessSkill("grok", "review"), harnessSkill("aside", "review"), harnessSkill("aside", "REVIEW")];
    const result = rankSkillsTwoZone({ skills, query: "review", providerDriver: "aside", now: FIXED_NOW });
    expect(result.available.map((e) => e.skill.harnessId)).toEqual(["aside"]);
    expect(result.other.map((e) => e.skill.harnessId)).toEqual(["grok"]);
    expect(new Set(skills.slice(0, 2).map(skillItemIdForCatalogEntry)).size).toBe(2);
    // A colon in a name or a harness id must not make two ids equal.
    expect(skillItemIdForCatalogEntry(harnessSkill("a:b", "c"))).not.toBe(skillItemIdForCatalogEntry(harnessSkill("a", "b:c")));
    expect(skillItemIdForCatalogEntry(harnessSkill("grok", "x"))).not.toBe(skillItemIdForCatalogEntry({ name: "grok:x", source: "agents" }));
  });

  it("keeps the ids stored pins and picks use for the sources that had them", () => {
    expect(skillItemIdForCatalogEntry({ name: "x", source: "codex", harnessId: "codex" })).toBe("skill:catalog:codex:x");
    expect(skillItemIdForCatalogEntry({ name: "x", source: "agents" })).toBe("skill:catalog:agents:x");
    expect(skillItemIdForCatalogEntry({ name: "x", source: "workspace" })).toBe("skill:catalog:workspace:x");
  });

  it("shows one row for identical copies, as the thread's harness, with that harness's own file and plugin", () => {
    const copies = [
      { name: "ship", source: "codex" as const, path: "/codex/ship", contentHash: "h", pluginName: "codex-kit" },
      harnessSkill("grok", "ship", { contentHash: "h" }),
      harnessSkill("pi", "ship", { contentHash: "h", pluginName: "pi-kit" }),
    ];
    const on = (providerDriver: string) => rankSkillsTwoZone({ skills: copies, query: "ship", providerDriver, now: FIXED_NOW });
    const grok = on("grok");
    expect(grok.other).toEqual([]);
    expect(grok.available).toHaveLength(1);
    expect(grok.available[0]?.skill).toMatchObject({ harnessId: "grok", path: "/home/user/.grok/skills/ship/SKILL.md" });
    expect(grok.available[0]?.skill.pluginName).toBeUndefined();
    expect(skillAlternates(grok.available[0]!.skill)).toEqual(["codex", "pi"]);
    expect(on("pi").available[0]?.skill.pluginName).toBe("pi-kit");
  });

  it("promotes a row the host collapsed when the thread's harness is among its other harnesses", () => {
    const skill: ComposerSkillEntry = { name: "ship", source: "codex", harnessId: "codex", path: "/codex/ship", pluginName: "codex-kit", alsoIn: ["agents"], alsoInHarnesses: ["grok", "kimi"] };
    const [entry] = rankSkillsTwoZone({ skills: [skill], query: "", providerDriver: "grok", now: FIXED_NOW }).available;
    expect(entry).toMatchObject({ tierRank: 1, sectionTitle: "Grok", skill: { harnessId: "grok" } });
    expect(entry?.skill.pluginName).toBeUndefined();
    expect(skillAlternates(entry!.skill)).toEqual(["kimi", "codex"]);
    // "agents" only carries the harness ids here, so the skill is not shared with an unrelated thread.
    expect(available([skill], "antigravity")).toEqual([]);
    // A host that means the shared folder as well names it.
    expect(available([{ ...skill, alsoInHarnesses: ["grok", "agents"] }], "antigravity")).toEqual(["ship"]);
  });

  it("reads one harness under its driver, registry and cloud spellings", () => {
    const spellings = { claudeAgent: "claude", "kimi-code": "kimi", "github-copilot-cli": "copilot", "codex-acp": "codex", devinCloud: "devin", GROK: "grok" };
    for (const [spelling, id] of Object.entries(spellings)) expect(resolveActiveHarness(spelling)).toBe(id);
    expect(available([harnessSkill("kimi-code", "k")], "kimi")).toEqual(["k"]);
    expect(resolveActiveHarness("acpRegistry")).toBeNull();
    expect(resolveActiveHarness("acpRegistry", { agentId: "kimi-code" })).toBe("kimi");
    expect(resolveActiveHarness("acpRegistry", { providerSkills: [{ harnessId: "omp" }, { harnessId: "omp" }] })).toBe("omp");
    expect(resolveActiveHarness("acpRegistry", { providerSkills: [{ harnessId: "omp" }, { harnessId: "kimi" }] })).toBeNull();
    expect(resolveActiveHarness("opencode", { providerSkills: [{ harnessId: "opencode2" }] })).toBe("opencode2");
  });

  it("groups a harness nobody has heard of under its own readable name", () => {
    const { otherHarnessGroups } = rankSkillsTwoZone({ skills: [harnessSkill("new-agent", "n"), harnessSkill("mhc", "m")], query: "", providerDriver: "codex", now: FIXED_NOW });
    expect(otherHarnessGroups.map((g) => [g.harness, g.label])).toEqual([["mhc", "mhc"], ["new-agent", "New Agent"]]);
  });

  it("merges provider skills by the harness they name, else the thread's, and keeps what the catalog knew", () => {
    const merged = mergeCatalogAndProviderSkills({
      catalogSkills: [harnessSkill("grok", "ship", { pluginName: "kit", aliases: ["deploy"], alsoInHarnesses: ["pi"] })],
      providerSkills: [
        { name: "ship", path: "/grok/ship", enabled: true },
        { name: "plain", path: "/grok/plain", enabled: true },
        { name: "borrowed", path: "/x/borrowed", enabled: true, source: "agents", harnessId: "aside", pluginName: "aside-kit" },
        { name: "shared", path: "/x/shared", enabled: true, source: "agents" },
        { name: "forged", path: "/x/forged", enabled: true, source: "goat" },
      ],
      providerDriver: "grok",
    });
    const { zone1, zone2 } = prepareSkillsForActiveHarness(merged, "grok");
    expect(zone1.map((s) => [s.name, skillPlace(s)])).toEqual([["ship", "grok"], ["plain", "grok"], ["shared", "agents"], ["forged", "grok"]]);
    expect(zone1[0]).toMatchObject({ path: "/grok/ship", pluginName: "kit", aliases: ["deploy"], alsoInHarnesses: ["pi"] });
    expect(zone2).toMatchObject([{ name: "borrowed", harnessId: "aside", pluginName: "aside-kit" }]);
  });

  it("keeps same-named workspace skills of two harnesses apart when the provider lists them", () => {
    const review = (harnessId: string) => ({ name: "review", path: "/repo/." + harnessId + "/skills/review", enabled: true, scope: "repo", harnessId });
    const merged = mergeCatalogAndProviderSkills({ catalogSkills: [], providerSkills: [review("grok"), review("claude")], providerDriver: "grok" });
    const { zone1 } = prepareSkillsForActiveHarness(merged, "grok");
    expect(zone1.map((skill) => [skill.source, skill.harnessId])).toEqual([["workspace", "grok"], ["workspace", "claude"]]);
    expect(new Set(zone1.map(skillItemIdForCatalogEntry)).size).toBe(2);
  });

  it("folds the rows a provider entry joins, and still finds them under every path they had", () => {
    const merged = mergeCatalogAndProviderSkills({
      catalogSkills: [
        { name: "ship", source: "codex", path: "/codex/ship" },
        { name: "ship", source: "agents", path: "/agents/ship", realpath: "/real/ship" },
      ],
      providerSkills: [
        { name: "ship", path: "/agents/ship", enabled: true },
        { name: "Ship it", path: "/real/ship", enabled: true },
      ],
      providerDriver: "codex",
    });
    expect(merged.map((skill) => [skill.name, skillPlace(skill), skillAlternates(skill)])).toEqual([["Ship it", "codex", ["agents"]]]);
  });

  it("places a provider skill by its folder when nothing names the harness", () => {
    const placeOf = (path: string) => skillPlace(mergeCatalogAndProviderSkills({ catalogSkills: [], providerSkills: [{ name: "x", path, enabled: true }] })[0]!);
    expect(placeOf("/home/u/.grok/skills/x/SKILL.md")).toBe("grok");
    expect(placeOf("/home/u/.config/opencode/skills/x/SKILL.md")).toBe("opencode");
    expect(placeOf("/home/u/.pi/agent/skills/x/SKILL.md")).toBe("pi");
    expect(placeOf("C:\\Users\\u\\.codex\\plugins\\kit\\skills\\x\\SKILL.md")).toBe("codex");
    expect(placeOf("/home/u/.agents/skills/x/SKILL.md")).toBe("agents");
    expect(placeOf("/home/u/.cache/thing/skills/x/SKILL.md")).toBe("agents");
  });
});
