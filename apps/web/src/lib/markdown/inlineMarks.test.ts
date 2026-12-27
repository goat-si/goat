import { describe, expect, it } from "vitest";
import * as NodeFS from "node:fs";
import * as NodeURL from "node:url";
import remarkParse from "remark-parse";
import { unified } from "unified";

import {
  remarkCodexDirectives,
  renderCodexDirectivesForCopy,
  renderCodexInlineDirectivesAsMarkdown,
} from "./codexMarkdownDirectives.ts";
import { holdBackIncompleteMark } from "./inlineMarks.ts";

interface TestNode {
  readonly type: string;
  readonly value?: string;
  readonly data?: { readonly hName?: string; readonly hProperties?: Readonly<Record<string, unknown>> };
  readonly children?: readonly TestNode[];
}

function parse(markdown: string): TestNode {
  const processor = unified().use(remarkParse).use(remarkCodexDirectives);
  return processor.runSync(processor.parse(markdown), { value: markdown }) as TestNode;
}

function marks(node: TestNode): TestNode[] {
  return [...(node.data?.hName === "mark" ? [node] : []), ...(node.children ?? []).flatMap(marks)];
}

function text(node: TestNode): string {
  return node.value ?? (node.children ?? []).map(text).join("");
}

describe("inline marks", () => {
  it.each([
    [":mark[key]{rank=1 tone=good}", "1", "good"],
    [':mark[key]{tone="danger" rank="3"}', "3", "danger"],
    [":mark[key]", "2", "neutral"],
    [":mark[key]{rank=9 tone=loud}", "2", "neutral"],
    [":mark[key]{tone=warn}", "2", "warn"],
    [":mark[key]{rank: 1, tone: good}", "1", "good"],
    [":mark[key] {rank=1}", "1", "neutral"],
    [":mark[key]{rank=1 rank=3 rank=9}", "3", "neutral"],
    [":mark[key]{Tone='Danger'}", "2", "danger"],
  ])("reads %s", (markdown, rank, tone) => {
    const [mark] = marks(parse(`Before ${markdown} after`));
    expect(mark?.data?.hProperties).toEqual({ dataMarkRank: rank, dataMarkTone: tone });
    expect(text(mark!)).toBe("key");
  });

  it("keeps inline formatting and balanced brackets, and the outer of two marks counts", () => {
    const root = parse(":mark[a **b** [c] :mark[d]{rank=1}]{rank=3}");
    expect(marks(root).map(text)).toEqual(["a b [c] d"]);
    expect(marks(root)[0]?.data?.hProperties?.dataMarkRank).toBe("3");
  });

  it("marks text in a sentence without spaces", () => {
    expect(marks(parse("결론은:mark[이것]{rank=1}입니다")).map(text)).toEqual(["이것"]);
  });

  it.each([
    "`:mark[key]{rank=1}`",
    "```\n:mark[key]{rank=1}\n```",
    "    :mark[key]{rank=1}",
    "\\:mark[key]",
    ":marker[key]",
    ":mark",
    ":mark[key",
  ])("leaves %j alone", (markdown) => {
    expect(marks(parse(markdown))).toEqual([]);
  });

  it.each([
    ["A :mark[key]{rank=1 tone=good} point", "A key point"],
    [":mark[a **b** :mark[c]{rank=1}]{rank=3}!", "a **b** c!"],
    [":mark[a]{rank: 1, tone: good}, b", "a, b"],
    [":mark[a] {rank=1} b", "a b"],
    [":mark[a] {see} b", "a {see} b"],
    [":mark[one] and :mark[two]{tone=warn}", "one and two"],
    ["`:mark[key]` and :mark[key]", "`:mark[key]` and key"],
    ["```\n:mark[key]\n```", "```\n:mark[key]\n```"],
    ['See :mark[:codex-file-citation{path="a/b.md" purpose="output"}]', "See [b.md](<a/b.md>)"],
  ])("copies %j without mark syntax", (markdown, expected) => {
    expect(renderCodexDirectivesForCopy(markdown)).toBe(expected);
    expect(renderCodexInlineDirectivesAsMarkdown(markdown)).toBe(expected);
  });

  it.each([
    ["Read :mark[the key point", "Read the key point"],
    ["- :mark[one\n- two", "- one\n- two"],
    ["A :mark[key]{rank=1", "A key"],
    ["A :mark[key]{rank=1 tone=", "A key tone="],
    ["A :mark[key] {rank", "A key {rank"],
    ["A :mark[key]{rank=1 and more", "A key and more"],
    ["A :mark[key]{the words a person wrote}", "A key{the words a person wrote}"],
    ["A :mark[key] {see", "A key {see"],
    ["A :mark[one :mark[two", "A one two"],
    ["A :mark[**b", "A **b"],
    ["A :mark[] b", "A  b"],
    ["A \\:mark[key", "A \\:mark[key"],
    ["`:mark[key`", "`:mark[key`"],
  ])("shows no leftover syntax of an unfinished mark: %j", (markdown, expected) => {
    expect(renderCodexDirectivesForCopy(markdown)).toBe(expected);
    if (!/[`\\]/.test(markdown)) expect(text(parse(markdown))).toBe(text(parse(expected)));
  });

  it("reads attributes only from their own names", () => {
    expect(marks(parse(":mark[a]{xrank=1 rank=2x}"))[0]?.data?.hProperties).toEqual({ dataMarkRank: "2", dataMarkTone: "neutral" });
  });

  it("keeps what a mark covers in one piece, across links, code and emphasis", () => {
    const whole = (markdown: string) => marks(parse(markdown)).map((mark) => [text(mark), mark.children?.map((child) => child.type)]);
    expect(whole(":mark[see `a]b` and [c](d)]{rank=1}")).toEqual([["see a]b and c", ["text", "inlineCode", "text", "link"]]]);
    expect(whole("**bold :mark[in]{rank=1}** out")).toEqual([["in", ["text"]]]);
    expect(whole("**x :mark[a** b]{rank=1} c").map(([part]) => part).join("|")).toBe("a| b");
    expect(whole("> :mark[one\n> two]{rank=1\n> tone=good} three")).toEqual([["one\ntwo", ["text"]]]);
  });

  it("leaves the source offsets of everything else alone", () => {
    const markdown = "A :mark[key]{rank=1} and **b**";
    const strong = parse(markdown).children?.[0]?.children?.at(-1) as unknown as { position: { start: { offset: number } } };
    expect(strong.position.start.offset).toBe(markdown.indexOf("**"));
  });

  it("gives a mark the place of its whole syntax", () => {
    const markdown = "A :mark[b :mark[c]{rank=1}]{rank=3}:mark[d] e";
    const places = marks(parse(markdown)).map((mark) => {
      const { position } = mark as unknown as { position: Record<"start" | "end", { offset: number }> };
      return markdown.slice(position.start.offset, position.end.offset);
    });
    expect(places).toEqual([":mark[b :mark[c]{rank=1}]{rank=3}", ":mark[d]"]);
  });

  // The host's file is the original. This checkout may be from before the host reads marks.
  it("tests against the host's vectors", () => {
    const at = (path: string) => NodeURL.fileURLToPath(new URL(path, import.meta.url));
    const host = at("../../../../../crates/goat2-host-kit/tests/fixtures/inline_marks_vectors.json");
    const copy = JSON.parse(NodeFS.readFileSync(at("../../../../../packages/goat2-client/src/shared/inline_marks_vectors.json"), "utf8")) as { cases: unknown[] };
    expect(copy.cases).toHaveLength(80);
    if (NodeFS.existsSync(host)) expect(copy).toEqual(JSON.parse(NodeFS.readFileSync(host, "utf8")));
  });
});

describe("holdBackIncompleteMark", () => {
  const full = "The answer is :mark[forty **two**]{rank=1 tone=good}.";

  it("never shows mark syntax at any point of a stream", () => {
    for (let end = 0; end <= full.length; end += 1) {
      const held = holdBackIncompleteMark(full.slice(0, end));
      const shown = marks(parse(held)).length > 0 ? renderCodexDirectivesForCopy(held) : held;
      expect(shown, full.slice(0, end)).not.toMatch(/:m|\[|\]|\{|\}|rank/);
    }
    expect(holdBackIncompleteMark(full)).toBe(full);
  });

  it("shows the label as it arrives and only grows", () => {
    expect(holdBackIncompleteMark("A :mark[forty tw")).toBe("A forty tw");
    expect(holdBackIncompleteMark("A :mark[forty two]")).toBe("A :mark[forty two]");
    expect(holdBackIncompleteMark("A :mark[forty two]{ra")).toBe("A :mark[forty two]");
    expect(holdBackIncompleteMark("A :mark[forty two] {ra")).toBe("A :mark[forty two]");
    expect(holdBackIncompleteMark("A :mark[forty two]{rank=1 to")).toBe("A :mark[forty two]{rank=1 tone=neutral}");
    // It may still turn out to be code.
    expect(holdBackIncompleteMark("Read `:mark[a")).toBe("Read `");
    expect(holdBackIncompleteMark("As follows:")).toBe("As follows");
    expect(holdBackIncompleteMark("A :mark[forty two] and")).toBe("A :mark[forty two] and");
  });

  it.each([
    "Ready at 10:30",
    "As follows: a",
    "```md\n:mark[a",
    "~~~\n\n:mark[a",
    "\\:mark[a",
    "a::mark[a",
    ":marker[a",
    "- :mark[a\n- b",
    ":mark[a\n\nnext",
    ":mark[a\n \nnext",
  ])("does not touch %j", (value) => {
    expect(holdBackIncompleteMark(value)).toBe(value);
  });

  it("handles a nested mark that is still open", () => {
    expect(holdBackIncompleteMark(":mark[a :mark[b")).toBe("a b");
    expect(holdBackIncompleteMark(":mark[a :mark[b]{rank=1} c")).toBe("a :mark[b]{rank=1} c");
  });

  // A scan that is not linear runs into the test's time limit here.
  it("stays linear on a long run of openers", () => {
    expect(holdBackIncompleteMark(":mark[".repeat(50_000))).toBe("");
  });
});
