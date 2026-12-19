import { describe, expect, it } from "vite-plus/test";
import { isTaskLabelBoundary } from "../features/notes/note-markdown";
import { splitLiveVisualBlocks } from "../features/threads/liveVisualBlocks";
import { openFenceCode } from "../native/codeBlockMarkdown";
import { containerFenceLine } from "../native/nativeMathMarkdown";
import { noReplyFencedBlockLength } from "./mobileInternalTurnNotice";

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
  const url = new URL("../../../../packages/goat2-client/src/shared/fenceOpenerVectors.json", (import.meta as unknown as { url: string }).url);
  const raw = JSON.parse(fs.readFileSync(url, "utf8")) as {
    vectors: Array<{ line: VectorText; opener: { fence: VectorText; info: string } | null; opens: boolean }>;
  };
  return raw.vectors.map((v) => ({
    line: expandVectorText(v.line),
    opener: v.opener ? { fence: expandVectorText(v.opener.fence), info: v.opener.info } : null,
    opens: v.opens,
  }));
}

// The regexes these replaced (quadratic on one long line), kept here as the reference.
const CONTAINER_FENCE = /^[ \t]*(?:>[ \t]*|(?:[-+*]|\d{1,9}[.)])[ \t]+)*(`{3,}|~{3,})(.*)$/;
const NO_REPLY_FENCED_BLOCK =
  /^(`{3,}|~{3,})[^\r\n]*\r?\n[\s`"'()*[\]<>*_.\-—–]*NO_REPLY[\s`"'()*[\]<>*_.!…\-—–。]*\r?\n\1[ \t]*(?:\r?\n|$)/u;
const TASK_LABEL_BOUNDARY =
  /^(?:[ \t\r]*$|[-+*][ \t]+\S| {0,3}(?:`{3,}[^`]*|~{3,}.*|<\/(?:pre|div|table)>.*|-->.*)\r?$)/;

function randomStrings(alphabet: readonly string[], count: number, maxPieces: number, seed: number): string[] {
  let state = seed;
  const next = (n: number) => {
    state = (state * 1103515245 + 12345) & 0x7fffffff;
    return state % n;
  };
  return Array.from({ length: count }, () => {
    let s = "";
    for (let i = next(maxPieces); i > 0; i -= 1) s += alphabet[next(alphabet.length)];
    return s;
  });
}

const LINE_PIECES = ["`", "`", "`", "~", "~", " ", "\t", ">", "-", "1.", "\r", "\u2028", "x", "</pre>", "-->"];
const short = (line: string) => line.slice(0, 40);

describe("linear fence scans on mobile", () => {
  it("finds container fences like the regex", () => {
    const mismatches: string[] = [];
    for (const line of randomStrings(LINE_PIECES, 20_000, 12, 3)) {
      const m = CONTAINER_FENCE.exec(line);
      const want = m ? { fence: m[1], rest: m[2] } : null;
      if (JSON.stringify(want) !== JSON.stringify(containerFenceLine(line))) mismatches.push(JSON.stringify(line));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

  it("measures a fenced NO_REPLY block like the regex", () => {
    const pieces = ["`", "`", "`", "```", "~", "~~~", "\n", "\n", "\r\n", "\r", "NO_REPLY", " ", "\t", "x", "*", "。", "!"];
    const inputs = [
      "```\nNO_REPLY\n```",
      "````\nNO_REPLY\n```",
      "```text\nNO_REPLY\n```\nmore",
      "~~~\nNO_REPLY\n~~~ \r\n",
      "```\nNO_REPLY\n```\n```\n",
      ...randomStrings(pieces, 40_000, 14, 5),
    ];
    const mismatches: string[] = [];
    for (const text of inputs) {
      const want = NO_REPLY_FENCED_BLOCK.exec(text)?.[0].length ?? null;
      if (want !== noReplyFencedBlockLength(text)) mismatches.push(JSON.stringify(text));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

  it("finds task label boundaries like the regex", () => {
    const mismatches: string[] = [];
    for (const line of randomStrings([...LINE_PIECES, "\n", "* ", "a"], 20_000, 10, 9)) {
      if (TASK_LABEL_BOUNDARY.test(line) !== isTaskLabelBoundary(line)) mismatches.push(JSON.stringify(line));
    }
    expect(mismatches.slice(0, 5)).toEqual([]);
  });

  it("opens fences for the shared vectors in the live visual and code block parsers", async () => {
    const genui = "```genui\n{}\n```";
    for (const vector of await fenceOpenerVectors()) {
      if (vector.opener?.info.includes("genui")) continue;
      const segments = splitLiveVisualBlocks(vector.line + "\n" + genui, false);
      const cards = segments.filter((segment) => segment.kind === "genui").length;
      expect({ line: short(vector.line), cards }).toEqual({ line: short(vector.line), cards: vector.opens ? 0 : 1 });
      const open = openFenceCode(vector.line + "\nbody") !== null;
      expect({ line: short(vector.line), open }).toEqual({ line: short(vector.line), open: vector.opener !== null });
    }
  });

  it("handles one 65,000-character marker line through each parser", () => {
    for (const marker of ["`", "~"]) {
      const hostile = marker.repeat(65_000);
      expect(containerFenceLine(hostile + "\rx")).toBeNull();
      expect(noReplyFencedBlockLength(hostile)).toBeNull();
      // Like the regex, a long opening fence pairs with a 3-marker closing fence (it retries shorter runs).
      expect(noReplyFencedBlockLength(hostile + "\nNO_REPLY\n" + marker.repeat(3))).toBe(65_000 + 10 + 3);
      expect(noReplyFencedBlockLength(hostile + "\nNO_REPLY\n" + hostile)).toBe(2 * 65_000 + 10);
      // The regex's backtick branch takes any text without a backtick; its tilde branch refuses \r mid-line.
      expect(isTaskLabelBoundary(hostile + "\rx")).toBe(marker === "`");
    }
  });
});
