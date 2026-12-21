import { rewriteAssistantInsights } from "@goat2/shared/markdownAssistantInsights";

import { parseMarkdownDocument } from "./markdownDocument";
import { registerMemoryWarningEviction } from "./memoryWarningHooks";

const INSIGHT_CACHE_CAPACITY = 24;
const insightCache: Array<{ readonly raw: string; readonly rewritten: string }> = [];

export function clearAssistantInsightsCache(): void {
  insightCache.length = 0;
}

registerMemoryWarningEviction(clearAssistantInsightsCache);

/**
 * Claude's `★ Insight ───` blocks as a quote headed by their label, as web shows them. The
 * native renderer labels GitHub alerts by type only, so a labelled quote is the closest match.
 */
export function markdownWithAssistantInsights(markdown: string): string {
  if (!markdown.includes("★ Insight")) return markdown;
  for (let i = insightCache.length - 1; i >= 0; i -= 1) {
    const entry = insightCache[i]!;
    if (entry.raw === markdown) {
      if (i !== insightCache.length - 1) {
        insightCache.splice(i, 1);
        insightCache.push(entry);
      }
      return entry.rewritten;
    }
  }
  const rewritten = rewriteAssistantInsights(markdown, parseMarkdownDocument(markdown));
  const result =
    rewritten === null
      ? markdown
      : rewritten.lines
          .map((line, index) =>
            rewritten.starts.has(index + 1) ? `> **★ Insight**${line.slice(1)}` : line,
          )
          .join("");
  if (insightCache.length >= INSIGHT_CACHE_CAPACITY) {
    insightCache.shift();
  }
  insightCache.push({ raw: markdown, rewritten: result });
  return result;
}
