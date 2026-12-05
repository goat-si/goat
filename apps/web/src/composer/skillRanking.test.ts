import { describe, expect, it } from "vitest";
import type { ComposerSkillEntry } from "./composerCatalogTypes.ts";
import {
  mergeCatalogAndProviderSkills,
  rankSkillsTwoZone,
  resolveActiveSkillSource,
} from "./skillRanking.ts";
import { parseComposerSkillCatalog } from "../host/composerCatalogRpc.ts";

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
    expect(resolveActiveSkillSource("antigravity")).toBe("antigravity");
    expect(resolveActiveSkillSource("gemini")).toBe("antigravity");
    expect(resolveActiveSkillSource("codex")).toBe("codex");
    expect(resolveActiveSkillSource("claude")).toBe("claude");
    expect(resolveActiveSkillSource("claudeAgent")).toBe("claude");
    expect(resolveActiveSkillSource("claude-code")).toBe("claude");
    expect(resolveActiveSkillSource("claude_code")).toBe("claude");
    expect(resolveActiveSkillSource("muse")).toBeNull();
    expect(resolveActiveSkillSource(null)).toBeNull();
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

  it("Golden #3: $aside on Antigravity ranks aside-browser + aside-jun (Antigravity) at top, keeps Codex aside-jun in Other harnesses, and excludes all noise", () => {
    const result = rankSkillsTwoZone({
      skills: REALISTIC_CATALOG,
      query: "aside",
      providerDriver: "antigravity",
      now: FIXED_NOW,
    });

    expect(result.available.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "agents:aside-browser",
      "antigravity:aside-jun",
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
      "agents:aside-browser",
      "codex:aside-jun",
    ]);
    expect(result.other.map((e) => `${e.skill.source}:${e.skill.name}`)).toEqual([
      "antigravity:aside-jun",
    ]);
  });

  it("Golden #5: Empty $ on Antigravity orders Global & Workspace -> Antigravity -> Built-in, with Codex & Claude grouped separately in otherHarnessGroups", () => {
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
    expect(sections).toEqual(["Global & Workspace", "Antigravity", "Built-in"]);

    // Global & Workspace respects workspace > goat > agents order when frecency ties
    expect(
      result.available
        .filter((e) => e.sectionTitle === "Global & Workspace")
        .map((e) => e.skill.name),
    ).toEqual(["workspace-lint", "goat:review-pr", "aside-browser"]);

    // Other harnesses are grouped cleanly by harness (Codex, Claude) for collapsed headers
    expect(result.other).toEqual([]);
    expect(
      result.otherHarnessGroups.map((g) => [g.harness, g.label, g.skills.length]),
    ).toEqual([
      ["codex", "Codex", 4],
      ["claude", "Claude", 1],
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
    expect(merged.find((skill) => skill.name === "shared")).toMatchObject({ pickBehavior: "provider-text", path: "/provider/shared" });
    expect(merged.find((skill) => skill.name === "remote")?.pickBehavior).toBe("provider-text");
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
