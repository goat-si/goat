import { describe, expect, it } from "vite-plus/test";
import remarkParse from "remark-parse";
import { unified } from "unified";

import {
  remarkCodexDirectives,
  renderCodexDirectivesForCopy,
  renderCodexInlineDirectivesAsMarkdown,
} from "./codexMarkdownDirectives.ts";
import { holdBackIncompleteMark, readMarkAttributes } from "./inlineMarks.ts";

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
    ["A :mark[key]{rank=1 tone=", "A key"],
    ["A :mark[key] {rank", "A key"],
    ["A :mark[key] {see", "A key {see"],
    ["A :mark[one :mark[two", "A one two"],
    ["A :mark[**b", "A **b"],
    ["A :mark[] b", "A  b"],
    ["A \\:mark[key", "A \\:mark[key"],
    ["`:mark[key`", "`:mark[key`"],
  ])("shows no leftover syntax of an unfinished mark: %j", (markdown, expected) => {
    expect(renderCodexDirectivesForCopy(markdown)).toBe(expected);
    if (!/[`\\]/.test(markdown)) expect(text(parse(markdown))).not.toMatch(/:mark|rank=/);
  });

  it("reads attributes only from their own names", () => {
    expect(readMarkAttributes("{xrank=1 rank=2x}")).toEqual({ rank: 2, tone: "neutral", set: false });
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
    expect(holdBackIncompleteMark("A :mark[forty two]")).toBe("A forty two");
    expect(holdBackIncompleteMark("A :mark[forty two]{ra")).toBe("A forty two");
    expect(holdBackIncompleteMark("A :mark[forty two] {ra")).toBe("A forty two");
    expect(holdBackIncompleteMark("As follows:")).toBe("As follows");
    expect(holdBackIncompleteMark("A :mark[forty two] and")).toBe("A :mark[forty two] and");
  });

  it.each([
    "Ready at 10:30",
    "As follows: a",
    "Read `:mark[a",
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

  it("stays linear on a long run of openers", () => {
    const started = performance.now();
    holdBackIncompleteMark(":mark[".repeat(20_000));
    expect(performance.now() - started).toBeLessThan(1_000);
  });
});
