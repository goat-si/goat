// The golden vectors shared with crates/goat2-client-core/tests/quoted_reply.rs.
import { describe, expect, it } from "vitest";
import type { QuotedMessage } from "@goat2/contracts-rs";
import { fallbackText, quoteExcerpt, splitLegacyQuote } from "./quotedReply.ts";
import { openSharedGolden } from "./testing/sharedGolden.test-utils.ts";

interface Vectors {
  excerpt: { name: string; markdown: string; expect: string }[];
  legacy: { name: string; text: string; attachments?: boolean; expect: { quoted: string; excerpt: string; body: string } | null }[];
  fallback: { name: string; quote: QuotedMessage; text: string; expect: string }[];
}
const vectors = (await openSharedGolden<Vectors>("tests/fixtures/quoted-reply.json")).value;

describe("quoted replies", () => {
  it.each(vectors.excerpt)("excerpt: $name", ({ markdown, expect: words }) => {
    expect(quoteExcerpt(markdown)).toBe(words);
  });
  it.each(vectors.legacy)("legacy: $name", ({ text, attachments = false, expect: split }) => {
    expect(splitLegacyQuote(text, attachments)).toEqual(split);
  });
  it.each(vectors.fallback)("fallback: $name", ({ quote, text, expect: sent }) => {
    expect(fallbackText(quote, text)).toBe(sent);
  });
  it("stays fast on hostile lines", () => {
    for (const unit of ["*", "**a ", "[", "![", "<a", "`", "~~a ", "> ", "|", "\\", "_a "]) {
      const started = Date.now();
      quoteExcerpt(unit.repeat(200_000));
      expect(Date.now() - started, unit).toBeLessThan(5_000);
    }
  });
});
