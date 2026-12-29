import { describe, expect, it } from "vitest";

import { stripCitationTags } from "./citationTags.ts";

describe("stripCitationTags", () => {
  it("handles multi-ref, single quotes, extra attrs, self-closing, and variant citation tags", () => {
    expect(
      stripCitationTags(
        `A <citation refs="a,b" data-x='1 > 0'>one</citation> <cite index='2'>two</cite> <antml:cite index="3-4">three</antml:cite> <antml:citation refs="z"/> <CITATION refs="u">four</CITATION>`,
      ),
    ).toBe("A one two three  four");
  });

  it("preserves fenced code blocks, tilde fences, inline code, escapes, ordinary HTML, and unclosed tags", () => {
    const fenced = '```xml\n<citation refs="a">keep</citation>\n```\n<citation refs="b">unwrap</citation>';
    expect(stripCitationTags(fenced)).toBe('```xml\n<citation refs="a">keep</citation>\n```\nunwrap');

    const tilde = '~~~\n<antml:cite index="1">keep</antml:cite>\n~~~\n<cite index="2">unwrap</cite>';
    expect(stripCitationTags(tilde)).toBe('~~~\n<antml:cite index="1">keep</antml:cite>\n~~~\nunwrap');

    const inline =
      'inline `<citation refs="a">k1</citation>` and `` `<cite index="1">k2</cite>` `` and ```<citation refs="b">k3</citation>``` then <citation refs="c">ok</citation>';
    expect(stripCitationTags(inline)).toBe(
      'inline `<citation refs="a">k1</citation>` and `` `<cite index="1">k2</cite>` `` and ```<citation refs="b">k3</citation>``` then ok',
    );

    const ordinary =
      'x < 5 && a < b, <div>hi</div>, <https://example.com>, \\<citation refs="esc">escaped</citation>, tail <citation refs="unclosed';
    expect(stripCitationTags(ordinary)).toBe(
      'x < 5 && a < b, <div>hi</div>, <https://example.com>, \\<citation refs="esc">escaped, tail <citation refs="unclosed',
    );
  });

  it("never swallows subsequent lines after an unclosed tag and ignores escaped backticks", () => {
    const blockquote = 'The stream truncated at <citation refs="abc"\n> This is a blockquote on the next line';
    expect(stripCitationTags(blockquote)).toBe(blockquote);

    const prose = 'Malformed <citation refs="unclosed\nValue is 15" and x > 5.';
    expect(stripCitationTags(prose)).toBe(prose);

    expect(stripCitationTags('Use \\` to quote: <citation refs="a">hello</citation> and \\` again.')).toBe(
      "Use \\` to quote: hello and \\` again.",
    );

    // Linear-time guard: hundreds of distinct unclosed backtick runs in one paragraph.
    let pathological = "<";
    for (let k = 1; k <= 300; k += 1) pathological += "`".repeat(k) + "a";
    pathological += "x".repeat(50_000) + '<citation refs="ok">done</citation>';
    expect(stripCitationTags(pathological).endsWith("done")).toBe(true);
  });
});
