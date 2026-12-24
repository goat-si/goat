import { describe, expect, it } from "vitest";
import { goatBotPreviewText } from "./goatBotPreviewText.ts";
import vectors from "./inline_marks_vectors.json" with { type: "json" };
import { holdBackIncompleteMark, scanInlineMarks, stripInlineMarks } from "./inlineMarkText.ts";

interface MarkCase {
  readonly name: string;
  readonly input: string;
  readonly text: string;
  readonly streaming?: boolean;
  readonly marks: ReadonlyArray<{ readonly start: number; readonly end: number; readonly rank: number; readonly tone: string }>;
}
const cases: readonly MarkCase[] = vectors.cases;
const spans = (text: string, streaming = false) =>
  (scanInlineMarks(text, streaming)?.marks ?? []).map(({ start, end, rank, tone }) => ({ start, end, rank, tone }));

describe("the shared vectors", () => {
  it.each(cases)("$name ($input)", ({ input, text, marks, streaming = false }) => {
    expect(stripInlineMarks(input, streaming)).toBe(text);
    expect(spans(input, streaming)).toEqual(marks);
  });

  it.each(cases.filter((entry) => entry.streaming))("shows $name as a finished message", ({ input, text, marks }) => {
    const shown = holdBackIncompleteMark(input);
    expect(stripInlineMarks(shown)).toBe(text);
    expect(spans(shown)).toEqual(marks);
  });
});

it("never shows mark syntax or takes words away while a message is written", () => {
  const message = cases.filter((entry) => !entry.streaming && entry.marks.length > 0).map((entry) => entry.input).join("\n\n");
  for (let end = 0; end <= message.length; end += 1) {
    const text = message.slice(0, end);
    expect(stripInlineMarks(holdBackIncompleteMark(text)), JSON.stringify(text.slice(-60))).toBe(stripInlineMarks(text, true));
  }
});

it("keeps marks out of card previews", () => {
  expect(goatBotPreviewText("**Done.** :mark[Tests pass]{rank=1 tone=good}, see [log](x)")).toBe("Done. Tests pass, see log");
});

it("returns text without a mark as it is", () => {
  const plain = "Plain [text](url) at 10:30";
  expect(stripInlineMarks(plain)).toBe(plain);
});

// A scan that is not linear runs into the test's time limit here.
it("stays linear on hostile text", () => {
  for (const piece of [":mark[", "`", "[", ":mark[a]{", "- ", "> ", ":mark[a](", "``:mark[`"]) {
    expect(stripInlineMarks(piece.repeat(50_000), true).length).toBeLessThanOrEqual(piece.length * 50_000);
  }
});
