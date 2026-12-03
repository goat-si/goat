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

describe("detectMobileComposerTrigger code span and fenced block suppression", () => {
  it("suppresses @, $, /, and # inside inline code spans (single and multi-backtick)", () => {
    expect(detectMobileComposerTrigger("check `@file", 12)).toBeNull();
    expect(detectMobileComposerTrigger("run `$cxc", 9)).toBeNull();
    expect(detectMobileComposerTrigger("type `/model", 12)).toBeNull();
    expect(detectMobileComposerTrigger("see `#123", 9)).toBeNull();
    expect(detectMobileComposerTrigger("``inline ` @file", 16)).toBeNull();
    // Inside a closed inline code span with caret before closing backtick
    expect(detectMobileComposerTrigger("use `$skill` here", 11)).toBeNull();
  });

  it("re-enables triggers after closing inline code spans, escaped backticks, and blank-line paragraph breaks", () => {
    expect(detectMobileComposerTrigger("use `code` @file", 16)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 11,
      rangeEnd: 16,
    });
    expect(detectMobileComposerTrigger("``code ` span`` $cxc", 20)).toEqual({
      kind: "skill",
      query: "cxc",
      rangeStart: 16,
      rangeEnd: 20,
    });
    // Backslash inside inline code is literal per CommonMark, so the second backtick closes it.
    expect(detectMobileComposerTrigger("`a\\` @file", 10)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 5,
      rangeEnd: 10,
    });
    // Escaped backtick outside code does not open a code span.
    expect(detectMobileComposerTrigger("\\` @file", 8)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 3,
      rangeEnd: 8,
    });
    // Stray unclosed backtick does not cross a blank-line paragraph break.
    expect(detectMobileComposerTrigger("stray ` here\n\n@file", 19)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 14,
      rangeEnd: 19,
    });
  });

  it("suppresses triggers inside backtick and tilde fenced code blocks and re-enables after closing fence", () => {
    const insideBacktickFence = "```ts\n@file";
    expect(detectMobileComposerTrigger(insideBacktickFence, insideBacktickFence.length)).toBeNull();

    const insideSkillFence = "```\n$cxc";
    expect(detectMobileComposerTrigger(insideSkillFence, insideSkillFence.length)).toBeNull();

    const insideSlashFence = "```\n/model";
    expect(detectMobileComposerTrigger(insideSlashFence, insideSlashFence.length)).toBeNull();

    const insideTildeFence = "~~~bash\n@file";
    expect(detectMobileComposerTrigger(insideTildeFence, insideTildeFence.length)).toBeNull();

    // Shorter fence or mismatched fence char does not close a 4-backtick fence.
    const nestedFence = "````md\n```\n@file";
    expect(detectMobileComposerTrigger(nestedFence, nestedFence.length)).toBeNull();

    const afterBacktickFence = "```ts\nconst x = 1;\n```\n@file";
    expect(detectMobileComposerTrigger(afterBacktickFence, afterBacktickFence.length)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 23,
      rangeEnd: 28,
    });

    const afterTildeFence = "~~~\ncode\n~~~\n$cxc";
    expect(detectMobileComposerTrigger(afterTildeFence, afterTildeFence.length)).toEqual({
      kind: "skill",
      query: "cxc",
      rangeStart: 13,
      rangeEnd: 17,
    });

    // Fenced blocks nested inside CommonMark block quotes or list containers
    const quotedFence = "> ```ts\n> @file";
    expect(detectMobileComposerTrigger(quotedFence, quotedFence.length)).toBeNull();
    const listFence = "- ```\n  $cxc";
    expect(detectMobileComposerTrigger(listFence, listFence.length)).toBeNull();
    const afterQuotedFence = "> ```\n> code\n> ```\n> @file";
    expect(detectMobileComposerTrigger(afterQuotedFence, afterQuotedFence.length)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 21,
      rangeEnd: 26,
    });
    // Ending the enclosing blockquote closes its fenced code block even without an explicit closing fence.
    const endedQuoteBlankLine = "> ```\n> code\n\n@file";
    expect(detectMobileComposerTrigger(endedQuoteBlankLine, endedQuoteBlankLine.length)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 14,
      rangeEnd: 19,
    });
    const endedQuoteImmediate = "> ```\n> code\n@file";
    expect(detectMobileComposerTrigger(endedQuoteImmediate, endedQuoteImmediate.length)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 13,
      rangeEnd: 18,
    });
    const endedNestedQuote = "> > ```\n> > code\n> @file";
    expect(detectMobileComposerTrigger(endedNestedQuote, endedNestedQuote.length)).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 19,
      rangeEnd: 24,
    });
    // 4-space indented blockquote fence inside an ordered list stays suppressed (Terra R2 P2).
    const indentedListQuotedFence = "10. > ```\n    > @file";
    expect(
      detectMobileComposerTrigger(indentedListQuotedFence, indentedListQuotedFence.length),
    ).toBeNull();
    // Ending the list-indented blockquote closes its fence.
    const endedListQuotedFence = "10. > ```\n    > code\n\n@file";
    expect(
      detectMobileComposerTrigger(endedListQuotedFence, endedListQuotedFence.length),
    ).toEqual({
      kind: "path",
      query: "file",
      rangeStart: 22,
      rangeEnd: 27,
    });
  });
});
