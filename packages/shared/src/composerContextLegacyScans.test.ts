import { describe, expect, it } from "vite-plus/test";
import { trimEndChars } from "@goat2/client/linear-text";

import {
  findContextBlocks,
  findReviewAttributes,
  findTrailingContext,
  ReviewOrContextScanner,
  type LegacyContextTag,
} from "./composerContextLegacyScans.ts";

const TRAILING_PATTERNS: ReadonlyArray<readonly [LegacyContextTag, RegExp]> = [
  ["terminal_context", /\n*<terminal_context>\n((?:(?!\n<\/terminal_context>)[\s\S])*)\n<\/terminal_context>\s*$/],
  ["element_context", /\n*<element_context>\n((?:(?!\n<\/element_context>)[\s\S])*)\n<\/element_context>\s*$/],
  ["preview_annotation", /\n*<preview_annotation>\n((?:(?!\n<\/preview_annotation>)[\s\S])*)\n<\/preview_annotation>\s*$/],
];
const REVIEW_OR_CONTEXT_BLOCK =
  /<review_comment\b([^>]*)>|^<(terminal_context|element_context|preview_annotation)>\n[\s\S]*?\n<\/\2>/gm;
const REVIEW_ATTRIBUTE = /([a-zA-Z][a-zA-Z0-9_-]*)="([^"]*)"/g;
const ELEMENT_CONTEXT = /<element_context>\n([\s\S]*?)\n<\/element_context>/g;

function randomVectors(atoms: readonly string[]): string[] {
  const vectors = ["", "normal text", "\r\n", "\r", "🙂", "\u2028", "\u2029"];
  let seed = 0x51a7;
  for (let index = 0; index < 500; index += 1) {
    let value = "";
    const length = index % 90;
    for (let part = 0; part < length; part += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      value += atoms[seed % atoms.length] ?? "";
    }
    vectors.push(value);
  }
  return vectors;
}

function allMatches(text: string, pattern: RegExp) {
  return Array.from(text.matchAll(new RegExp(pattern)), (match) => ({
    index: match.index,
    end: match.index + match[0].length,
    captures: match.slice(1),
  }));
}

describe("linear legacy context scans", () => {
  it("matches each original trailing tempered envelope exactly", () => {
    const vectors = randomVectors([
      "x",
      "\n",
      "\r",
      " ",
      "🙂",
      "<terminal_context>\n",
      "<element_context>\n",
      "<preview_annotation>\n",
      "\n</terminal_context>",
      "\n</element_context>",
      "\n</preview_annotation>",
    ]);
    for (const [tag, original] of TRAILING_PATTERNS) {
      for (const value of vectors) {
        const expected = original.exec(value);
        const actual = findTrailingContext(value, tag);
        expect(actual, `${tag}: ${JSON.stringify(value)}`).toEqual(
          expected === null
            ? null
            : {
                index: expected.index,
                end: value.length,
                body: expected[1] ?? "",
              },
        );
      }
      const hostile = `\n<${tag}>\n${"x".repeat(65_000)}`;
      const meter = { steps: 0 };
      expect(findTrailingContext(hostile, tag, meter)).toBeNull();
      expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
    }
  });

  it("matches review openers and line-start context blocks in the original global order", () => {
    const vectors = randomVectors([
      "<",
      ">",
      "\n",
      "\r",
      "\u2028",
      "x",
      "<review_comment",
      "<review_commentx>",
      "<review_comment a=\"b\">",
      "<terminal_context>\n",
      "<element_context>\n",
      "<preview_annotation>\n",
      "\n</terminal_context>",
      "\n</element_context>",
      "\n</preview_annotation>",
    ]);
    for (const value of vectors) {
      const scanner = new ReviewOrContextScanner(value);
      const actual = [];
      let from = 0;
      for (let match = scanner.next(from); match; match = scanner.next(from)) {
        from = match.end;
        actual.push({
          index: match.index,
          end: match.end,
          captures: [match.attributes, match.tag],
        });
      }
      expect(actual, JSON.stringify(value)).toEqual(allMatches(value, REVIEW_OR_CONTEXT_BLOCK));
    }
    const hostile = "<preview_annotation>\n".repeat(3_200) + "x".repeat(7_600);
    const meter = { steps: 0 };
    expect(new ReviewOrContextScanner(hostile, meter).next(0)).toBeNull();
    expect(meter.steps).toBeLessThanOrEqual(4 * hostile.length);
  });

  it("matches review attributes with the original global captures", () => {
    const vectors = randomVectors(["a", "Z", "0", "-", "_", "=", "\"", " ", "🙂", "\r\n"]);
    for (const value of vectors) {
      expect(
        [...findReviewAttributes(value)].map((match) => ({
          index: match.index,
          end: match.end,
          captures: [match.name, match.value],
        })),
        JSON.stringify(value),
      ).toEqual(allMatches(value, REVIEW_ATTRIBUTE));
    }
    const hostile = "a".repeat(65_000);
    const meter = { steps: 0 };
    expect([...findReviewAttributes(hostile, meter)]).toEqual([]);
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
  });

  it("matches non-greedy element blocks with the original global capture", () => {
    const vectors = randomVectors([
      "<element_context>\n",
      "\n</element_context>",
      "<element_context>",
      "x",
      "\r\n",
      "🙂",
    ]);
    for (const value of vectors) {
      expect(
        [...findContextBlocks(value, "element_context")].map((match) => ({
          index: match.index,
          end: match.end,
          captures: [match.body],
        })),
        JSON.stringify(value),
      ).toEqual(allMatches(value, ELEMENT_CONTEXT));
    }
    const hostile = "<element_context>\n".repeat(3_600) + "x".repeat(4_600);
    const meter = { steps: 0 };
    expect([...findContextBlocks(hostile, "element_context", false, meter)]).toEqual([]);
    expect(meter.steps).toBeLessThanOrEqual(3 * hostile.length);
  });

  it("trims the original trailing newline run exactly", () => {
    const original = /\n+$/;
    for (const value of randomVectors(["\n", "\r", "x", "🙂", " "])) {
      const meter = { steps: 0 };
      expect(trimEndChars(value, "\n", meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 1);
    }
    const hostile = "\n".repeat(65_000);
    const meter = { steps: 0 };
    expect(trimEndChars(hostile, "\n", meter)).toBe("");
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
  });
});
