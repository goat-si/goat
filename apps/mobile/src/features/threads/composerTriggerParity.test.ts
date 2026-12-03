import { describe, expect, it } from "vite-plus/test";
import {
  detectMobileComposerTrigger,
  isUnsupportedHostMethodError,
  parseMobileMentionQuery,
  rankMobileUnifiedMentions,
  replaceTriggerRangeCleanly,
  scoreMobileCandidateText,
  scoreMobileSlashCommand,
  shouldFetchMobileComputerUseTargets,
  type MobileMentionCandidate,
} from "./composerTriggerParity";

describe("detectMobileComposerTrigger (desktop GOAT 2 parity)", () => {
  it("allows @ and $ at start, after whitespace, and after '(' while rejecting mid-word", () => {
    expect(detectMobileComposerTrigger("@src/app", 8)).toEqual({
      kind: "path",
      query: "src/app",
      rangeStart: 0,
      rangeEnd: 8,
    });
    expect(detectMobileComposerTrigger("check (@foo", 11)).toEqual({
      kind: "path",
      query: "foo",
      rangeStart: 7,
      rangeEnd: 11,
    });
    expect(detectMobileComposerTrigger("email a@b.com", 13)).toBeNull();

    expect(detectMobileComposerTrigger("use ($cxc", 9)).toEqual({
      kind: "skill",
      query: "cxc",
      rangeStart: 5,
      rangeEnd: 9,
    });
    expect(detectMobileComposerTrigger("foo$bar", 7)).toBeNull();
    expect(detectMobileComposerTrigger("$", 1)).toEqual({
      kind: "skill",
      query: "",
      rangeStart: 0,
      rangeEnd: 1,
    });
    expect(detectMobileComposerTrigger("€skill", 6)).toEqual({
      kind: "skill",
      query: "skill",
      rangeStart: 0,
      rangeEnd: 6,
    });
  });

  it("rejects currency amounts and non-letter punctuation after $", () => {
    expect(detectMobileComposerTrigger("costs $5", 8)).toBeNull();
    expect(detectMobileComposerTrigger("budget $10k", 11)).toBeNull();
    expect(detectMobileComposerTrigger("price $9.99", 11)).toBeNull();
    expect(detectMobileComposerTrigger("about ($5)", 9)).toBeNull();
    expect(detectMobileComposerTrigger("what $!", 7)).toBeNull();
    expect(detectMobileComposerTrigger("flag $-foo", 10)).toBeNull();
  });

  it("supports bounded multi-token @ queries up to 2 spaces and rejects double spaces or newlines", () => {
    expect(detectMobileComposerTrigger("check @pr 123", 13)).toEqual({
      kind: "path",
      query: "pr 123",
      rangeStart: 6,
      rangeEnd: 13,
    });
    expect(detectMobileComposerTrigger("@visual studio code", 19)).toEqual({
      kind: "path",
      query: "visual studio code",
      rangeStart: 0,
      rangeEnd: 19,
    });
    expect(detectMobileComposerTrigger("@pr  123", 8)).toBeNull();
    expect(detectMobileComposerTrigger("@a b c d", 8)).toBeNull();
    expect(detectMobileComposerTrigger("@a\nb", 4)).toBeNull();
  });

  it("preserves / path guard and # pull-request trigger", () => {
    expect(detectMobileComposerTrigger("/model", 6)).toEqual({
      kind: "slash-command",
      query: "model",
      rangeStart: 0,
      rangeEnd: 6,
    });
    expect(detectMobileComposerTrigger("open foo/bar", 12)).toBeNull();
    expect(detectMobileComposerTrigger("/usr/bin", 8)).toBeNull();
    expect(detectMobileComposerTrigger("/usr/bin", 4)).toBeNull();
    expect(detectMobileComposerTrigger("see #123", 8)).toEqual({
      kind: "pull-request",
      query: "123",
      rangeStart: 4,
      rangeEnd: 8,
    });
  });
});

