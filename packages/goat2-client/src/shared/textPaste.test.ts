import { describe, expect, it } from "vitest";

import { replaceTextSelection } from "./textPaste.ts";

describe("replaceTextSelection", () => {
  it("replaces the selection and puts the cursor after the inserted text", () => {
    expect(
      replaceTextSelection({ value: "hello world", selection: { start: 6, end: 11 }, text: "there" }),
    ).toEqual({ value: "hello there", cursor: 11 });
  });

  it("clamps a selection that runs past either end or backwards", () => {
    expect(replaceTextSelection({ value: "abc", selection: { start: -4, end: 99 }, text: "x" })).toEqual({
      value: "x",
      cursor: 1,
    });
    expect(replaceTextSelection({ value: "abc", selection: { start: 2, end: 1 }, text: "x" })).toEqual({
      value: "abxc",
      cursor: 3,
    });
  });
});
