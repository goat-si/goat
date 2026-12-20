import { describe, expect, it } from "vitest";
import { buildCollapsedProposedPlanPreviewMarkdown } from "../proposedPlan.ts";
import { markdownBodyToWysiwygHtml } from "../files/markdownWysiwygCodec.ts";
import { markdownToSpokenText } from "./markdownToSpeech.ts";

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

const SECRET = "hidden code line";
const short = (line: string) => line.slice(0, 40);

// markdownToSpeech opened a fence on "^\s*(`{3,}|~{3,})([^\n]*)$" (lines split on \r and \n), unless
// a backtick fence's info had a backtick.
function speechOpens(line: string): boolean {
  const first = line.replace(/\r\n?/g, "\n").split("\n")[0] ?? "";
  const m = /^\s*(`{3,}|~{3,})([^\n]*)$/.exec(first);
  return m !== null && !(m[1]!.startsWith("`") && m[2]!.includes("`"));
}

describe("linear fence scans on web", () => {
  it("speaks the shared vectors the way the replaced regex did", async () => {
    for (const vector of await fenceOpenerVectors()) {
      const spoken = markdownToSpokenText(vector.line + "\n" + SECRET + "\n", { codeBlockSummary: () => "code" });
      // Every long vector starts with a marker run, which opens once \r becomes a line break.
      const opens = vector.line.length < 100 ? speechOpens(vector.line) : true;
      expect({ line: short(vector.line), leaked: spoken.includes(SECRET) }).toEqual({
        line: short(vector.line),
        leaked: !opens,
      });
    }
  });

  it("handles one 65,000-character marker line in the editor codec and plan preview", () => {
    for (const marker of ["`", "~"]) {
      const hostile = marker.repeat(65_000) + "\rx";
      expect(markdownBodyToWysiwygHtml(hostile + "\nafter")).toContain("after");
      expect(buildCollapsedProposedPlanPreviewMarkdown("# Plan\n" + hostile + "\nstep")).toContain("step");
    }
  });
});
