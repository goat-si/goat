import { describe, expect, it } from "vitest";
import {
  buildMentionSections,
  dedupeComposerSkills,
  dedupeCuApps,
  parseMentionQuery,
  shouldFetchComputerUseTargets,
  skillEntryToCandidate,
} from "./mentionSections.ts";
import type { ComposerSkillEntry } from "@goat2/client";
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
