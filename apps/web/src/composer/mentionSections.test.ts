import { describe, expect, it } from "vitest";
import {
  buildMentionSections,
  dedupeComposerSkills,
  dedupeCuApps,
  MENTION_GLOBAL_CAP,
  MENTION_PER_KIND_CAP,
  parseMentionQuery,
  shouldFetchComputerUseTargets,
  skillEntryToCandidate,
} from "./mentionSections.ts";
import type { ComposerSkillEntry, CuApp } from "@goat2/client";
import type { RankingCandidate } from "./mentionRanking.ts";

const NOW = Date.parse("2026-12-01T12:00:00Z");

describe("mentionSections — bare @, type prefixes, caps, dedup/nesting, and first-appearance order", () => {
  it("bare @ shows Recent (<= 5 by frecency) + Categories and NEVER triggers CUA fetch", () => {
    expect(shouldFetchComputerUseTargets("")).toBe(false);
    expect(shouldFetchComputerUseTargets("   ")).toBe(false);
    expect(shouldFetchComputerUseTargets("skill:cxc")).toBe(false);
    expect(shouldFetchComputerUseTargets("file:app")).toBe(false);
    expect(shouldFetchComputerUseTargets("app:")).toBe(true);
    expect(shouldFetchComputerUseTargets("window:")).toBe(true);
    expect(shouldFetchComputerUseTargets("vsc")).toBe(true);

    const candidates: RankingCandidate[] = Array.from({ length: 7 }, (_, i) => ({
      id: `file:f${i}.ts`,
      kind: "file",
      primary: `f${i}.ts`,
      usage: {
        picks: [{ timestamp: NOW - i * 1000 }],
        lastUsedAt: NOW - i * 1000,
      },
    }));

    const bare = buildMentionSections({ rawQuery: "", candidates, now: NOW });
    expect(bare.isBare).toBe(true);
    expect(bare.sections.map((s) => s.title)).toEqual(["Recent", "Categories"]);
    expect(bare.sections[0]?.items.length).toBe(5);
    expect(
      bare.sections[1]?.items.map((item) =>
        item.entryType === "category" ? item.category.prefix : null,
      ),
    ).toEqual(["@skill:", "@app:", "@file:", "@thread:", "@tab:"]);
  });

  it("narrows single section with raised cap 20 for @skill:, @app:, @window:, @file:, @thread:, @tab:", () => {
    expect(parseMentionQuery("skill:cxc")).toEqual({
      prefix: "skill",
      query: "cxc",
      rawQuery: "skill:cxc",
    });
    expect(parseMentionQuery("app:")).toEqual({
      prefix: "app",
      query: "",
      rawQuery: "app:",
    });

    const skills: RankingCandidate[] = Array.from({ length: 25 }, (_, i) => ({
      id: `skill:codex:s${String(i).padStart(2, "0")}`,
      kind: "skill",
      primary: `skill-${String(i).padStart(2, "0")}`,
    }));
    const files: RankingCandidate[] = [
      { id: "file:skill-00.ts", kind: "file", primary: "skill-00.ts" },
    ];

    const res = buildMentionSections({
      rawQuery: "skill:skill",
      candidates: [...skills, ...files],
      now: NOW,
    });
    expect(res.sections.length).toBe(1);
    expect(res.sections[0]?.title).toBe("Skills");
    expect(res.sections[0]?.items.length).toBe(20);
  });

  it("applies per-kind cap 3, global cap 8, nested windows (<=3) excluded from cap 8, and first-appearance section order", () => {
    const candidates: RankingCandidate[] = [
      // 4 skills (should pre-cap at 3)
      ...Array.from({ length: 4 }, (_, i) => ({
        id: `skill:s${i}`,
        kind: "skill" as const,
        primary: `alpha-skill-${i}`,
      })),
      // 4 files (exact match on alpha-0 so Files section appears FIRST!)
      {
        id: "file:alpha",
        kind: "file",
        primary: "alpha",
      },
      ...Array.from({ length: 4 }, (_, i) => ({
        id: `file:alpha-f${i}`,
        kind: "file" as const,
        primary: `alpha-file-${i}`,
      })),
      // 4 threads
      ...Array.from({ length: 4 }, (_, i) => ({
        id: `thread:alpha-t${i}`,
        kind: "thread" as const,
        primary: `alpha-thread-${i}`,
      })),
    ];

    const apps: CuApp[] = [
      {
        bundleId: "com.example.AlphaStudio",
        name: "AlphaStudio",
        running: false,
        windows: [
          { windowId: "w1", title: "alpha window 1", onScreen: true },
          { windowId: "w2", title: "alpha window 2", onScreen: true },
          { windowId: "w3", title: "alpha window 3", onScreen: true },
          { windowId: "w4", title: "alpha window 4", onScreen: true },
        ],
      },
    ];

    const res = buildMentionSections({
      rawQuery: "alpha",
      candidates,
      apps,
      now: NOW,
    });

    // Exact file match "alpha" (M=1.0) puts "Files & folders" first!
    expect(res.sections[0]?.title).toBe("Files & folders");

    // Count top-level candidate entries (excluding nested window rows)
    const topLevelCandidates = res.flatEntries.filter((e) => e.entryType === "candidate");
    expect(topLevelCandidates.length).toBeLessThanOrEqual(MENTION_GLOBAL_CAP);

    // Per-kind pre-cap 3
    const byKind = new Map<string, number>();
    for (const entry of topLevelCandidates) {
      if (entry.entryType === "candidate") {
        byKind.set(entry.ranked.candidate.kind, (byKind.get(entry.ranked.candidate.kind) ?? 0) + 1);
      }
    }
    for (const count of byKind.values()) {
      expect(count).toBeLessThanOrEqual(MENTION_PER_KIND_CAP);
    }

    // Nested windows capped at 3 and do not eat into the 8 top-level rows
    const windowRows = res.flatEntries.filter((e) => e.entryType === "window");
    expect(windowRows.length).toBeLessThanOrEqual(3);
    expect(topLevelCandidates.length).toBe(8);
  });

  it("dedupes installed + running apps by bundleId and dedupes skills with shadowed metadata", () => {
    const dedupedApps = dedupeCuApps([
      { bundleId: "com.google.Chrome", name: "Google Chrome", running: false, useCount: 12 },
      {
        bundleId: "com.google.Chrome",
        name: "Google Chrome",
        running: true,
        alwaysAllowed: true,
        windows: [{ windowId: "w1", title: "Docs", onScreen: true }],
      },
    ]);
    expect(dedupedApps.length).toBe(1);
    expect(dedupedApps[0]?.running).toBe(true);
    expect(dedupedApps[0]?.alwaysAllowed).toBe(true);
    expect(dedupedApps[0]?.useCount).toBe(12);
    expect(dedupedApps[0]?.windows?.length).toBe(1);

    // Distinct same-named skills in different harnesses with different/no contentHash MUST both survive
    const distinctSkills: ComposerSkillEntry[] = [
      {
        name: "aside-jun",
        displayName: "aside-jun",
        source: "antigravity",
        path: "/antigravity/skills/aside-jun/SKILL.md",
        contentHash: "hash-antigravity",
      },
      {
        name: "aside-jun",
        displayName: "aside-jun",
        source: "codex",
        path: "/codex/skills/aside-jun/SKILL.md",
        contentHash: "hash-codex",
      },
    ];
    expect(dedupeComposerSkills(distinctSkills).map((s) => s.source)).toEqual([
      "antigravity",
      "codex",
    ]);

    // Physical symlink (same realpath) and identical contentHash collapse and preserve shadowed/alsoIn metadata
    const duplicateSkills: ComposerSkillEntry[] = [
      {
        name: "aside-jun",
        displayName: "aside-jun",
        source: "codex",
        path: "/codex/skills/aside-jun/SKILL.md",
        realpath: "/shared/aside-jun/SKILL.md",
      },
      {
        name: "aside-jun",
        displayName: "aside-jun",
        source: "claude",
        path: "/claude/skills/aside-jun/SKILL.md",
        realpath: "/shared/aside-jun/SKILL.md",
      },
    ];
    const dedupedSkills = dedupeComposerSkills(duplicateSkills);
    expect(dedupedSkills.length).toBe(1);
    expect(dedupedSkills[0]?.source).toBe("codex");
    expect(dedupedSkills[0]?.shadowed).toEqual(["claude"]);

    // Verify candidate alias preserves folder token + explicit aliases, and omits path unless includePath is true
    const cand = skillEntryToCandidate({
      name: "goat:review-pr",
      displayName: "Review PR",
      description: "Review diffs cleanly",
      source: "goat",
      path: "/home/user/aside/skills/review-pr",
      aliases: ["pr-review"],
    });
    expect(cand.aliases).toContain("goat:review-pr");
    expect(cand.aliases).toContain("review-pr");
    expect(cand.aliases).toContain("pr-review");
    expect(cand.secondary?.some((s) => s.kind === "path")).toBe(false);
    expect(cand.secondary?.some((s) => s.kind === "description")).toBe(true);

    const candWithPath = skillEntryToCandidate(
      {
        name: "goat:review-pr",
        displayName: "Review PR",
        source: "goat",
        path: "/home/user/aside/skills/review-pr",
      },
      undefined,
      { includePath: true },
    );
    expect(candWithPath.secondary?.some((s) => s.kind === "path")).toBe(true);
  });

  it("collapses same-named skills by source, harness and name, never across two harnesses that both send agents", () => {
    const skill = (harnessId: string | undefined, name: string): ComposerSkillEntry => ({ name, source: "agents", harnessId, path: `/${harnessId}/${name}` });
    const deduped = dedupeComposerSkills([skill("grok", "review"), skill("aside", "review"), skill(undefined, "review"), skill("GROK", "Review")]);
    expect(deduped.map((entry) => entry.harnessId)).toEqual(["grok", "aside", undefined]);
    expect(new Set(deduped.map((entry) => skillEntryToCandidate(entry).id)).size).toBe(3);
  });

  it("surfaces unavailable CUA notice row on @app: when CUA is unavailable", () => {
    const res = buildMentionSections({
      rawQuery: "app:",
      candidates: [],
      apps: [],
      computerUseStatus: "unavailable",
      computerUseReason: "Grant Accessibility permission in Settings to mention desktop apps.",
      computerUseSettingsAction: "/settings/computer-use",
      now: NOW,
    });
    expect(res.sections.length).toBe(1);
    expect(res.sections[0]?.items[0]?.entryType).toBe("cua-notice");
  });

  it("renders Capabilities section on bare @ when capability candidates exist, supports @capability: prefix, and never triggers CUA fetch", () => {
    expect(shouldFetchComputerUseTargets("capability:")).toBe(false);
    expect(shouldFetchComputerUseTargets("capability:browser")).toBe(false);
    expect(shouldFetchComputerUseTargets("capabilities:comp")).toBe(false);
    expect(shouldFetchComputerUseTargets("")).toBe(false);

    expect(parseMentionQuery("capability:bro")).toEqual({
      prefix: "capability",
      query: "bro",
      rawQuery: "capability:bro",
    });
    expect(parseMentionQuery("capabilities:")).toEqual({
      prefix: "capability",
      query: "",
      rawQuery: "capabilities:",
    });

    const capabilityCandidates: RankingCandidate[] = [
      {
        id: "capability_browser",
        kind: "capability",
        primary: "Browser",
        aliases: ["browser", "web", "preview"],
      },
      {
        id: "capability_computer-use",
        kind: "capability",
        primary: "Computer",
        aliases: ["computer", "computer-use", "desktop", "cua", "screen"],
      },
    ];
    const recentFile: RankingCandidate = {
      id: "file:README.md",
      kind: "file",
      primary: "README.md",
      usage: {
        picks: [{ timestamp: NOW - 1000 }],
        lastUsedAt: NOW - 1000,
      },
    };

    // With Recent + capability candidates -> ["Recent", "Capabilities", "Categories"]
    const bareWithRecent = buildMentionSections({
      rawQuery: "",
      candidates: [...capabilityCandidates, recentFile],
      now: NOW,
    });
    expect(bareWithRecent.isBare).toBe(true);
    expect(bareWithRecent.sections.map((s) => s.title)).toEqual([
      "Recent",
      "Capabilities",
      "Categories",
    ]);
    expect(
      bareWithRecent.sections[1]?.items.map((entry) =>
        entry.entryType === "candidate" ? entry.ranked.candidate.id : null,
      ),
    ).toEqual(["capability_browser", "capability_computer-use"]);

    // Without Recent -> ["Capabilities", "Categories"]
    const bareNoRecent = buildMentionSections({
      rawQuery: "",
      candidates: capabilityCandidates,
      now: NOW,
    });
    expect(bareNoRecent.sections.map((s) => s.title)).toEqual(["Capabilities", "Categories"]);

    // Prefixed `@capability:` narrows exclusively to Capabilities
    const prefixed = buildMentionSections({
      rawQuery: "capability:cua",
      candidates: [...capabilityCandidates, recentFile],
      now: NOW,
    });
    expect(prefixed.sections.map((s) => s.title)).toEqual(["Capabilities"]);
    expect(
      prefixed.sections[0]?.items.map((entry) =>
        entry.entryType === "candidate" ? entry.ranked.candidate.id : null,
      ),
    ).toEqual(["capability_computer-use"]);
  });
});
