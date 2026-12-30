import type { Nodes } from "mdast";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import { unified } from "unified";
import { describe, expect, it } from "vite-plus/test";

import { markdownMathRanges, mathKind, parseMarkdownWithMath } from "./markdownMath.ts";

const parse = parseMarkdownWithMath;

function collect(node: Nodes, out: Nodes[] = []): Nodes[] {
  out.push(node);
  if ("children" in node) for (const child of node.children) collect(child, out);
  return out;
}

function formulas(markdown: string) {
  return collect(parse(markdown)).flatMap((node) => {
    if (node.type === "math") return [["display", node.value]];
    if (node.type !== "inlineMath") return [];
    const className = node.data?.hProperties?.className;
    return [[mathKind(Array.isArray(className) ? className.join(" ") : undefined), node.value]];
  });
}

function text(markdown: string) {
  return collect(parse(markdown))
    .flatMap((node) => (node.type === "text" ? [node.value] : []))
    .join("");
}

describe("chat math parser invariants, encoding, and ReDoS bounds", () => {
  it("preserves source offsets after BOM, autolink URLs, private-use entities, and PUA characters", () => {
    const bomSource = "\uFEFFSee $x$ now";
    expect(markdownMathRanges(bomSource)).toMatchObject([{ start: 5, end: 8, source: "$x$" }]);

    const linkSource = "Query www.example.com/?$select=id and $x$.";
    expect(collect(parse(linkSource)).find((n) => n.type === "link")).toMatchObject({
      url: "http://www.example.com/?$select=id",
    });
    expect(formulas(linkSource)).toEqual([["inline", "x"]]);

    const entitySource = "&#xE000; [&#xE000;](https://example.com/?q=&#xE000;) $x$";
    const entityNodes = collect(parse(entitySource));
    expect(entityNodes.find((n) => n.type === "link")).toMatchObject({
      url: "https://example.com/?q=\uE000",
    });
    expect(formulas(entitySource)).toEqual([["inline", "x"]]);

    const pua = Array.from({ length: 6400 }, (_, i) => String.fromCharCode(0xe000 + i)).join("");
    expect(formulas("$x$ " + pua)).toEqual([["inline", "x"]]);
    expect(text("$x$ " + pua)).toBe(" " + pua);
  });

  it("isolates code, escapes, links, prices, shell variables, and skill sigils from TeX", () => {
    expect(markdownMathRanges("    $x$")).toEqual([]);
    expect(markdownMathRanges("```math\nx^2")).toEqual([]);
    expect(markdownMathRanges("```math\nx^2\n```")[0]?.tex).toBe("x^2");
    for (const [markdown, rendered] of [
      ["Use `$x$` in code.", "Use  in code."],
      ["Set $TOKEN, then open [users](https://graph.microsoft.com/v1.0/users?$select=id).", "Set $TOKEN, then open users."],
      ["Escaped \\$x\\$ stays.", "Escaped $x$ stays."],
      ["As shown in \\[1\\] and \\[2, 3\\].", "As shown in [1] and [2, 3]."],
    ] as const) {
      expect(formulas(markdown), markdown).toEqual([]);
      expect(text(markdown), markdown).toBe(rendered);
    }
    const prose = "$10, $5 ~ $10, $100 to $200, $loop, $cxc-loop, $goat:release, $HOME, $PATH";
    const inline = String.raw`48 \times 0.25 = \mathbf{12\text{건}}`;
    const source = [prose, "$" + inline + "$", "`$12\\mu$`", "```text\n$12\\mu$\n```"].join("\n\n");
    expect(formulas(source)).toEqual([["inline", inline]]);
    expect(text(source)).toContain(prose);
  });

  it.each(["\n", "\r\n", "\r"])("keeps authored lines and UTF-16 offsets with %j", (eol) => {
    const source = `😀 \\(x${eol}+y\\)${eol}${eol}- [ ] check $z$`;
    const nodes = collect(parse(source));
    const formula = nodes.find(
      (node) => node.type === "inlineMath" && node.value === "x" + eol + "+y",
    );
    expect(formula?.position?.start).toEqual({ line: 1, column: 4, offset: 3 });
    expect(formula?.position?.end).toEqual({
      line: 2,
      column: 5,
      offset: source.indexOf(eol + eol),
    });
    expect(nodes.find((node) => node.type === "listItem")?.position?.start).toEqual({
      line: 4,
      column: 1,
      offset: source.indexOf("- [ ]"),
    });
  });

  it.each(["\\( a ", "\\[ a ", "\\[\n"])(
    "bounds tokenizer work for repeated unclosed %j",
    (opener) => {
      let consumed = 0;
      const parser = unified()
        .use(remarkParse)
        .use(remarkGfm)
        .use(remarkMath)
        .use(function () {
          for (const extension of this.data().micromarkExtensions ?? []) {
            for (const constructs of [extension.text, extension.flow]) {
              const entries = constructs?.[92];
              if (!entries || !constructs) continue;
              constructs[92] = (Array.isArray(entries) ? entries : [entries]).map((construct) => ({
                ...construct,
                tokenize(effects, ok, nok) {
                  return construct.tokenize.call(
                    this,
                    {
                      ...effects,
                      consume(code) {
                        consumed++;
                        effects.consume(code);
                      },
                    },
                    ok,
                    nok,
                  );
                },
              }));
            }
          }
        });
      const source = opener.repeat(200);
      expect(
        collect(parser.parse(source)).some((node) => /^(inlineMath|math)$/.test(node.type)),
      ).toBe(false);
      expect(consumed).toBeGreaterThan(source.length);
      expect(consumed).toBeLessThan(source.length * 24);
    },
  );

  it.each([
    ["\\( a \\[b\\]", [["display", "b"]]],
    ["\\( a \\( b`code` \\(c\\)", [["inline", "c"]]],
    ["\\[1\\] \\[x\\]", [["display", "x"]]],
    ["\\( a\n\n\\(b\\)", [["inline", "b"]]],
    ["\\[\n\\[\nx\n\\]", [["display", "\\[\nx"]]],
    ["| a | b |\n| --- | --- |\n| \\(a \\(b | c |\n\n\\(x\\)", [["inline", "x"]]],
  ])("keeps valid formulas after failed scans in %j", (source, expected) => {
    expect(formulas(source)).toEqual(expected);
  });

  it("handles unfinished streaming formulas without throwing", () => {
    const message = "Energy \\(E = mc^2\\) and $$\\sum_i x_i$$ done.";
    for (let end = 0; end <= message.length; end++) {
      expect(() => parse(message.slice(0, end))).not.toThrow();
    }
    expect(formulas("$$\nx^2")).toEqual([]);
    expect(formulas(message)).toEqual([
      ["inline", "E = mc^2"],
      ["display", "\\sum_i x_i"],
    ]);
  });
});

