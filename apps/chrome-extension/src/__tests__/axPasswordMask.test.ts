import { describe, expect, it } from "vitest";
import { redactAxTreePasswords } from "../axPasswordMask.ts";

const MASK = "\u2022".repeat(8);

describe("axPasswordMask", () => {
  it("collapses glyph runs to the fixed mask: one glyph on protected nodes, two or more elsewhere", () => {
    const ax = {
      nodes: [
        {
          value: { value: "plain-secret" },
          name: { value: "\u25CF" },
          properties: [{ name: "protected", value: { value: true } }],
        },
        { name: { value: `a${"\u2022".repeat(3)}b${"\u25CF\u25E6\u25A0\u2219".repeat(20)}c \u2022 d` }, properties: [] },
        { name: { value: "\u2022" }, properties: [{ name: "roleDescription", value: { value: "PASSWORD" } }] },
      ],
    };
    const out = redactAxTreePasswords(ax);
    expect(out).toBe(ax);
    expect(ax.nodes[0]?.value?.value).toBe(MASK);
    expect(ax.nodes[0]?.name?.value).toBe(MASK);
    expect(ax.nodes[1]?.name?.value).toBe(`a${MASK}b${MASK}c \u2022 d`);
    expect(ax.nodes[2]?.name?.value).toBe(MASK);
    // getRootAXNode answers { node }; a 100k glyph run is one linear pass.
    const root = { node: { name: { value: "\u2022".repeat(100_000) } } };
    expect(redactAxTreePasswords(root).node.name.value).toBe(MASK);
  });

  it("returns a redacted copy of a frozen payload without throwing", () => {
    const holder = Object.freeze({ value: "\u2022\u2022\u2022" });
    const node = Object.freeze({ name: holder, properties: Object.freeze([]) });
    const ax = Object.freeze({ nodes: Object.freeze([node]) });
    const out = redactAxTreePasswords(ax);
    expect(out).not.toBe(ax);
    expect(out.nodes[0]?.name.value).toBe(MASK);
    expect(ax.nodes[0]?.name.value).toBe("\u2022\u2022\u2022");
    expect(redactAxTreePasswords(null)).toBeNull();
    expect(redactAxTreePasswords("\u2022\u2022")).toBe("\u2022\u2022");
  });
});
