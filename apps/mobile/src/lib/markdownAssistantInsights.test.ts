import { describe, expect, it } from "vite-plus/test";

import {
  clearAssistantInsightsCache,
  markdownWithAssistantInsights,
} from "./markdownAssistantInsights";
import {
  clearMarkdownCaches,
  getMarkdownParseStatsForTesting,
  resetMarkdownParseStatsForTesting,
} from "./markdownDocument";

const rule = "─".repeat(45);

describe("markdownWithAssistantInsights", () => {
  it("shows a Claude insight block as a quote headed by its label", () => {
    const markdown = `Done.\n\n★ Insight ${rule}\n- one\n- **two**\n${rule}\n\nAfter.`;
    expect(markdownWithAssistantInsights(markdown)).toBe(
      "Done.\n\n> **★ Insight**\n> - one\n> - **two**\n\n\nAfter.",
    );
  });

  it("keeps an insight that is still streaming inside its quote", () => {
    expect(markdownWithAssistantInsights(`★ Insight ${rule}\r\nA note`)).toBe(
      "> **★ Insight**\r\n> A note",
    );
  });

  it("leaves an insight inside a code block as written", () => {
    const markdown = `\`\`\`\n★ Insight ${rule}\nnot a callout\n${rule}\n\`\`\``;
    expect(markdownWithAssistantInsights(markdown)).toBe(markdown);
  });

  it("caches repeated ★ Insight rewrites without re-running remark AST parses", () => {
    clearAssistantInsightsCache();
    clearMarkdownCaches();
    resetMarkdownParseStatsForTesting();
    const markdown = `Done.\n\n★ Insight ${rule}\n- cached\n${rule}\n\nTail.`;
    const first = markdownWithAssistantInsights(markdown);
    const afterFirst = getMarkdownParseStatsForTesting().totalParseCalls;
    expect(afterFirst).toBe(1);
    for (let i = 0; i < 10; i += 1) {
      expect(markdownWithAssistantInsights(markdown)).toBe(first);
    }
    expect(getMarkdownParseStatsForTesting().totalParseCalls).toBe(1);
  });
});
