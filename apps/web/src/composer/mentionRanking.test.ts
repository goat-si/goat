import { describe, expect, it } from "vitest";
import {
  computeFrecency,
  computeLatchBonus,
  extractHangulChoseong,
  foldSearchText,
  rankMentions,
  scoreFzfScattered,
  type RankingCandidate,
} from "./mentionRanking.ts";

function rankMentionsV1Legacy<T>(
  candidates: ReadonlyArray<RankingCandidate<T>>,
  rawQuery: string,
): RankingCandidate<T>[] {
  const q = rawQuery.trim().toLowerCase();
  if (!q) return [...candidates].sort((a, b) => a.primary.localeCompare(b.primary));
  return candidates
    .filter((c) => c.primary.toLowerCase().startsWith(q))
    .sort((a, b) => a.primary.localeCompare(b.primary));
}

it("preserves surrogate code units and handles long choseong input", () => {
  expect(extractHangulChoseong("")).toBe("");
  expect(extractHangulChoseong("가😀\ud800나\udc00")).toBe("ㄱ😀\ud800ㄴ\udc00");
  expect(extractHangulChoseong("가".repeat(100_000))).toBe("ㄱ".repeat(100_000));
});
import {
  buildMentionSections,
  cuAppToCandidate,
  skillEntryToCandidate,
} from "./mentionSections.ts";
import type { ComposerSkillEntry, CuApp } from "./composerCatalogTypes.ts";

const FIXED_NOW = Date.parse("2026-12-01T12:00:00Z");
const MS_PER_DAY = 86_400_000;