describe("parseMobileMentionQuery and shouldFetchMobileComputerUseTargets", () => {
  it("parses singular and plural @<kind>: prefixes and blocks bare @ CUA fetch", () => {
    expect(parseMobileMentionQuery("file:src/App.tsx")).toEqual({
      prefix: "file",
      query: "src/App.tsx",
      rawQuery: "file:src/App.tsx",
    });
    expect(parseMobileMentionQuery("threads: pr 123")).toEqual({
      prefix: "thread",
      query: "pr 123",
      rawQuery: "threads: pr 123",
    });
    expect(parseMobileMentionQuery("skills:cxc")).toEqual({
      prefix: "skill",
      query: "cxc",
      rawQuery: "skills:cxc",
    });
    expect(shouldFetchMobileComputerUseTargets("")).toBe(false);
    expect(shouldFetchMobileComputerUseTargets("   ")).toBe(false);
    expect(shouldFetchMobileComputerUseTargets("file:app")).toBe(false);
    expect(shouldFetchMobileComputerUseTargets("app:")).toBe(true);
    expect(shouldFetchMobileComputerUseTargets("vsc")).toBe(true);
  });
});

describe("rankMobileUnifiedMentions", () => {
  it("enforces per-kind cap 3, global cap 8, and first-appearance section order", () => {
    const candidates: MobileMentionCandidate<string>[] = [
      ...Array.from({ length: 5 }, (_, i) => ({
        kind: "file" as const,
        item: `file-${i}`,
        fields: { primary: `app-file-${i}.ts` },
        sortKey: `app-file-${i}.ts`,
      })),
      ...Array.from({ length: 5 }, (_, i) => ({
        kind: "thread" as const,
        item: `thread-${i}`,
        fields: { primary: `app thread ${i}` },
        sortKey: `app thread ${i}`,
      })),
      ...Array.from({ length: 5 }, (_, i) => ({
        kind: "skill" as const,
        item: `skill-${i}`,
        fields: { primary: `app-skill-${i}` },
        sortKey: `app-skill-${i}`,
      })),
    ];

    const ranked = rankMobileUnifiedMentions({
      parsed: parseMobileMentionQuery("app"),
      candidates,
    });
    expect(ranked).toHaveLength(8);
    expect(ranked.filter((r) => r.kind === "skill")).toHaveLength(3);
    expect(ranked.filter((r) => r.kind === "thread")).toHaveLength(3);
    expect(ranked.filter((r) => r.kind === "file")).toHaveLength(2);
    // Sections stay contiguous in first-appearance order: Skills -> Threads -> Files & folders
    expect(ranked.map((r) => r.section)).toEqual([
      "Skills",
      "Skills",
      "Skills",
      "Threads",
      "Threads",
      "Threads",
      "Files & folders",
      "Files & folders",
    ]);
  });

  it("matches diacritics, Hangul choseong, and camelCase acronyms", () => {
    expect(scoreMobileCandidateText("cafe", { primary: "Café Notes" })).not.toBeNull();
    expect(scoreMobileCandidateText("ㅁㅁ", { primary: "메모" })).not.toBeNull();
    expect(scoreMobileCandidateText("vsc", { primary: "Visual Studio Code" })).not.toBeNull();
  });
});

describe("scoreMobileSlashCommand and replaceTriggerRangeCleanly", () => {
  it("ranks prefix matches above description matches and swallows single trailing spaces", () => {
    const modelScore = scoreMobileSlashCommand("model", "Switch model", "mod");
    const descScore = scoreMobileSlashCommand("other", "Switch model mode", "mod");
    expect(modelScore).not.toBeNull();
    expect(descScore).not.toBeNull();
    expect(modelScore!).toBeGreaterThan(descScore!);

    expect(
      replaceTriggerRangeCleanly("check @src here", 6, 10, "[app.ts](src/app.ts)", {
        appendSpace: true,
      }),
    ).toEqual({
      text: "check [app.ts](src/app.ts) here",
      cursor: 27,
    });
    expect(
      replaceTriggerRangeCleanly("fix /mod this", 4, 8, "", {
        appendSpace: false,
        swallowTrailingSpace: true,
      }),
    ).toEqual({
      text: "fix this",
      cursor: 4,
    });
  });

  it("recognizes unsupported host RPC errors for graceful degradation", () => {
    expect(
      isUnsupportedHostMethodError('Method "server.computerUse" is not supported by this host'),
    ).toBe(true);
    expect(isUnsupportedHostMethodError("Connection timed out")).toBe(false);
  });
});
