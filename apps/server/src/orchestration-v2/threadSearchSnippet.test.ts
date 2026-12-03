import { assert, it, vi } from "@effect/vitest";

import { buildSearchSnippet } from "./threadSearchSnippet.ts";

it("starts snippets near the match after a long run of Han text", () => {
  const prefix = "漢".repeat(10_000);
  assert.equal(buildSearchSnippet(`${prefix}needle`, prefix.length), `…${"漢".repeat(24)}needle`);

  const text = `${prefix}${"🇦🇧".repeat(7)}--needle`;
  assert.equal(buildSearchSnippet(text, text.indexOf("needle")), `…${"🇦🇧".repeat(5)}--needle`);
});

it("segments only nearby text for a snippet after a long run of Katakana", () => {
  const prefix = "カ".repeat(10_000);
  const text = `${prefix}${"🇦🇧".repeat(7)}--needle`;
  using segment = vi.spyOn(Intl.Segmenter.prototype, "segment");

  assert.equal(buildSearchSnippet(text, text.indexOf("needle")), `…${"🇦🇧".repeat(5)}--needle`);
  const longestSegmentInput = Math.max(0, ...segment.mock.calls.map(([input]) => input.length));
  assert.isAtMost(longestSegmentInput, 100);
});

it("keeps a Katakana letter with its combining voice mark at the snippet end", () => {
  const prefix = `needle${"カ".repeat(231)}`;
  assert.equal(buildSearchSnippet(`${prefix}カ\u3099 tail`, 0), `${prefix}…`);
});
