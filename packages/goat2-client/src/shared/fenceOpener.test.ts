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

const PROPOSED_PLAN = /^( {0,3})(?:(`{3,})[^`]*|(~{3,}).*)$/;

const ALPHABET = ["`", "`", "`", "~", "~", " ", " ", "\t", "\r", "\n", "\u2028", "\u00a0", ">", "a", "x", "math", "\r\n"];
function randomStrings(count: number, seed: number): string[] {
  let state = seed;
  const next = (n: number) => {
    state = (state * 1103515245 + 12345) & 0x7fffffff;
    return state % n;
  };
  const out: string[] = [];
  for (let k = 0; k < count; k += 1) {
    let s = "";
    const len = next(14);
    for (let i = 0; i < len; i += 1) s += ALPHABET[next(ALPHABET.length)];
    out.push(s);
  }
  return out;
}

// Only short inputs go through the replaced regexes, which are quadratic (or cubic) on long ones.
const SHORT_VECTOR_LINES = (await fenceOpenerVectors()).map((v) => v.line).filter((line) => line.length < 100);
const INPUTS = [...SHORT_VECTOR_LINES, ...randomStrings(20_000, 7)];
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
  it("returns what each replaced regex returned", () => {
    for (const { site, regex, options } of OPENER_CASES) {
      const mismatches: string[] = [];
      for (const line of INPUTS) {
        const m = regex.exec(line);
        const got = parseFenceOpenerLine(line, options);
        const want = m ? { fence: m[1], info: m[2] } : null;
        const have = got ? { fence: got.fence, info: got.info } : null;
        if (JSON.stringify(want) !== JSON.stringify(have)) mismatches.push(JSON.stringify(line));
        if (mismatches.length > 5) break;
      }
      expect({ site, mismatches }).toEqual({ site, mismatches: [] });
    }
  });

  it("matches the proposed plan opener (backtick info without backticks, tilde info without line ends)", () => {
    const mismatches: string[] = [];
    for (const line of INPUTS) {
      const m = PROPOSED_PLAN.exec(line);
      const got = parseFenceOpenerLine(line, {
        forbiddenInInfo: (marker) => (marker === "`" ? "`" : DOT_LINE_TERMINATORS),
      });
      const want = m ? { indent: m[1], fence: m[2] ?? m[3] } : null;
      const have = got ? { indent: got.indent, fence: got.fence } : null;
      if (JSON.stringify(want) !== JSON.stringify(have)) mismatches.push(JSON.stringify(line));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

  it("matches the incremental markdown opener that needs a following newline", () => {
    const mismatches: string[] = [];
    for (const value of INPUTS) {
      const want = /^ {0,3}(`{3,}|~{3,})[^\n]*\n/.exec(value)?.[1] ?? null;
      const have = fenceOpenerBeforeNewline(value)?.fence ?? null;
      if (want !== have) mismatches.push(JSON.stringify(value));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

  it("finds a math fence exactly where the regex did", () => {
    const mismatches: string[] = [];
    for (const text of [...INPUTS, "```math", "~~~~ math", "``` mathx", "a```math\n", "`` math"]) {
      if (/(?:`{3,}|~{3,})[ \t]*math\b/.test(text) !== hasMathFence(text)) mismatches.push(JSON.stringify(text));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

  it("finds the same review comment fences as the global regex", () => {
    const regex = /(`{3,})([^\s`]*)[^\n]*\n([\s\S]*?)\n\1/g;
    const mismatches: string[] = [];
    for (const text of [...INPUTS, ...randomStrings(20_000, 11).map((s) => s.replaceAll("~", "`"))]) {
      const want = Array.from(text.matchAll(regex), (m) => [m.index, m[1], m[2], m[3], m.index + m[0].length]);
      const have = matchReviewCommentFences(text).map((m) => [m.index, m.fence, m.language, m.contents, m.end]);
      if (JSON.stringify(want) !== JSON.stringify(have)) mismatches.push(JSON.stringify(text));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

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