describe("math in GFM tables", () => {
  it("keeps pipes inside formulas in one cell, keeps unclosed delimiters from merging rows, and preserves link URLs", () => {
    const linkRow = "| [norm $|x|$](https://example.com/$path) | y$ |";
    const linkTree = parse(`| First | Second |\n| --- | --- |\n${linkRow}`);
    const linkTable = linkTree.children[0];
    if (linkTable?.type !== "table") throw new Error("Missing table");
    expect(linkTable.children.every((entry) => entry.children.length === 2)).toBe(true);
    expect(collect(linkTree).find((node) => node.type === "link")).toMatchObject({
      url: "https://example.com/$path",
    });

    for (const opener of ["\\(", "\\["]) {
      const closer = opener === "\\(" ? "\\)" : "\\]";
      const source = `| Name | Value |\n| --- | --- |\n| first | ${opener}x |\n| second | y${closer} |\n| valid | $|z|$ |`;
      const tree = parseMarkdownWithMath(source);
      const table = tree.children[0];
      if (table?.type !== "table") throw new Error("Missing table");
      expect(table.children.map((row) => row.children.length)).toEqual([2, 2, 2, 2]);
      expect(markdownMathRanges(source)).toEqual([
        expect.objectContaining({ source: "$|z|$", tex: "|z|" }),
      ]);
      expect(JSON.stringify(tree)).not.toMatch(/[\uE000-\uF8FF]/);
    }

    const piped = "| Name | Value |\n| --- | --- |\n| x | $\\frac{1}{|x|}$ |\n\n- [ ] next";
    const pipedTree = parseMarkdownWithMath(piped);
    const checkbox = collect(pipedTree).find((node) => node.type === "listItem");
    expect(checkbox?.position?.start.offset).toBe(piped.indexOf("- [ ]"));
    expect(parseMarkdownWithMath("\\[\na\n=\nb\n\\]").children).toEqual([
      expect.objectContaining({ type: "math", value: "a\n=\nb" }),
    ]);
  });
});
