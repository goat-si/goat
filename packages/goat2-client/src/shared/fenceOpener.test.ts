import { describe, expect, it } from "vitest";
import {
  DOT_LINE_TERMINATORS,
  type FenceOpenerOptions,
  type FenceScanMeter,
  fenceOpenerBeforeNewline,
  hasMathFence,
  matchReviewCommentFences,
  parseFenceOpenerLine,
} from "./fenceOpener.ts";

type VectorText = string | ReadonlyArray<string | readonly [string, number]>;
interface FenceOpenerVector {
  readonly line: string;
  readonly opener: { readonly fence: string; readonly info: string } | null;
  readonly opens: boolean;
}

const expandVectorText = (text: VectorText): string =>
  typeof text === "string" ? text : text.map((part) => (typeof part === "string" ? part : part[0].repeat(part[1]))).join("");

// Shared with the goat2-client, web and mobile fence tests.
async function fenceOpenerVectors(): Promise<FenceOpenerVector[]> {
  const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
  const { URL } = globalThis as unknown as { URL: new (input: string, base: string) => object };
  const url = new URL("./fenceOpenerVectors.json", (import.meta as unknown as { url: string }).url);
  const raw = JSON.parse(fs.readFileSync(url, "utf8")) as {
    vectors: Array<{ line: VectorText; opener: { fence: VectorText; info: string } | null; opens: boolean }>;
  };
  return raw.vectors.map((v) => ({
    line: expandVectorText(v.line),
    opener: v.opener ? { fence: expandVectorText(v.opener.fence), info: v.opener.info } : null,
    opens: v.opens,
  }));
}

// The regexes this module replaces, with the options each call site now passes.
const OPENER_CASES: ReadonlyArray<{ readonly site: string; readonly regex: RegExp; readonly options: FenceOpenerOptions }> = [
  {
    site: "liveVisualBlocks / proposedPlanText",
    regex: /^ {0,3}(`{3,}|~{3,})([^\r\n]*)$/,
    options: { forbiddenInInfo: "\r\n" },
  },
  { site: "markdownDocument", regex: /^ {0,3}(`{3,}|~{3,})([^\n]*)$/, options: { forbiddenInInfo: "\n" } },
  {
    site: "codeBlockMarkdown / composerListIndent",
    regex: /^ {0,3}(`{3,}|~{3,})(.*)$/,
    options: { forbiddenInInfo: DOT_LINE_TERMINATORS },
  },
  {
    site: "composerCapabilityContext",
    regex: /^[ \t>]*(`{3,}|~{3,})(.*)$/,
    options: { indent: "quote-indent", forbiddenInInfo: DOT_LINE_TERMINATORS },
  },
  {
    site: "markdownWysiwygCodec (after trimStart)",
    regex: /^(`{3,}|~{3,})([^\n]*)$/,
    options: { indent: "none", forbiddenInInfo: "\n" },
  },
  {
    site: "markdownToSpeech",
    regex: /^\s*(`{3,}|~{3,})([^\n]*)$/,
    options: { indent: "whitespace", forbiddenInInfo: "\n" },
  },
];

const LONG = 65_000;
const HOSTILE = [
  "`".repeat(LONG) + "\rx",
  "~".repeat(LONG) + "\rx",
  "`".repeat(LONG),
  "~".repeat(LONG),
  "`".repeat(LONG) + "\rgenui",
  "~".repeat(LONG) + "\rgenui",
  "`".repeat(LONG) + "\u2028x",
  "`".repeat(LONG) + "x`",
];

describe("fence opener scan", () => {
  it("parses the shared vectors", async () => {
    for (const vector of await fenceOpenerVectors()) {
      const got = parseFenceOpenerLine(vector.line, { forbiddenInInfo: "\r\n" });
      expect({ line: vector.line, opener: got ? { fence: got.fence, info: got.info } : null }).toEqual({
        line: vector.line,
        opener: vector.opener,
      });
    }
  });

  it("visits each character a bounded number of times on 65,000-character lines", () => {
    for (const line of HOSTILE) {
      for (const { options } of OPENER_CASES) {
        const meter: FenceScanMeter = { steps: 0 };
        parseFenceOpenerLine(line, { ...options, meter });
        expect(meter.steps).toBeLessThanOrEqual(line.length + 1);
      }
      const incremental: FenceScanMeter = { steps: 0 };
      fenceOpenerBeforeNewline(line, incremental);
      expect(incremental.steps).toBeLessThanOrEqual(line.length + 1);
      const math: FenceScanMeter = { steps: 0 };
      hasMathFence(line, math);
      expect(math.steps).toBeLessThanOrEqual(3 * line.length + 1);
      const review: FenceScanMeter = { steps: 0 };
      matchReviewCommentFences(line + "\n" + line, review);
      expect(review.steps).toBeLessThanOrEqual(4 * (2 * line.length + 1));
    }
  });
});