describe("mentionRanking — GOAT 2 superior ranking formula (9 golden tests)", () => {
  it("Golden #1: $cxc ranks cxc-loop (Antigravity) first", () => {
    const skills: ComposerSkillEntry[] = [
      {
        name: "goat-discipline",
        displayName: "Development discipline",
        description: "Core verification and coding discipline",
        source: "builtIn",
        path: "goat:builtin/goat-discipline",
      },
      {
        name: "cxc-loop",
        displayName: "cxc-loop",
        description: "Scoped HOTL completion loops & PABCD discipline",
        source: "antigravity",
        path: "/home/.antigravity/skills/cxc-loop/SKILL.md",
      },
      {
        name: "code-review-checklist",
        displayName: "Code Review Checklist",
        description: "Check context before shipping",
        source: "claude",
        path: "/home/.claude/skills/code-review-checklist/SKILL.md",
      },
    ];

    const ranked = rankMentions(
      skills.map((s) => skillEntryToCandidate(s)),
      "cxc",
      { now: FIXED_NOW },
    );

    expect(ranked.length).toBeGreaterThan(0);
    expect(ranked[0]?.candidate.data?.name).toBe("cxc-loop");
    expect(ranked[0]?.candidate.data?.source).toBe("antigravity");
    expect(ranked[0]?.matchTier).toBe("prefix");
  });

  it("Golden #2: @vsc (VS Code running, VSCodium installed) ranks Visual Studio Code above VSCodium", () => {
    const apps: CuApp[] = [
      {
        bundleId: "com.vscodium",
        name: "VSCodium",
        running: false,
      },
      {
        bundleId: "com.microsoft.VSCode",
        name: "Visual Studio Code",
        running: true,
        frontmostBeforeGoat: true,
        windows: [{ windowId: "w1", title: "goat2", onScreen: true }],
      },
    ];

    const ranked = rankMentions(apps.map(cuAppToCandidate), "vsc", { now: FIXED_NOW });
    expect(ranked.map((r) => r.candidate.data?.name)).toEqual([
      "Visual Studio Code",
      "VSCodium",
    ]);
    expect(ranked[0]!.score).toBeGreaterThan(ranked[1]!.score);
  });

  it("Golden #3: @chr (Chrome running, Chromium installed) ranks Chrome above Chromium", () => {
    const apps: CuApp[] = [
      {
        bundleId: "org.chromium.Chromium",
        name: "Chromium",
        running: false,
      },
      {
        bundleId: "com.google.Chrome",
        name: "Google Chrome",
        aliases: ["Chrome"],
        running: true,
      },
    ];

    const ranked = rankMentions(apps.map(cuAppToCandidate), "chr", { now: FIXED_NOW });
    expect(ranked.map((r) => r.candidate.data?.name)).toEqual([
      "Google Chrome",
      "Chromium",
    ]);
  });

  it("Golden #4: @ㅁㅁ matches 메모 (Notes) via Hangul Choseong initials", () => {
    expect(extractHangulChoseong("메모")).toBe("ㅁㅁ");
    expect(extractHangulChoseong("카카오톡")).toBe("ㅋㅋㅇㅌ");

    const apps: CuApp[] = [
      {
        bundleId: "com.apple.Notes",
        name: "Notes",
        localizedName: "메모",
        aliases: ["Notes"],
        running: false,
      },
      {
        bundleId: "com.kakao.KakaoTalkMac",
        name: "KakaoTalk",
        localizedName: "카카오톡",
        running: true,
      },
    ];

    const memoRanked = rankMentions(apps.map(cuAppToCandidate), "ㅁㅁ", { now: FIXED_NOW });
    expect(memoRanked.map((r) => r.candidate.data?.bundleId)).toEqual(["com.apple.Notes"]);
    expect(memoRanked[0]?.matchTier).toBe("choseong");
    expect(memoRanked[0]?.textMatch).toBeCloseTo(0.78, 5);

    const kakaoRanked = rankMentions(apps.map(cuAppToCandidate), "ㅋㅋㅇ", { now: FIXED_NOW });
    expect(kakaoRanked.map((r) => r.candidate.data?.bundleId)).toEqual([
      "com.kakao.KakaoTalkMac",
    ]);
  });

  it("Golden #5: @gd prefers gd.rs (prefix) with no usage, then goat-discipline after 1 pick for 'gd'", () => {
    const candidates: RankingCandidate[] = [
      {
        id: "file:src/gd.rs",
        kind: "file",
        primary: "gd.rs",
        secondary: [{ text: "src/gd.rs", weight: 0.5 }],
      },
      {
        id: "skill:builtIn:goat-discipline",
        kind: "skill",
        primary: "goat-discipline",
        secondary: [{ text: "GOAT development discipline", weight: 0.6 }],
      },
    ];

    // Before any pick: prefix hit (`gd.rs`) beats acronym (`goat-discipline`)
    const cold = rankMentions(candidates, "gd", { now: FIXED_NOW });
    expect(cold.map((r) => r.candidate.id)).toEqual([
      "file:src/gd.rs",
      "skill:builtIn:goat-discipline",
    ]);

    // After 1 pick of `goat-discipline` for query "gd": latch + frecency promotes `goat-discipline` to #1
    const afterOnePick = rankMentions(candidates, "gd", {
      now: FIXED_NOW,
      getUsage: (id) =>
        id === "skill:builtIn:goat-discipline"
          ? {
              pickTimestamps: [FIXED_NOW - 1000],
              lastUsedAt: FIXED_NOW - 1000,
              latches: { gd: { u: 1, updatedAt: FIXED_NOW - 1000 } },
            }
          : undefined,
    });
    expect(afterOnePick.map((r) => r.candidate.id)).toEqual([
      "skill:builtIn:goat-discipline",
      "file:src/gd.rs",
    ]);
  });

  it("Golden #6: Calendar picked 3x for 'c' ranks Calendar first on @c, while @calc still ranks Calculator first (gated latch)", () => {
    const apps: CuApp[] = [
      { bundleId: "com.apple.iCal", name: "Calendar", running: false },
      { bundleId: "com.apple.calculator", name: "Calculator", running: false },
    ];
    // 3 picks: u1=1, u2=1.9, u3=2.71
    const u3 = 0.9 * (0.9 * 1 + 1) + 1;
    const getUsage = (id: string) =>
      id === "app:com.apple.iCal"
        ? {
            pickTimestamps: [FIXED_NOW - 3000, FIXED_NOW - 2000, FIXED_NOW - 1000],
            lastUsedAt: FIXED_NOW - 1000,
            latches: { c: { u: u3, updatedAt: FIXED_NOW - 1000 } },
          }
        : undefined;

    const atC = rankMentions(apps.map(cuAppToCandidate), "c", { now: FIXED_NOW, getUsage });
    expect(atC[0]?.candidate.data?.name).toBe("Calendar");
    expect(atC[0]!.latchBonus).toBeGreaterThan(10);

    const atCalc = rankMentions(apps.map(cuAppToCandidate), "calc", { now: FIXED_NOW, getUsage });
    expect(atCalc.map((r) => r.candidate.data?.name)).toEqual(["Calculator"]);
  });

  it("Golden #7: @pr 123 matches Chrome window 'PR #123 ...' and nests it under Chrome", () => {
    const apps: CuApp[] = [
      {
        bundleId: "com.google.Chrome",
        name: "Google Chrome",
        aliases: ["Chrome"],
        running: true,
        windows: [
          { windowId: "w-123", title: "PR #123: Unified composer mentions", onScreen: true },
          { windowId: "w-home", title: "New Tab", onScreen: true },
        ],
      },
      {
        bundleId: "com.apple.Terminal",
        name: "Terminal",
        running: true,
        windows: [{ windowId: "w-term", title: "zsh — goat2", onScreen: true }],
      },
    ];

    const result = buildMentionSections({
      rawQuery: "pr 123",
      candidates: [],
      apps,
      now: FIXED_NOW,
    });

    expect(result.sections.length).toBe(1);
    expect(result.sections[0]?.title).toBe("Apps");
    const appEntry = result.sections[0]?.items[0];
    const winEntry = result.sections[0]?.items[1];
    expect(appEntry?.entryType).toBe("candidate");
    if (appEntry?.entryType === "candidate") {
      expect(appEntry.ranked.candidate.id).toBe("app:com.google.Chrome");
      expect(appEntry.nestedWindows?.map((w) => w.candidate.data?.window.windowId)).toEqual([
        "w-123",
      ]);
    }
    expect(winEntry?.entryType).toBe("window");
    if (winEntry?.entryType === "window") {
      expect(winEntry.ranked.candidate.data?.window.title).toBe(
        "PR #123: Unified composer mentions",
      );
    }
  });

  it("Golden #8: A scattered hit on a heavily used item NEVER beats a prefix hit on an unused item without a latch", () => {
    const heavyPicks = Array.from({ length: 20 }, (_, i) => ({
      timestamp: FIXED_NOW - i * 1000,
      weight: 1,
    }));
    const candidates: RankingCandidate[] = [
      {
        id: "skill:heavy-scattered",
        kind: "skill",
        primary: "z_a_x_b_x_c_helper",
        state: { workspaceSkill: true },
        usage: {
          picks: heavyPicks,
          lastUsedAt: FIXED_NOW,
          // Even if a latch exists, M < 0.50 (scattered) MUST gate it off!
          latches: { abc: { u: 10, updatedAt: FIXED_NOW } },
        },
      },
      {
        id: "file:unused-prefix",
        kind: "file",
        primary: "abc_service.ts",
      },
    ];

    const ranked = rankMentions(candidates, "abc", { now: FIXED_NOW });
    expect(ranked.map((r) => r.candidate.id)).toEqual([
      "file:unused-prefix",
      "skill:heavy-scattered",
    ]);
    expect(ranked[1]?.matchTier).toBe("scattered");
    expect(ranked[1]?.latchBonus).toBe(0);
    expect(ranked[0]!.score).toBeGreaterThan(ranked[1]!.score);
  });

  it("Golden #9: Explicit regression comparison proving GOAT 2 beats GOAT 1 legacy alphabetical prefix filter on cases 2, 3, 4, 5, 6, 7", () => {
    // Case 2: @vsc -> GOAT 1 drops "Visual Studio Code" (doesn't start with "vsc") and returns only VSCodium!
    const vscApps: RankingCandidate[] = [
      cuAppToCandidate({ bundleId: "com.vscodium", name: "VSCodium", running: false }),
      cuAppToCandidate({
        bundleId: "com.microsoft.VSCode",
        name: "Visual Studio Code",
        running: true,
      }),
    ];
    expect(rankMentionsV1Legacy(vscApps, "vsc")[0]?.primary).toBe("VSCodium");
    expect(rankMentions(vscApps, "vsc", { now: FIXED_NOW })[0]?.candidate.primary).toBe(
      "Visual Studio Code",
    );

    // Case 3: @chr -> GOAT 1 misses "Google Chrome" (starts with "google"), returns only Chromium!
    const chrApps: RankingCandidate[] = [
      cuAppToCandidate({ bundleId: "org.chromium.Chromium", name: "Chromium", running: false }),
      cuAppToCandidate({
        bundleId: "com.google.Chrome",
        name: "Google Chrome",
        aliases: ["Chrome"],
        running: true,
      }),
    ];
    expect(rankMentionsV1Legacy(chrApps, "chr")[0]?.primary).toBe("Chromium");
    expect(rankMentions(chrApps, "chr", { now: FIXED_NOW })[0]?.candidate.primary).toBe(
      "Google Chrome",
    );

    // Case 4: @ㅁㅁ -> GOAT 1 returns zero hits!
    const notesApps: RankingCandidate[] = [
      cuAppToCandidate({
        bundleId: "com.apple.Notes",
        name: "Notes",
        localizedName: "메모",
        aliases: ["Notes"],
        running: false,
      }),
    ];
    expect(rankMentionsV1Legacy(notesApps, "ㅁㅁ")).toEqual([]);
    expect(rankMentions(notesApps, "ㅁㅁ", { now: FIXED_NOW })[0]?.candidate.primary).toBe("메모");

    // Case 5: @gd after 1 pick of goat-discipline -> GOAT 1 misses acronym completely!
    const gdItems: RankingCandidate[] = [
      { id: "file:gd.rs", kind: "file", primary: "gd.rs" },
      { id: "skill:goat-discipline", kind: "skill", primary: "goat-discipline" },
    ];
    expect(rankMentionsV1Legacy(gdItems, "gd").map((c) => c.id)).toEqual(["file:gd.rs"]);
    const gdGoat2 = rankMentions(gdItems, "gd", {
      now: FIXED_NOW,
      getUsage: (id) =>
        id === "skill:goat-discipline"
          ? {
              pickTimestamps: [FIXED_NOW],
              lastUsedAt: FIXED_NOW,
              latches: { gd: { u: 1, updatedAt: FIXED_NOW } },
            }
          : undefined,
    });
    expect(gdGoat2[0]?.candidate.id).toBe("skill:goat-discipline");

    // Case 6: @c after 3 picks of Calendar -> GOAT 1 alphabetical always puts Calculator before Calendar!
    const cApps: RankingCandidate[] = [
      cuAppToCandidate({ bundleId: "com.apple.calculator", name: "Calculator", running: false }),
      cuAppToCandidate({ bundleId: "com.apple.iCal", name: "Calendar", running: false }),
    ];
    expect(rankMentionsV1Legacy(cApps, "c")[0]?.primary).toBe("Calculator");
    const cGoat2 = rankMentions(cApps, "c", {
      now: FIXED_NOW,
      getUsage: (id) =>
        id === "app:com.apple.iCal"
          ? {
              pickTimestamps: [FIXED_NOW, FIXED_NOW, FIXED_NOW],
              lastUsedAt: FIXED_NOW,
              latches: { c: { u: 2.71, updatedAt: FIXED_NOW } },
            }
          : undefined,
    });
    expect(cGoat2[0]?.candidate.primary).toBe("Calendar");

    // Case 7: @pr 123 -> GOAT 1 fails multi-token window title match completely!
    const prWindow: RankingCandidate[] = [
      {
        id: "window:com.google.Chrome:w-123",
        kind: "window",
        primary: "PR #123: Unified composer mentions",
      },
    ];
    expect(rankMentionsV1Legacy(prWindow, "pr 123")).toEqual([]);
    expect(rankMentions(prWindow, "pr 123", { now: FIXED_NOW })[0]?.candidate.id).toBe(
      "window:com.google.Chrome:w-123",
    );
  });

  it("enforces app scattered gate, OS Spotlight day-1 frecency, NFKD folding, and latch decay", () => {
    // App gate: scattered subsequence MUST NOT match apps
    const appCand = cuAppToCandidate({
      bundleId: "com.example.ZebraAlpha",
      name: "ZebraAlpha",
      running: true,
    });
    expect(rankMentions([appCand], "zba", { now: FIXED_NOW })).toEqual([]);

    // OS Spotlight day-1 frecency for apps before any GOAT picks
    const fOs = computeFrecency(
      "app",
      { osUseCount: 64, osLastUsedAt: FIXED_NOW },
      FIXED_NOW,
    );
    expect(fOs).toBeCloseTo(0.6, 4);

    // NFKD diacritic folding
    expect(foldSearchText("Café")).toBe("cafe");

    // fzf-v2 scattered stays strictly in [0.20, 0.49]
    const fzf = scoreFzfScattered("abc", "a_x_b_x_c");
    expect(fzf).not.toBeNull();
    expect(fzf!.score).toBeGreaterThanOrEqual(0.2);
    expect(fzf!.score).toBeLessThan(0.5);

    // Latch decays by 0.975^days and caps at 25
    const freshL = computeLatchBonus(
      "gd",
      0.8,
      "acronym",
      { latches: { gd: { u: 2, updatedAt: FIXED_NOW } } },
      FIXED_NOW,
    );
    const decayedL = computeLatchBonus(
      "gd",
      0.8,
      "acronym",
      { latches: { gd: { u: 2, updatedAt: FIXED_NOW - 10 * MS_PER_DAY } } },
      FIXED_NOW,
    );
    expect(freshL).toBeCloseTo(10, 5);
    expect(decayedL).toBeCloseTo(10 * Math.pow(0.975, 10), 4);
  });

  it("scores segment-fuzzy (0.62) above midword-substring (0.55), blocks scattered/midword on descriptions, and rejects sprawling fzf spans", () => {
    const cxcLoop = skillEntryToCandidate({
      name: "cxc-loop",
      displayName: "cxc-loop",
      description: "Scoped HOTL completion loops",
      source: "antigravity",
      path: "/home/.antigravity/skills/cxc-loop/SKILL.md",
    });
    const devDiscipline = skillEntryToCandidate({
      name: "goat-discipline",
      displayName: "Development discipline",
      description: "Core verification and safety discipline",
      source: "builtIn",
      path: "goat:builtin/goat-discipline",
    });
    const descMidwordOnly = skillEntryToCandidate({
      name: "dev-workflow",
      displayName: "dev-workflow",
      description: "Standard development workflow checklist",
      source: "antigravity",
      path: "/home/aside/dev-workflow/SKILL.md",
    });

    const lopRanked = rankMentions([devDiscipline, descMidwordOnly, cxcLoop], "lop", {
      now: FIXED_NOW,
    });
    expect(lopRanked.map((r) => r.candidate.data?.name)).toEqual(["cxc-loop", "goat-discipline"]);
    expect(lopRanked[0]?.matchTier).toBe("segment-fuzzy");
    expect(lopRanked[0]?.textMatch).toBeCloseTo(0.62, 5);
    expect(lopRanked[0]?.matchedField).toBe("primary");
    expect(lopRanked[1]?.matchTier).toBe("midword-substring");
    expect(lopRanked[1]?.textMatch).toBeCloseTo(0.55, 5);

    // Description requires >= 3 chars and never matches acronym or scattered
    const descOnly: RankingCandidate = {
      id: "skill:desc",
      kind: "skill",
      primary: "zebra",
      secondary: [
        { text: "Fast Alpha Beta Gamma helper", weight: 0.6, kind: "description" },
      ],
    };
    expect(rankMentions([descOnly], "fa", { now: FIXED_NOW })).toEqual([]);
    expect(rankMentions([descOnly], "fab", { now: FIXED_NOW })).toEqual([]);
    expect(rankMentions([descOnly], "alph", { now: FIXED_NOW })[0]?.matchedField).toBe("secondary");

    // Sprawling scattered match (span > qLen * 3) is rejected
    expect(scoreFzfScattered("lop", "claude-code-plugin")).toBeNull();
  });
});
